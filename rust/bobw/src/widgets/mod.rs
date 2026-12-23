//! macOS-style desktop widgets: glassy, rounded cards that sit on the desktop under your windows.
//!   System:   Storage, Memory (RAM) and CPU rings, network down/up speed with a live graph.
//!             Click the Storage ring for a storage scan (biggest folders, what can be cleaned).
//!   Calendar: today's date, your next meetings (with a Join button for Teams/Zoom/Meet links)
//!             and the month. Shows calendars you subscribe to by their iCal (.ics) link, plus
//!             events you add yourself.
//!             Reminds you 10 minutes before a meeting and when it starts.
//! Drag a widget to move it. Right-click for its menu. Run `desktop-widgets` again (or "Widgets"
//! in the menu) to choose which widgets are shown. One process hosts every widget: cc-tray, or
//! desktop-widgets on its own.
//!
//!   desktop-widgets               put the widgets up (first run) / show the chooser
//!   desktop-widgets --background  put the widgets up, nothing else
//!   desktop-widgets --quiet       the same on a first run
//!   desktop-widgets --scan        the storage scan
//!   desktop-widgets --quit        take the widgets away
//!
//! Settings: ~/.config/desktop-widgets/config.json (shown widgets, their spots, calendars),
//! events added here: events.json. Cache (calendars, frosted wallpaper, log):
//! ~/.cache/desktop-widgets.

pub mod ics;
pub mod when;

pub(crate) mod calendar;
mod card;
mod chooser;
mod scan;
mod system;

use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk::cairo;
use gtk::prelude::*;
use serde_json::{json, Value};

use card::Card;

pub const APP_ID: &str = "local.bobw.DesktopWidgets";
pub(crate) const MARGIN: i32 = 18; // room round the card for its shadow
pub(crate) const RADIUS: f64 = 22.0;
pub(crate) const TOP_BAR: i32 = 30;
pub(crate) const FEED_REFRESH_S: u32 = 15 * 60;

pub(crate) const BLUE: &str = "#0A84FF";
pub(crate) const GREEN: &str = "#30D158";
pub(crate) const ORANGE: &str = "#FF9F0A";
pub(crate) const RED: &str = "#FF3B30";
pub(crate) const PINK: &str = "#FF375F";
pub(crate) const PURPLE: &str = "#BF5AF2";
pub(crate) const CAL_COLORS: [&str; 7] = [BLUE, PURPLE, ORANGE, GREEN, PINK, "#64D2FF", "#FFD60A"];

// every rule starts at .dw (each of our windows has that class): other programs sharing
// the process (cc-tray hosts this) use names like .small and .title for their own things
const CSS: &str = "
window.widget { background: transparent; }
.dw.widget label { color: @wfg; }
/* Sizes in px, not pt: px text keeps its size when tablet mode makes the screen's text
   bigger (DPI 120), so the cards stay the size and in the place they were put. */
.dw label { font-size: 16px; }
.dw .title { font-weight: 700; font-size: 14px; }
.dw .dim { color: @wdim; }
.dw .small { font-size: 11.3px; }
.dw .tiny { font-size: 10px; font-weight: 600; }
.dw .ring-label { font-size: 11.3px; font-weight: 600; }
.dw .speed { font-size: 14.7px; font-weight: 700; }
.dw .weekday { color: #FF3B30; font-weight: 800; font-size: 12px; letter-spacing: 1px; }
.dw .bigday { font-size: 45.3px; font-weight: 300; }
.dw .month { color: #FF3B30; font-weight: 800; font-size: 11.3px; letter-spacing: 1px; }
.dw .dow { font-size: 10px; font-weight: 700; color: @wdim; }
.dw .day { font-size: 11.3px; font-weight: 600; min-width: 20px; min-height: 18px; border-radius: 999px; }
.dw .day.other { color: @wfaint; }
.dw .day.today { background-color: #FF3B30; color: #ffffff; }
.dw .day.picked { background-color: @wsel; }
.dw .ev-title { font-weight: 700; font-size: 12px; }
.dw .ev-time { font-size: 10.7px; color: @wdim; }
.dw button.join { background-image: none; background-color: #30D158; color: #ffffff; border: none;
              border-radius: 999px; padding: 0 9px; min-height: 18px; font-size: 10px; font-weight: 800;
              box-shadow: none; text-shadow: none; }
.dw button.join label { color: #ffffff; }
.dw button.join:hover { background-color: #2CC250; }
";
const THEME_LIGHT: &str = "@define-color wfg #1d1d1f; @define-color wdim rgba(29,29,31,0.58); \
    @define-color wfaint rgba(29,29,31,0.28); @define-color wsel rgba(0,0,0,0.10);";
const THEME_DARK: &str = "@define-color wfg #f5f5f7; @define-color wdim rgba(245,245,247,0.60); \
    @define-color wfaint rgba(245,245,247,0.28); @define-color wsel rgba(255,255,255,0.16);";

// ---------------------------------------------------------------- small helpers

pub(crate) fn conf_dir() -> PathBuf {
    glib::user_config_dir().join("desktop-widgets")
}
pub(crate) fn cache_dir() -> PathBuf {
    glib::user_cache_dir().join("desktop-widgets")
}
pub(crate) fn conf_path() -> PathBuf {
    conf_dir().join("config.json")
}
pub(crate) fn events_path() -> PathBuf {
    conf_dir().join("events.json")
}

pub(crate) fn save_json(path: &std::path::Path, v: &Value) -> std::io::Result<()> {
    crate::pyjson::save(path, v, 2)
}

pub(crate) fn sha1(s: &str) -> Option<String> {
    glib::compute_checksum_for_bytes(glib::ChecksumType::Sha1, &glib::Bytes::from(s.as_bytes())).map(|g| g.to_string())
}

pub(crate) fn dark_mode() -> bool {
    gtk::Settings::default()
        .and_then(|s| s.gtk_theme_name())
        .is_some_and(|n| n.to_lowercase().contains("dark"))
}

/// A colour as Gdk.RGBA parses it: (red, green, blue).
pub(crate) fn rgba(hex: &str) -> (f64, f64, f64) {
    let c = gdk::RGBA::parse(hex).unwrap_or(gdk::RGBA::BLACK);
    (c.red(), c.green(), c.blue())
}

pub(crate) fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -1.5708, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, 1.5708);
    cr.arc(x + r, y + h - r, r, 1.5708, 3.1416);
    cr.arc(x + r, y + r, r, 3.1416, 4.7124);
    cr.close_path();
}

/// A size in 1000-based units: "512 KB", "1.5 GB", "12.3 MB/s".
pub(crate) fn human(n: f64, per_s: bool) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let (mut n, mut i) = (n, 0);
    while n >= 1000.0 && i < UNITS.len() - 1 {
        n /= 1000.0;
        i += 1;
    }
    let s = if n >= 100.0 || i == 0 { format!("{n:.0}") } else { format!("{n:.1}") };
    format!("{s} {}{}", UNITS[i], if per_s { "/s" } else { "" })
}

/// A Teams meeting's web link in the form the Teams app is registered for (msteams:). None for
/// any other link.
fn teams_app_link(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/')?;
    let teams = ["teams.microsoft.com", "teams.live.com", "teams.cloud.microsoft"].contains(&host);
    let meeting = path.starts_with("l/meetup-join/") || path.starts_with("meet/");
    (teams && meeting).then(|| format!("msteams://{rest}"))
}

/// Opens a link in the program for it: a Teams meeting in the Teams app if there is one.
pub(crate) fn open_uri(uri: &str) {
    if let Some(link) = teams_app_link(uri) {
        if gio::AppInfo::default_for_uri_scheme("msteams").is_some()
            && gio::AppInfo::launch_default_for_uri(&link, gio::AppLaunchContext::NONE).is_ok()
        {
            return;
        }
    }
    if gio::AppInfo::launch_default_for_uri(uri, gio::AppLaunchContext::NONE).is_err() {
        let _ = std::process::Command::new("xdg-open").arg(uri).spawn();
    }
}

/// A calendar link without its secret part, for the log.
pub(crate) fn redact(url: &str) -> String {
    let u = url.split('?').next().unwrap_or(url);
    regex::Regex::new("(private-)[0-9a-f]+").unwrap().replace_all(u, "${1}…").into_owned()
}

pub(crate) fn log(msg: &str) {
    eprintln!("desktop-widgets: {msg}");
    let dir = cache_dir();
    let path = dir.join("log.txt");
    let _ = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(&dir)?;
        if std::fs::metadata(&path).map(|m| m.len() > 200_000).unwrap_or(false) {
            std::fs::rename(&path, dir.join("log.txt.old"))?;
        }
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
        writeln!(f, "{} {msg}", when::fmt_ts("%Y-%m-%d %H:%M:%S", when::now() as i64))
    })();
}

/// Run `work` on a thread and hand its result to `done` on the main loop.
pub(crate) fn bg<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    glib::MainContext::default().spawn_local(async move {
        if let Ok(r) = gio::spawn_blocking(work).await {
            done(r);
        }
    });
}

pub(crate) fn add_class(w: &impl IsA<gtk::Widget>, names: &[&str]) {
    let ctx = w.style_context();
    for n in names {
        ctx.add_class(n);
    }
}

pub(crate) fn label(text: &str, xalign: Option<f32>, classes: &[&str]) -> gtk::Label {
    let l = gtk::Label::new(if text.is_empty() { None } else { Some(text) });
    if let Some(x) = xalign {
        l.set_xalign(x);
    }
    add_class(&l, classes);
    l
}

/// gtk_menu_attach_to_widget: the menu takes the widget's screen and style.
pub(crate) fn attach_menu(menu: &gtk::Menu, w: &impl IsA<gtk::Widget>) {
    use glib::translate::ToGlibPtr;
    unsafe {
        gtk_sys::gtk_menu_attach_to_widget(menu.to_glib_none().0, w.as_ref().to_glib_none().0, None);
    }
}

pub(crate) fn margins(w: &impl IsA<gtk::Widget>, m: i32) {
    w.set_margin_top(m);
    w.set_margin_bottom(m);
    w.set_margin_start(m);
    w.set_margin_end(m);
}

// ---------------------------------------------------------------- the widgets

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    System,
    Calendar,
}

pub(crate) const WIDGETS: [Kind; 2] = [Kind::System, Kind::Calendar];

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::System => "system",
            Kind::Calendar => "calendar",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::System => "System",
            Kind::Calendar => "Calendar",
        }
    }
    pub fn size(self) -> (i32, i32) {
        (360, 214)
    }
    pub fn index(self) -> i32 {
        match self {
            Kind::System => 0,
            Kind::Calendar => 1,
        }
    }
}

/// Everything the widgets share. On its own it is a Gtk.Application; inside cc-tray (whose
/// Control Center is the process's one Gtk.Application) a plain Gio.Application owns the name.
pub struct App {
    pub gapp: gio::Application,
    hosted: bool,
    pub(crate) windows: RefCell<Vec<(Kind, Rc<Card>)>>,
    pub(crate) settling: RefCell<Option<glib::SourceId>>,
    chooser: RefCell<Option<Rc<chooser::Chooser>>>,
    scan_win: RefCell<Option<gtk::Window>>,
    pub(crate) conf: Rc<RefCell<Value>>,
    pub(crate) cover: OnceCell<Rc<card::Cover>>,
    pub(crate) backdrop: OnceCell<Rc<card::Backdrop>>,
    css: OnceCell<gtk::CssProvider>,
    pub(crate) dark: Cell<bool>,
    hold: RefCell<Option<gio::ApplicationHoldGuard>>,
}

thread_local! {
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

pub(crate) fn app() -> Rc<App> {
    APP.with(|a| a.borrow().clone()).expect("the widgets app is set up")
}

impl App {
    fn new(gapp: gio::Application, hosted: bool) -> Rc<App> {
        let me = Rc::new(App {
            gapp: gapp.clone(),
            hosted,
            windows: RefCell::default(),
            settling: RefCell::default(),
            chooser: RefCell::default(),
            scan_win: RefCell::default(),
            conf: Rc::new(RefCell::new(json!({}))),
            cover: OnceCell::new(),
            backdrop: OnceCell::new(),
            css: OnceCell::new(),
            dark: Cell::new(false),
            hold: RefCell::default(),
        });
        APP.with(|a| *a.borrow_mut() = Some(me.clone()));
        gapp.connect_startup(|_| app().setup());
        gapp.connect_command_line(|_, cl| {
            let args: Vec<String> = cl.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
            app().command_line(&args)
        });
        me
    }

    pub(crate) fn adopt(&self, w: &impl IsA<gtk::Window>) {
        if let Some(a) = self.gapp.downcast_ref::<gtk::Application>() {
            w.set_application(Some(a));
        }
    }

    fn setup(&self) {
        *self.hold.borrow_mut() = Some(self.gapp.hold());
        let mut conf = crate::pyjson::load(&conf_path(), json!({}));
        if !conf.is_object() {
            conf = json!({});
        }
        let o = conf.as_object_mut().unwrap();
        if !o.contains_key("widgets") {
            o.insert("widgets".into(), json!({}));
        }
        *self.conf.borrow_mut() = conf;
        let _ = self.cover.set(card::Cover::new());
        let _ = self.backdrop.set(card::Backdrop::new());
        if let Some(screen) = gdk::Screen::default() {
            gtk::StyleContext::add_provider_for_screen(&screen, self.css.get_or_init(gtk::CssProvider::new), gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            screen.connect_monitors_changed(|_| app().screen_changed());
            screen.connect_size_changed(|_| app().screen_changed());
        }
        self.apply_theme();
        if let Some(s) = gtk::Settings::default() {
            s.connect_gtk_theme_name_notify(|_| app().apply_theme());
        }
    }

    /// The screen turned or a monitor came or went. The window manager shoves the cards to
    /// fit meanwhile; none of that is saved, and each card goes back to its spot for the new
    /// shape once things have settled.
    fn screen_changed(&self) {
        for (_, w) in self.windows.borrow().iter() {
            if let Some(id) = w.save_id.take() {
                id.remove();
            }
        }
        if let Some(id) = self.settling.take() {
            id.remove();
        }
        let id = glib::timeout_add_local_once(Duration::from_millis(1500), || {
            let a = app();
            a.settling.replace(None);
            a.replace_all();
            let id = glib::timeout_add_local_once(Duration::from_millis(1500), || {
                app().settling.replace(None);
            });
            a.settling.replace(Some(id));
        });
        self.settling.replace(Some(id));
    }

    pub(crate) fn settling(&self) -> bool {
        self.settling.borrow().is_some()
    }

    pub(crate) fn screen_size() -> (i32, i32) {
        gdk::Screen::default().and_then(|s| s.root_window()).map(|w| (w.width(), w.height())).unwrap_or((0, 0))
    }

    /// A name for the screen's shape: its size and how many monitors.
    pub(crate) fn layout(&self) -> String {
        let (w, h) = Self::screen_size();
        let n = gdk::Display::default().map(|d| d.n_monitors()).unwrap_or(1);
        format!("{w}x{h} {n}")
    }

    fn apply_theme(&self) {
        self.dark.set(dark_mode());
        let css = format!("{}{CSS}", if self.dark.get() { THEME_DARK } else { THEME_LIGHT });
        if let Err(e) = self.css.get_or_init(gtk::CssProvider::new).load_from_data(css.as_bytes()) {
            eprintln!("desktop-widgets: {e}");
        }
        for (_, w) in self.windows.borrow().iter() {
            w.win.queue_draw();
        }
    }

    pub(crate) fn replace_all(&self) {
        if let Some(b) = self.backdrop.get() {
            b.clear();
        }
        for (_, w) in self.windows.borrow().iter() {
            w.place();
            w.win.queue_draw();
        }
    }

    pub(crate) fn save_conf(&self) {
        if let Err(e) = save_json(&conf_path(), &self.conf.borrow()) {
            eprintln!("desktop-widgets: could not save the settings: {e}");
        }
    }

    /// conf['widgets'][name] (made when missing).
    pub(crate) fn widget_conf<R>(&self, name: &str, f: impl FnOnce(&mut serde_json::Map<String, Value>) -> R) -> R {
        let mut conf = self.conf.borrow_mut();
        let widgets = conf["widgets"].as_object_mut().expect("widgets is an object");
        let w = widgets.entry(name).or_insert_with(|| json!({}));
        if !w.is_object() {
            *w = json!({});
        }
        f(w.as_object_mut().unwrap())
    }

    pub(crate) fn shown(&self, kind: Kind) -> bool {
        let conf = self.conf.borrow();
        match conf["widgets"].get(kind.name()).and_then(|w| w.get("on")) {
            None => true,
            Some(v) => truthy(v),
        }
    }

    pub(crate) fn set_shown(&self, kind: Kind, on: bool) {
        self.widget_conf(kind.name(), |w| w.insert("on".into(), Value::Bool(on)));
        self.save_conf();
        let have = self.windows.borrow().iter().any(|(k, _)| *k == kind);
        if on && !have {
            let card = Card::new(kind);
            self.windows.borrow_mut().push((kind, card.clone()));
            card.win.show_all();
        } else if !on && have {
            let card = {
                let mut ws = self.windows.borrow_mut();
                let i = ws.iter().position(|(k, _)| *k == kind).unwrap();
                ws.remove(i).1
            };
            unsafe { card.win.destroy() };
        }
        let chooser = self.chooser.borrow().clone();
        if let Some(c) = chooser {
            c.sync();
        }
    }

    pub(crate) fn put_widgets(&self) {
        for kind in WIDGETS {
            if self.shown(kind) && !self.windows.borrow().iter().any(|(k, _)| *k == kind) {
                let card = Card::new(kind);
                self.windows.borrow_mut().push((kind, card.clone()));
                card.win.show_all();
            }
        }
    }

    fn command_line(&self, args: &[String]) -> i32 {
        let has = |a: &str| args.iter().any(|x| x == a);
        let first_run = self.windows.borrow().is_empty();
        if first_run && !has("--quit") {
            self.put_widgets();
        }
        if has("--quit") {
            if self.hosted {
                // the program around us goes on: just take them away
                let wins: Vec<gtk::Window> = self.windows.borrow().iter().map(|(_, c)| c.win.clone()).collect();
                let chooser = self.chooser.borrow().as_ref().map(|c| c.win.clone());
                let scan = self.scan_win.borrow().clone();
                for w in wins.into_iter().chain(chooser).chain(scan) {
                    unsafe { w.destroy() };
                }
                self.windows.borrow_mut().clear();
            } else {
                self.gapp.quit();
            }
        } else if has("--scan") {
            self.storage_scan();
        } else if !has("--background") && !(first_run && has("--quiet")) {
            self.show_chooser();
        }
        0
    }

    pub(crate) fn storage_scan(&self) {
        let have = self.scan_win.borrow().clone();
        if let Some(w) = have {
            w.present();
            return;
        }
        let w = scan::StorageScan::open();
        w.connect_destroy(|_| {
            app().scan_win.replace(None);
        });
        self.scan_win.replace(Some(w));
    }

    pub(crate) fn show_chooser(&self) {
        let have = self.chooser.borrow().clone();
        if let Some(c) = have {
            c.win.present();
            return;
        }
        let c = chooser::Chooser::new();
        c.win.connect_destroy(|_| {
            app().chooser.replace(None);
        });
        self.chooser.replace(Some(c));
    }
}

/// Python's truth of a JSON value.
pub(crate) fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// For cc-tray: put the widgets up from inside the calling program. Running desktop-widgets
/// still works: it hands its arguments over to this one. None when the widgets are switched
/// off at login or a separate copy already runs.
pub fn host() -> Option<Rc<App>> {
    if !crate::autostart::enabled("desktop-widgets") {
        return None;
    }
    let gapp = gio::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    let me = App::new(gapp, true);
    if let Err(e) = me.gapp.register(gio::Cancellable::NONE) {
        eprintln!("desktop-widgets: could not host the widgets: {e}");
        APP.with(|a| a.borrow_mut().take());
        return None;
    }
    if me.gapp.is_remote() {
        APP.with(|a| a.borrow_mut().take());
        return None;
    }
    me.put_widgets();
    Some(me)
}

/// desktop-widgets on its own: one single-instance program; a second start hands its
/// arguments to the first (or to cc-tray, when that hosts the widgets).
pub fn run_standalone() -> i32 {
    glib::set_prgname(Some("desktop-widgets"));
    let args: Vec<String> = std::env::args().collect();
    let gapp = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    let _me = App::new(gapp.clone().upcast(), false);
    gapp.run_with_args(&args).into()
}

#[cfg(test)]
mod tests {
    use super::teams_app_link;

    #[test]
    fn only_teams_meetings_go_to_the_teams_app() {
        assert_eq!(
            teams_app_link("https://teams.microsoft.com/l/meetup-join/19%3ameeting_a/0?context=%7B%7D").as_deref(),
            Some("msteams://teams.microsoft.com/l/meetup-join/19%3ameeting_a/0?context=%7B%7D")
        );
        assert_eq!(teams_app_link("https://teams.live.com/meet/123?p=x").as_deref(), Some("msteams://teams.live.com/meet/123?p=x"));
        for other in ["https://teams.microsoft.com/", "https://zoom.us/j/1", "https://meet.google.com/abc",
                      "https://teams.microsoft.com.evil.example/meet/1", "http://teams.live.com/meet/1"] {
            assert_eq!(teams_app_link(other), None, "{other}");
        }
    }
}
