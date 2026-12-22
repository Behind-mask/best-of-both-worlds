//! Settings: every setting in one window, like macOS System Settings (and Windows Settings).
//! A sidebar on the left, the chosen page on the right.
//!   system-settings                     opens on the first page
//!   system-settings PAGE [ARGS…]        opens on one page, e.g. network, wallpaper,
//!                                       default-apps --links, display, keyboard, power
//! Three kinds of page:
//!   our own      Network, Wallpaper, Default Apps (built in)
//!   Xfce's own   Display, Keyboard, Mouse, Power… shown inside this window, the way Xfce's
//!                Settings Manager does it (the dialog is started with --socket-id)
//!   other apps   Bluetooth, Sound, Printers… which can only open in their own window: the
//!                page says what it is and has an Open button
//! Settings apps not named below are listed under "More", so nothing goes missing.
//!
//! The same program as the Python `system-settings` it replaces (with its pages in
//! ~/.local/share/bobw-settings/pages), with the same application id.

mod default_apps;
mod network;
mod py;
mod ui;
mod wallpaper;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use ui::label;

const APP_ID: &str = "local.bobw.Settings";

type Item = (&'static str, Option<&'static str>, &'static str, Option<&'static str>);

// page id, desktop file (None for our own pages), name, icon
const SECTIONS: &[(Option<&str>, &[Item])] = &[
    (None, &[
        ("network", None, "Network", Some("preferences-system-network")),
        ("bluetooth", Some("blueman-manager"), "Bluetooth", None),
    ]),
    (Some("Devices"), &[
        ("display", Some("xfce-display-settings"), "Displays", None),
        ("sound", Some("org.pulseaudio.pavucontrol"), "Sound", None),
        ("mouse", Some("xfce-mouse-settings"), "Mouse & Touchpad", None),
        ("keyboard", Some("xfce-keyboard-settings"), "Keyboard", None),
        ("touch-keyboard", Some("onboard-settings"), "Touch Keyboard", None),
        ("power", Some("xfce4-power-manager-settings"), "Battery & Power", None),
        ("printers", Some("system-config-printer"), "Printers", None),
        ("drives", Some("thunar-volman-settings"), "Removable Drives", None),
        ("disks", Some("org.gnome.DiskUtility"), "Disks", None),
    ]),
    (Some("Personalization"), &[
        ("appearance", Some("xfce-ui-settings"), "Appearance", None),
        ("wallpaper", None, "Wallpaper", Some("preferences-desktop-wallpaper")),
        ("themes", Some("lite-thememanager"), "Themes", None),
        ("desktop", Some("xfce-backdrop-settings"), "Desktop & Icons", None),
        ("panel", Some("panel-preferences"), "Top Bar & Dock", None),
        ("notifications", Some("xfce4-notifyd-config"), "Notifications", None),
        ("windows", Some("xfce-wm-settings"), "Windows", None),
        ("window-tweaks", Some("xfce-wmtweaks-settings"), "Window Tweaks", None),
        ("workspaces", Some("xfce-workspaces-settings"), "Workspaces", None),
        ("scaling", Some("lite-dpi"), "Scaling (HiDPI)", None),
    ]),
    (Some("Apps"), &[
        ("default-apps", None, "Default Apps", Some("preferences-desktop-default-applications")),
        ("startup", Some("xfce-session-settings"), "Startup & Session", None),
        ("files", Some("thunar-settings"), "File Manager", None),
        ("clipboard", Some("xfce4-clipman-settings"), "Clipboard", None),
        ("menu", Some("menulibre"), "Menu Editor", None),
    ]),
    (Some("System"), &[
        ("users", Some("lite-usermanager"), "Users", None),
        ("about-me", Some("org.bluesabre.Mugshot"), "About Me", None),
        ("date-time", Some("lite-timedate"), "Date & Time", None),
        ("language", Some("gnome-language-selector"), "Language & Region", None),
        ("accessibility", Some("xfce4-accessibility-settings"), "Accessibility", None),
        ("updates", Some("lite-updates"), "Software Update", None),
        ("software-sources", Some("lite-software-sources"), "Software Sources", None),
        ("drivers", Some("litedrivermanager"), "Drivers", None),
        ("firewall", Some("firewall-config"), "Firewall", None),
        ("about", Some("lite-about"), "About This Computer", None),
    ]),
    (Some("Advanced"), &[
        ("color", Some("xfce4-color-settings"), "Color Profiles", None),
        ("settings-editor", Some("xfce4-settings-editor"), "Settings Editor", None),
    ]),
];

fn keywords(pid: &str) -> &'static str {
    match pid {
        "network" => "wifi wi-fi wireless ethernet wired ip dns vpn internet connection",
        "wallpaper" => "background picture desktop lock screen login photo",
        "default-apps" => "browser email mail open with file type link default preferred mime pdf music video",
        _ => "",
    }
}

/// Settings apps that are not listed under "More": this window replaces them, or a page
/// already opens them.
const HIDDEN: &[&str] = &["system-settings", "xfce-settings-manager", "control-center", "network-settings",
    "wallpaper-settings", "default-apps", "xfce4-mime-settings", "nm-connection-editor"];

const CSS: &str = "
.st-sidebar { background-color: alpha(currentColor, 0.035); }
.st-sidebar list { background: transparent; }
.st-sidebar row { padding: 5px 8px; margin: 1px 8px; border-radius: 7px; }
.st-sidebar row:selected { background-color: #0a7aff; color: #ffffff; }
.st-header { font-weight: 700; font-size: 11px; opacity: 0.55; margin: 12px 16px 3px 16px; }
.st-name { font-size: 13px; }
.st-title { font-weight: 700; font-size: 15px; }
.st-big { font-weight: 700; font-size: 20px; }
.st-sub { font-size: 12px; opacity: 0.7; }
.st-search { margin: 12px 10px 4px 10px; }
";

/// A page of the window. Every method but `widget` is optional, as with the Python pages.
pub trait Page {
    fn widget(&self) -> gtk::Widget;
    fn enter(self: Rc<Self>) {}
    fn leave(&self) {}
    fn open(&self, _args: &[String]) {}
    fn on_key(&self, _ev: &gdk::EventKey) -> bool {
        false
    }
}

struct Entry {
    section: Option<String>,
    pid: String,
    app: Option<gio::DesktopAppInfo>,
    name: String,
    icon: Option<String>,
}

fn desktop_app(did: &str) -> Option<gio::DesktopAppInfo> {
    gio::DesktopAppInfo::new(&format!("{did}.desktop"))
}

/// The id without its last 8 characters (".desktop"), as Python's `id[:-8]`
fn strip_desktop(id: &str) -> String {
    let n = id.chars().count();
    id.chars().take(n.saturating_sub(8)).collect()
}

/// sidebar order, apps that aren't here left out
fn entries() -> Vec<Entry> {
    let mut out = Vec::new();
    let mut used = Vec::new();
    for (section, items) in SECTIONS {
        for &(pid, did, name, icon) in *items {
            let entry = |app| Entry {
                section: section.map(String::from),
                pid: pid.into(),
                app,
                name: name.into(),
                icon: icon.map(String::from),
            };
            match did {
                None => out.push(entry(None)),
                Some(did) => {
                    if let Some(app) = desktop_app(did) {
                        out.push(entry(Some(app)));
                        used.push(did.to_string());
                    }
                }
            }
        }
    }
    let mut more = Vec::new();
    for a in gio::AppInfo::all() {
        let did = strip_desktop(a.id().as_deref().unwrap_or(""));
        let Ok(d) = a.clone().downcast::<gio::DesktopAppInfo>() else { continue };
        let cats = d.categories().map(|c| c.to_string()).unwrap_or_default();
        let cats: Vec<&str> = cats.split(';').collect();
        if !a.should_show() || used.contains(&did) || HIDDEN.contains(&did.as_str())
            || !(cats.contains(&"Settings") || cats.contains(&"X-XFCE-SettingsDialog"))
        {
            continue;
        }
        more.push(Entry { section: Some("More".into()), pid: did, name: a.display_name().to_string(), app: Some(d), icon: None });
    }
    more.sort_by_cached_key(|e| py::casefold(&e.name));
    out.extend(more);
    out
}

/// The app's command as a list, without %u, %F… placeholders.
fn command(app: &gio::DesktopAppInfo) -> Vec<String> {
    let cmd = app.commandline().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    match py::shlex_split(&cmd) {
        Ok(argv) => argv.into_iter().filter(|a| !(a.chars().count() == 2 && a.starts_with('%'))).collect(),
        Err(_) => Vec::new(),
    }
}

/// The page's icon; a plain settings icon when the icon theme hasn't got the app's.
fn icon_image(app: Option<&gio::DesktopAppInfo>, icon: Option<&str>, size: i32) -> gtk::Image {
    let theme = gtk::IconTheme::default();
    let mut gicon: Option<gio::Icon> = match icon {
        Some(i) => Some(gio::ThemedIcon::new(i).upcast()),
        None => app.and_then(|a| a.icon()),
    };
    if let Some(t) = gicon.as_ref().and_then(|g| g.downcast_ref::<gio::ThemedIcon>()) {
        if !t.names().iter().any(|n| theme.as_ref().is_some_and(|th| th.has_icon(n))) {
            gicon = None;
        }
    }
    if let Some(f) = gicon.as_ref().and_then(|g| g.downcast_ref::<gio::FileIcon>()) {
        if !f.file().query_exists(gio::Cancellable::NONE) {
            gicon = None;
        }
    }
    let gicon = gicon.unwrap_or_else(|| gio::ThemedIcon::new("preferences-system").upcast());
    let img = gtk::Image::from_gicon(&gicon, gtk::IconSize::Dnd);
    img.set_pixel_size(size);
    img
}

fn page_margins(w: &impl IsA<gtk::Widget>) {
    w.set_margin_top(18);
    w.set_margin_bottom(18);
    w.set_margin_start(22);
    w.set_margin_end(22);
}

fn launch(app: &gio::DesktopAppInfo) {
    let ctx = gdk::Display::default().and_then(|d| d.app_launch_context());
    if let Err(e) = app.launch(&[], ctx.as_ref()) {
        eprintln!("settings: {}", e.message());
    }
}

// ------------------------------------------------------------------ pages from other apps

/// An Xfce settings dialog shown inside this window (it plugs into a Gtk.Socket).
struct EmbedPage {
    app: gio::DesktopAppInfo,
    name: String,
    proc: RefCell<Option<gio::Subprocess>>,
    gen: Cell<u64>,
    plugged: Cell<bool>,
    widget: gtk::Box,
    holder: gtk::Box,
}

impl EmbedPage {
    fn new(app: gio::DesktopAppInfo, name: &str) -> Rc<Self> {
        let widget = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let head = label(name, "st-title");
        head.set_margin_top(18);
        head.set_margin_start(22);
        widget.pack_start(&head, false, false, 0);
        let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
        widget.pack_start(&holder, true, true, 0);
        Rc::new(EmbedPage { app, name: name.into(), proc: RefCell::default(), gen: Cell::new(0), plugged: Cell::new(false), widget, holder })
    }

    fn clear(&self) {
        for c in self.holder.children() {
            unsafe { c.destroy() };
        }
    }

    fn note(&self, text: &str, button: Option<(String, Box<dyn Fn()>)>) {
        self.clear();
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 12);
        bx.set_valign(gtk::Align::Center);
        bx.set_halign(gtk::Align::Center);
        let l = label(text, "st-sub");
        l.set_justify(gtk::Justification::Center);
        l.set_xalign(0.5);
        l.set_line_wrap(true);
        l.set_max_width_chars(50);
        bx.pack_start(&l, false, false, 0);
        if let Some((text, cb)) = button {
            let b = gtk::Button::with_label(&text);
            b.set_halign(gtk::Align::Center);
            b.connect_clicked(move |_| cb());
            bx.pack_start(&b, false, false, 0);
        }
        self.holder.pack_start(&bx, true, true, 0);
        self.holder.show_all();
    }

    fn check(self: &Rc<Self>, gen: u64) {
        if gen == self.gen.get() && self.proc.borrow().is_some() && !self.plugged.get() {
            self.leave();
            let me = self.clone();
            self.note(&format!("{} did not open here.", self.name),
                      Some((format!("Open {}", self.name), Box::new(move || launch(&me.app)))));
        }
    }

    /// The dialog closed itself (its own Close button): offer to show it again.
    fn on_gone(self: &Rc<Self>, gen: u64) {
        if gen != self.gen.get() {
            return;
        }
        if let Some(p) = self.proc.borrow_mut().take() {
            p.send_signal(15);
        }
        self.gen.set(self.gen.get() + 1);
        let me = self.clone();
        glib::idle_add_local_once(move || {
            let again = me.clone();
            me.note(&format!("{} was closed.", me.name),
                    Some(("Show Again".into(), Box::new(move || again.clone().enter()))));
        });
    }
}

impl Page for EmbedPage {
    fn widget(&self) -> gtk::Widget {
        self.widget.clone().upcast()
    }

    fn enter(self: Rc<Self>) {
        if self.proc.borrow().is_some() {
            return;
        }
        self.gen.set(self.gen.get() + 1);
        let gen = self.gen.get();
        self.clear();
        let sock = gtk::Socket::new();
        sock.set_hexpand(true);
        sock.set_vexpand(true);
        self.holder.pack_start(&sock, true, true, 0);
        self.holder.show_all();
        sock.realize();
        self.plugged.set(false);
        let me = self.clone();
        sock.connect_plug_added(move |_| me.plugged.set(true));
        let me = self.clone();
        sock.connect_plug_removed(move |_| {
            me.on_gone(gen);
            true
        });
        let mut argv = command(&self.app);
        argv.push("--socket-id".into());
        argv.push(sock.id().to_string());
        let args: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
        let p = match gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
            Ok(p) => p,
            Err(e) => {
                self.note(&format!("{} could not start ({}).", self.name, e.message()), None);
                return;
            }
        };
        *self.proc.borrow_mut() = Some(p.clone());
        let me = self.clone();
        p.wait_async(gio::Cancellable::NONE, move |_| {
            if gen == me.gen.get() {
                *me.proc.borrow_mut() = None;
                me.on_gone(gen);
            }
        });
        let me = self.clone();
        glib::timeout_add_seconds_local_once(10, move || me.check(gen));
    }

    /// Another page was chosen: close this dialog, as Xfce's Settings Manager does.
    fn leave(&self) {
        self.gen.set(self.gen.get() + 1);
        if let Some(p) = self.proc.borrow_mut().take() {
            p.send_signal(15);
        }
        self.clear();
    }
}

/// An app that can only open in its own window: what it is, and an Open button.
struct LaunchPage(gtk::Box);

impl LaunchPage {
    fn new(app: gio::DesktopAppInfo, name: &str) -> Rc<Self> {
        let w = gtk::Box::new(gtk::Orientation::Vertical, 10);
        page_margins(&w);
        w.pack_start(&label(name, "st-title"), false, false, 0);
        let mid = gtk::Box::new(gtk::Orientation::Vertical, 10);
        mid.set_valign(gtk::Align::Center);
        mid.set_halign(gtk::Align::Center);
        mid.pack_start(&icon_image(Some(&app), None, 72), false, false, 0);
        let big = label(&app.display_name(), "st-big");
        big.set_xalign(0.5);
        mid.pack_start(&big, false, false, 0);
        if let Some(desc) = app.description().filter(|d| !d.is_empty()) {
            let l = label(&desc, "st-sub");
            l.set_xalign(0.5);
            l.set_line_wrap(true);
            l.set_justify(gtk::Justification::Center);
            l.set_max_width_chars(48);
            mid.pack_start(&l, false, false, 0);
        }
        let b = gtk::Button::with_label(&format!("Open {name}…"));
        b.set_halign(gtk::Align::Center);
        b.set_margin_top(6);
        b.style_context().add_class("suggested-action");
        b.connect_clicked(move |_| launch(&app));
        mid.pack_start(&b, false, false, 0);
        let l = label("Opens in its own window.", "st-sub");
        l.set_xalign(0.5);
        mid.pack_start(&l, false, false, 0);
        w.pack_start(&mid, true, true, 0);
        Rc::new(LaunchPage(w))
    }
}

impl Page for LaunchPage {
    fn widget(&self) -> gtk::Widget {
        self.0.clone().upcast()
    }
}

// ------------------------------------------------------------------ the window

struct Row {
    row: gtk::ListBoxRow,
    pid: String,
    app: Option<gio::DesktopAppInfo>,
    section: Option<String>,
    name: String,
    words: String,
}

#[derive(Default)]
struct Settings {
    win: RefCell<Option<gtk::ApplicationWindow>>,
    search: RefCell<Option<gtk::SearchEntry>>,
    list: RefCell<Option<gtk::ListBox>>,
    stack: RefCell<Option<gtk::Stack>>,
    rows: RefCell<Vec<Rc<Row>>>,
    /// page id -> row, in the order first seen (a later row with the same id replaces it)
    ids: RefCell<Vec<(String, Rc<Row>)>>,
    pages: RefCell<HashMap<String, Rc<dyn Page>>>,
    current: RefCell<Option<Rc<dyn Page>>>,
}

impl Settings {
    fn row_of(&self, r: &gtk::ListBoxRow) -> Option<Rc<Row>> {
        self.rows.borrow().iter().find(|x| &x.row == r).cloned()
    }

    fn by_id(&self, pid: &str) -> Option<Rc<Row>> {
        self.ids.borrow().iter().find(|(k, _)| k == pid).map(|(_, r)| r.clone())
    }

    fn command_line(self: &Rc<Self>, app: &gtk::Application, args: Vec<String>) {
        if self.win.borrow().is_none() {
            self.build(app);
        }
        let mut pid = args.first().cloned();
        if pid.as_deref().and_then(|p| self.by_id(p)).is_none() {
            // also accept the desktop file name, e.g. xfce-display-settings
            let want = format!("{}.desktop", pid.as_deref().unwrap_or("None"));
            pid = self.ids.borrow().iter()
                .find(|(_, r)| r.app.as_ref().and_then(|a| a.id()).is_some_and(|id| id == want))
                .map(|(k, _)| k.clone());
        }
        let pid = pid.or_else(|| self.ids.borrow().first().map(|(k, _)| k.clone()));
        if let Some(pid) = pid {
            self.select(&pid, &args[args.len().min(1)..]);
        }
        if let Some(w) = self.win.borrow().as_ref() {
            w.present();
        }
    }

    fn build(self: &Rc<Self>, app: &gtk::Application) {
        let prov = gtk::CssProvider::new();
        let _ = prov.load_from_data(CSS.as_bytes());
        if let Some(screen) = gdk::Screen::default() {
            gtk::StyleContext::add_provider_for_screen(&screen, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let win = gtk::ApplicationWindow::new(app);
        win.set_title("Settings");
        win.set_default_size(1000, 700);
        win.set_icon_name(Some("preferences-system"));
        win.set_position(gtk::WindowPosition::Center);
        let me = Rc::downgrade(self);
        win.connect_key_press_event(move |_, ev| match me.upgrade() {
            Some(me) if me.on_key(ev) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        let me = Rc::downgrade(self);
        win.connect_destroy(move |_| {
            if let Some(me) = me.upgrade() {
                me.leave_current();
            }
        });
        *self.win.borrow_mut() = Some(win.clone());

        let paned = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let side = gtk::Box::new(gtk::Orientation::Vertical, 0);
        side.style_context().add_class("st-sidebar");
        side.set_size_request(240, -1);
        let search = gtk::SearchEntry::new();
        search.set_placeholder_text(Some("Search"));
        search.style_context().add_class("st-search");
        let me = Rc::downgrade(self);
        search.connect_search_changed(move |_| {
            if let Some(me) = me.upgrade() {
                me.on_search();
            }
        });
        let me = Rc::downgrade(self);
        search.connect_activate(move |_| {
            if let Some(me) = me.upgrade() {
                me.on_search_activate();
            }
        });
        side.pack_start(&search, false, false, 0);
        *self.search.borrow_mut() = Some(search);

        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::Browse);
        let me = Rc::downgrade(self);
        list.set_header_func(Some(Box::new(move |row, before| {
            let Some(me) = me.upgrade() else { return };
            let (Some(r), b) = (me.row_of(row), before.and_then(|b| me.row_of(b))) else { return };
            if b.is_none_or(|b| b.section != r.section) {
                let h = r.section.as_deref().map(|s| label(s, "st-header").upcast::<gtk::Widget>());
                row.set_header(h.as_ref());
            } else {
                row.set_header(None::<&gtk::Widget>);
            }
        })));
        let me = Rc::downgrade(self);
        list.set_filter_func(Some(Box::new(move |row| {
            let Some(me) = me.upgrade() else { return true };
            me.row_of(row).is_none_or(|r| me.visible(&r))
        })));
        for e in entries() {
            let row = gtk::ListBoxRow::new();
            let mut words = vec![e.name.clone(), e.pid.replace('-', " "), keywords(&e.pid).to_string()];
            if let Some(app) = &e.app {
                words.push(app.display_name().to_string());
                words.push(app.description().map(|d| d.to_string()).unwrap_or_default());
                words.push(app.keywords().iter().map(|k| k.to_string()).collect::<Vec<_>>().join(" "));
            }
            let bx = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            bx.pack_start(&icon_image(e.app.as_ref(), e.icon.as_deref(), 22), false, false, 0);
            let l = label(&e.name, "st-name");
            l.set_ellipsize(pango::EllipsizeMode::End);
            bx.pack_start(&l, true, true, 0);
            row.add(&bx);
            list.add(&row);
            let r = Rc::new(Row { row, words: py::casefold(&words.join(" ")), pid: e.pid, app: e.app, section: e.section, name: e.name });
            self.rows.borrow_mut().push(r.clone());
            let mut ids = self.ids.borrow_mut();
            match ids.iter_mut().find(|(k, _)| *k == r.pid) {
                Some(slot) => slot.1 = r,
                None => ids.push((r.pid.clone(), r)),
            }
        }
        let me = Rc::downgrade(self);
        list.connect_row_selected(move |_, row| {
            if let (Some(me), Some(row)) = (me.upgrade(), row) {
                if let Some(r) = me.row_of(row) {
                    me.show(&r);
                }
            }
        });
        let sc = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        sc.set_hscrollbar_policy(gtk::PolicyType::Never);
        sc.add(&list);
        side.pack_start(&sc, true, true, 0);
        paned.pack_start(&side, false, false, 0);
        paned.pack_start(&gtk::Separator::new(gtk::Orientation::Vertical), false, false, 0);
        *self.list.borrow_mut() = Some(list);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::Crossfade);
        stack.set_transition_duration(120);
        stack.set_hexpand(true);
        paned.pack_start(&stack, true, true, 0);
        *self.stack.borrow_mut() = Some(stack);
        win.add(&paned);
        win.show_all();
    }

    // ------------------------------------------------------------ sidebar
    fn visible(&self, row: &Row) -> bool {
        let q = self.search.borrow().as_ref().map(|s| s.text().to_string()).unwrap_or_default();
        let q = py::casefold(py::strip(&q));
        let ok = py::words(&q).all(|w| row.words.contains(w));
        ok
    }

    fn on_search(&self) {
        if let Some(l) = self.list.borrow().as_ref() {
            l.invalidate_filter();
            l.invalidate_headers();
        }
    }

    fn on_search_activate(&self) {
        let list = self.list.borrow().clone();
        let Some(list) = list else { return };
        for w in list.children() {
            let Ok(row) = w.downcast::<gtk::ListBoxRow>() else { continue };
            if row.is_child_visible() && self.row_of(&row).is_some_and(|r| self.visible(&r)) {
                list.select_row(Some(&row));
                return;
            }
        }
    }

    fn select(&self, pid: &str, args: &[String]) {
        let Some(row) = self.by_id(pid) else { return };
        let list = self.list.borrow().clone().unwrap();
        if list.selected_row().as_ref() != Some(&row.row) {
            list.select_row(Some(&row.row)); // shows the page through row-selected
        }
        let page = self.pages.borrow().get(pid).cloned();
        if let (false, Some(page)) = (args.is_empty(), page) {
            page.open(args);
        }
    }

    // ------------------------------------------------------------ pages
    fn make(&self, row: &Row) -> Rc<dyn Page> {
        let win: gtk::Window = self.win.borrow().clone().unwrap().upcast();
        match row.pid.as_str() {
            "network" if row.app.is_none() => return network::Page::new(),
            "wallpaper" if row.app.is_none() => return wallpaper::Page::new(win),
            "default-apps" if row.app.is_none() => return default_apps::Page::new(win),
            _ => {}
        }
        let app = row.app.clone().unwrap();
        if app.boolean("X-XfcePluggable") {
            EmbedPage::new(app, &row.name)
        } else {
            LaunchPage::new(app, &row.name)
        }
    }

    fn show(&self, row: &Row) {
        let page = self.pages.borrow().get(&row.pid).cloned();
        if let (Some(p), Some(c)) = (&page, self.current.borrow().as_ref()) {
            if Rc::ptr_eq(p, c) {
                return;
            }
        }
        self.leave_current();
        let stack = self.stack.borrow().clone().unwrap();
        let page = match page {
            Some(p) => p,
            None => {
                let p = self.make(row);
                self.pages.borrow_mut().insert(row.pid.clone(), p.clone());
                stack.add_named(&p.widget(), &row.pid);
                p.widget().show_all();
                p
            }
        };
        *self.current.borrow_mut() = Some(page.clone());
        stack.set_visible_child(&page.widget());
        if let Some(w) = self.win.borrow().as_ref() {
            w.set_title(&format!("Settings – {}", row.name));
        }
        page.enter();
    }

    fn leave_current(&self) {
        let cur = self.current.borrow().clone();
        if let Some(c) = cur {
            c.leave();
        }
    }

    fn on_key(&self, ev: &gdk::EventKey) -> bool {
        use gdk::keys::constants as k;
        let ctrl = ev.state().contains(gdk::ModifierType::CONTROL_MASK);
        let key = ev.keyval();
        if (key == k::w || key == k::q) && ctrl {
            let w = self.win.borrow().clone();
            if let Some(w) = w {
                unsafe { w.destroy() };
            }
            return true;
        }
        let cur = self.current.borrow().clone();
        if cur.is_some_and(|c| c.on_key(ev)) {
            return true;
        }
        if key == k::f && ctrl {
            if let Some(s) = self.search.borrow().as_ref() {
                s.grab_focus();
            }
            return true;
        }
        false
    }
}

/// gtk_init_check with the real argv, as PyGObject does on `import Gtk`.
fn gtk_init_args() -> Vec<String> {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let owned: Vec<CString> = args.iter().map(|a| CString::new(a.as_bytes()).unwrap_or_default()).collect();
    let mut ptrs: Vec<*mut libc::c_char> = owned.iter().map(|c| c.as_ptr() as *mut _).collect();
    ptrs.push(std::ptr::null_mut());
    let mut argc = args.len() as libc::c_int;
    let mut argv = ptrs.as_mut_ptr();
    let ok = unsafe { gtk::ffi::gtk_init_check(&mut argc, &mut argv) } != 0;
    let rest = (0..argc as usize)
        .map(|i| unsafe { CStr::from_ptr(*argv.add(i)) }.to_string_lossy().into_owned())
        .collect();
    if ok {
        unsafe { gtk::set_initialized() };
    }
    rest
}

fn main() {
    let args = gtk_init_args();
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    let st: Rc<Settings> = Rc::default();
    app.connect_command_line(move |app, cl| {
        // Always answer: a second `system-settings PAGE` waits here until this returns.
        let args: Vec<String> = cl.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
        st.command_line(app, args);
        0
    });
    std::process::exit(app.run_with_args(&args).value());
}
