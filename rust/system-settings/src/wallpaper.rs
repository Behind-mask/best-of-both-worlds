//! Settings > Wallpaper: choose the desktop picture and the lock/login screen picture separately.
//! Desktop: sets every xfce4-desktop "last-image". Lock screen: saves a 1920x1080 copy to
//! /var/lib/bobw-greeter/wallpaper.jpg, which the login/lock screen reads (folder made by
//! greeter/setup.sh and owned by you, so no password is needed).

use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::os::unix::fs::MetadataExt;
use std::process::Command;
use std::rc::Rc;

use gtk::gdk_pixbuf::{InterpType, Pixbuf};
use gtk::prelude::*;
use gtk::{cairo, gdk, glib};

use crate::py;
use crate::ui::{self, label};

const LOCK_DIR: &str = "/var/lib/bobw-greeter";
const LOCK_FILE: &str = "/var/lib/bobw-greeter/wallpaper.jpg";
const LOCK_FALLBACK: &str = "/usr/share/bobw-greeter/wallpaper.jpg";
const EXTS: [&str; 4] = [".jpg", ".jpeg", ".png", ".webp"];
const PW: i32 = 300; // preview size
const PH: i32 = 169;
const TW: i32 = 144; // gallery thumbnail size
const TH: i32 = 81;

const CSS: &str = "
.wp-page-title { font-weight: 700; font-size: 15px; }
.wp-title { font-weight: 700; font-size: 13px; }
.wp-sub { font-size: 11px; opacity: 0.7; }
.wp-thumb { padding: 3px; border-radius: 9px; background: transparent; border: none; box-shadow: none; }
.wp-thumb:hover { background: alpha(#0a7aff, 0.25); }
.wp-thumb.selected { background: #0a7aff; }
.wp-msg { color: #ff453a; font-size: 12px; }
";

/// os.path.expanduser('~')
fn home_env() -> String {
    let h = std::env::var("HOME").unwrap_or_else(|_| glib::home_dir().to_string_lossy().into_owned());
    let h = h.trim_end_matches('/');
    if h.is_empty() { "/".into() } else { h.into() }
}

/// os.path.join(a, b)
fn join(a: &str, b: &str) -> String {
    if a.ends_with('/') { format!("{a}{b}") } else { format!("{a}/{b}") }
}

fn folders() -> Vec<String> {
    let h = home_env();
    vec![join(&h, "Pictures"), join(&h, ".local/share/backgrounds"), "/usr/share/backgrounds".into(),
         "/usr/share/xfce4/backdrops".into()]
}

fn thumbs_dir() -> String {
    let cache = std::env::var("XDG_CACHE_HOME").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| join(&home_env(), ".cache"));
    join(&cache, "wallpaper-settings")
}

fn xfconf(args: &[&str]) -> String {
    Command::new("xfconf-query").arg("-c").arg("xfce4-desktop").args(args).output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn desktop_props() -> Vec<String> {
    py::words(&xfconf(&["-l"])).filter(|p| p.ends_with("/last-image")).map(String::from).collect()
}

fn monitor_name() -> String {
    let Some(d) = gdk::Display::default() else { return String::new() };
    d.primary_monitor().or_else(|| d.monitor(0)).and_then(|m| m.model()).map(|s| s.to_string()).unwrap_or_default()
}

/// Desktop picture path.
fn current_desktop(name: &str) -> String {
    let props = desktop_props();
    for p in &props {
        if !name.is_empty() && p.contains(&format!("/monitor{name}/workspace0/")) {
            return py::strip(&xfconf(&["-p", p])).to_string();
        }
    }
    props.first().map(|p| py::strip(&xfconf(&["-p", p])).to_string()).unwrap_or_default()
}

fn current_lock() -> String {
    [LOCK_FILE, LOCK_FALLBACK].iter().find(|p| py::isfile(p)).map(|p| p.to_string()).unwrap_or_default()
}

/// Python's round(): halves to even
fn pyround(x: f64) -> i32 {
    x.round_ties_even() as i32
}

fn cover(pb: &Pixbuf, w: i32, h: i32) -> Option<Pixbuf> {
    let s = (w as f64 / pb.width() as f64).max(h as f64 / pb.height() as f64);
    let sw = w.max(pyround(pb.width() as f64 * s));
    let sh = h.max(pyround(pb.height() as f64 * s));
    let pb = pb.scale_simple(sw, sh, InterpType::Bilinear)?;
    pb.new_subpixbuf((sw - w) / 2, (sh - h) / 2, w, h).copy()
}

/// A w x h picture of path. Small copies are kept in ~/.cache/wallpaper-settings (the same
/// files the Python one made), so big photos are only decoded once.
fn load_cover(path: &str, w: i32, h: i32) -> Option<Pixbuf> {
    let st = std::fs::metadata(path).ok()?;
    let mtime_ns = st.mtime() as i128 * 1_000_000_000 + st.mtime_nsec() as i128;
    let key = format!("{}|{mtime_ns}|{}|{w}x{h}", py::realpath(path), st.size());
    let mut ck = glib::Checksum::new(glib::ChecksumType::Sha1)?;
    ck.update(key.as_bytes());
    let sum = ck.string()?;
    let dir = thumbs_dir();
    let cached = format!("{dir}/{sum}.png");
    if let Ok(pb) = Pixbuf::from_file(&cached) {
        return Some(pb);
    }
    // decode at a reduced size first: much faster for big photos
    let pb = Pixbuf::from_file_at_scale(path, w * 2, h * 2, true).ok()?;
    let pb = cover(&pb, w, h)?;
    if std::fs::create_dir_all(&dir).is_ok() {
        let tmp = format!("{cached}.tmp");
        if pb.savev(&tmp, "png", &[]).is_ok() {
            let _ = std::fs::rename(&tmp, &cached);
        }
    }
    Some(pb)
}

fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

/// time.strftime with the C library, as Python does
fn strftime(fmt: &str) -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let f = std::ffi::CString::new(fmt).unwrap();
        let mut buf = [0u8; 256];
        let n = libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), f.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

fn text(cr: &cairo::Context, s: &str, px: i32, weight: i32, y: f64, alpha: f64) {
    let lay = pangocairo::functions::create_layout(cr);
    lay.set_font_description(Some(&pango::FontDescription::from_string(&format!("Ubuntu Sans {weight} {px}px"))));
    lay.set_text(s);
    let (_ink, log) = lay.pixel_extents();
    cr.set_source_rgba(1.0, 1.0, 1.0, alpha);
    cr.move_to((PW - log.width()) as f64 / 2.0 - log.x() as f64, y);
    pangocairo::functions::show_layout(cr, &lay);
}

fn preview(lock: bool, pic: Rc<RefCell<Option<Pixbuf>>>) -> gtk::DrawingArea {
    let d = gtk::DrawingArea::new();
    d.set_size_request(PW, PH);
    d.connect_draw(move |_, cr| {
        let (pw, ph) = (PW as f64, PH as f64);
        rounded(cr, 0.5, 0.5, pw - 1.0, ph - 1.0, 10.0);
        let _ = cr.save();
        cr.clip();
        match pic.borrow().as_ref() {
            Some(pb) => cr.set_source_pixbuf(pb, 0.0, 0.0),
            None => cr.set_source_rgb(0.3, 0.3, 0.32),
        }
        let _ = cr.paint();
        if lock {
            // a tiny lock screen on top, so it is clear what this is
            text(cr, &strftime("%A %-d %B"), 8, 600, 14.0, 0.95);
            text(cr, &strftime("%-I:%M"), 30, 700, 22.0, 0.88);
            cr.arc(pw / 2.0, ph - 38.0, 9.0, 0.0, 2.0 * PI);
            cr.set_source_rgba(0.62, 0.64, 0.68, 0.95);
            let _ = cr.fill();
            rounded(cr, pw / 2.0 - 30.0, ph - 22.0, 60.0, 9.0, 4.5);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.3);
            let _ = cr.fill();
        } else {
            // a tiny top bar and dock
            cr.rectangle(0.0, 0.0, pw, 7.0);
            cr.set_source_rgba(0.1, 0.1, 0.12, 0.6);
            let _ = cr.fill();
            rounded(cr, pw / 2.0 - 55.0, ph - 16.0, 110.0, 12.0, 4.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.28);
            let _ = cr.fill();
        }
        let _ = cr.restore();
        rounded(cr, 0.5, 0.5, pw - 1.0, ph - 1.0, 10.0);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.18);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        glib::Propagation::Proceed
    });
    d
}

/// A picture made in the loading thread, as plain bytes (a Pixbuf stays in its thread).
struct Pic {
    bytes: glib::Bytes,
    alpha: bool,
    w: i32,
    h: i32,
    stride: i32,
}

impl Pic {
    fn from(pb: &Pixbuf) -> Pic {
        Pic { bytes: pb.read_pixel_bytes(), alpha: pb.has_alpha(), w: pb.width(), h: pb.height(), stride: pb.rowstride() }
    }
    fn pixbuf(&self) -> Pixbuf {
        Pixbuf::from_bytes(&self.bytes, gtk::gdk_pixbuf::Colorspace::Rgb, self.alpha, 8, self.w, self.h, self.stride)
    }
}

enum Msg {
    Preview(bool, Option<Pic>),
    Thumb(String, Pic),
}

/// The Wallpaper page of Settings.
pub struct Page {
    win: gtk::Window,
    widget: gtk::Box,
    desk: (gtk::DrawingArea, Rc<RefCell<Option<Pixbuf>>>),
    lock: (gtk::DrawingArea, Rc<RefCell<Option<Pixbuf>>>),
    msg: gtk::Label,
    flow: gtk::FlowBox,
    target: RefCell<&'static str>,
    sender: RefCell<Option<glib::Sender<Msg>>>,
    me: RefCell<std::rc::Weak<Page>>,
    _alive: Cell<()>,
}

impl Page {
    pub fn new(win: gtk::Window) -> Rc<dyn crate::Page> {
        ui::add_css(CSS);
        let mk = |lock| {
            let pic = Rc::new(RefCell::new(None));
            (preview(lock, pic.clone()), pic)
        };
        let page = Rc::new(Page {
            win,
            widget: gtk::Box::new(gtk::Orientation::Vertical, 14),
            desk: mk(false),
            lock: mk(true),
            msg: gtk::Label::new(None),
            flow: gtk::FlowBox::new(),
            target: RefCell::new("desktop"),
            sender: RefCell::default(),
            me: RefCell::default(),
            _alive: Cell::new(()),
        });
        *page.me.borrow_mut() = Rc::downgrade(&page);
        #[allow(deprecated)]
        let (tx, rx) = glib::MainContext::channel::<Msg>(glib::Priority::DEFAULT_IDLE);
        let weak = Rc::downgrade(&page);
        rx.attach(None, move |m| {
            let Some(me) = weak.upgrade() else { return glib::ControlFlow::Break };
            match m {
                Msg::Preview(lock, pb) => {
                    let (area, pic) = if lock { &me.lock } else { &me.desk };
                    *pic.borrow_mut() = pb.map(|p| p.pixbuf());
                    area.queue_draw();
                }
                Msg::Thumb(path, pb) => me.add_thumb(&path, pb.pixbuf()),
            }
            glib::ControlFlow::Continue
        });
        *page.sender.borrow_mut() = Some(tx);
        page.build();
        page
    }

    // ------------------------------------------------------------ layout
    fn build(self: &Rc<Self>) {
        let outer = &self.widget;
        outer.set_margin_top(18);
        outer.set_margin_bottom(14);
        outer.set_margin_start(22);
        outer.set_margin_end(22);
        outer.pack_start(&label("Wallpaper", "wp-page-title"), false, false, 0);

        let cards = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        cards.set_homogeneous(true);
        cards.pack_start(&self.card("Desktop", "Behind your windows and apps", false), true, true, 0);
        cards.pack_start(&self.card("Lock Screen", "When the screen is locked and at login", true), true, true, 0);
        outer.pack_start(&cards, false, false, 0);

        self.msg.set_xalign(0.0);
        self.msg.style_context().add_class("wp-msg");
        self.msg.set_line_wrap(true);
        self.msg.set_no_show_all(true);
        outer.pack_start(&self.msg, false, false, 0);

        outer.pack_start(&gtk::Separator::new(gtk::Orientation::Horizontal), false, false, 2);

        let head = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        head.pack_start(&label("Pictures", "wp-title"), false, false, 0);
        head.pack_end(&self.target_switch(), false, false, 0);
        let lab = gtk::Label::new(Some("Click a picture to use it for:"));
        lab.style_context().add_class("wp-sub");
        head.pack_end(&lab, false, false, 0);
        outer.pack_start(&head, false, false, 0);

        let flow = &self.flow;
        flow.set_selection_mode(gtk::SelectionMode::None);
        flow.set_homogeneous(true);
        flow.set_max_children_per_line(8);
        flow.set_row_spacing(6);
        flow.set_column_spacing(6);
        flow.set_valign(gtk::Align::Start);
        let sc = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        sc.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        sc.add(flow);
        outer.pack_start(&sc, true, true, 0);
        // pictures fill in from a thread, so the page shows at once
        let name = monitor_name();
        let tx = self.sender.borrow().clone().unwrap();
        std::thread::spawn(move || {
            load_previews(&tx, &name);
            load_gallery(&tx, &name);
        });
    }

    fn card(self: &Rc<Self>, title: &str, sub: &str, lock: bool) -> gtk::Box {
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let prev = if lock { &self.lock.0 } else { &self.desk.0 };
        prev.set_halign(gtk::Align::Center);
        bx.pack_start(prev, false, false, 0);
        let t = gtk::Label::new(Some(title));
        t.style_context().add_class("wp-title");
        t.set_margin_top(4);
        bx.pack_start(&t, false, false, 0);
        let s = gtk::Label::new(Some(sub));
        s.style_context().add_class("wp-sub");
        bx.pack_start(&s, false, false, 0);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.set_halign(gtk::Align::Center);
        row.set_margin_top(4);
        let b = gtk::Button::with_label("Choose Picture…");
        let me = Rc::downgrade(self);
        b.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.choose_file(lock);
            }
        });
        row.pack_start(&b, false, false, 0);
        let me = Rc::downgrade(self);
        let same = if lock {
            let b = gtk::Button::with_label("Same as Desktop");
            b.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.apply(&current_desktop(&monitor_name()), "lock");
                }
            });
            b
        } else {
            let b = gtk::Button::with_label("Same as Lock Screen");
            b.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.apply(&current_lock(), "desktop");
                }
            });
            b
        };
        row.pack_start(&same, false, false, 0);
        bx.pack_start(&row, false, false, 0);
        bx
    }

    fn target_switch(self: &Rc<Self>) -> gtk::Box {
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bx.style_context().add_class("linked");
        let mut first: Option<gtk::RadioButton> = None;
        for (text, key) in [("Desktop", "desktop"), ("Lock Screen", "lock"), ("Both", "both")] {
            let b = match &first {
                Some(f) => gtk::RadioButton::with_label_from_widget(f, text),
                None => gtk::RadioButton::with_label(text),
            };
            b.set_mode(false); // looks like a segmented control
            let me = Rc::downgrade(self);
            b.connect_toggled(move |b| {
                if let (Some(me), true) = (me.upgrade(), b.is_active()) {
                    *me.target.borrow_mut() = key;
                }
            });
            if first.is_none() {
                first = Some(b.clone());
            }
            bx.pack_start(&b, false, false, 0);
        }
        bx
    }

    fn add_thumb(&self, path: &str, pb: Pixbuf) {
        let b = gtk::Button::new();
        b.style_context().add_class("wp-thumb");
        b.set_tooltip_text(Some(py::basename(path)));
        b.set_relief(gtk::ReliefStyle::None);
        let img = gtk::DrawingArea::new();
        img.set_size_request(TW, TH);
        img.connect_draw(move |_, cr| {
            rounded(cr, 0.0, 0.0, TW as f64, TH as f64, 7.0);
            cr.clip();
            cr.set_source_pixbuf(&pb, 0.0, 0.0);
            let _ = cr.paint();
            glib::Propagation::Proceed
        });
        b.add(&img);
        let me = self.me.borrow().clone();
        let path = path.to_string();
        b.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                let t = *me.target.borrow();
                me.apply(&path, t);
            }
        });
        b.show_all();
        self.flow.add(&b);
    }

    // ------------------------------------------------------------ actions
    fn choose_file(&self, lock: bool) {
        let dlg = gtk::FileChooserNative::new(Some("Choose a Picture"), Some(&self.win), gtk::FileChooserAction::Open,
                                              Some("Choose"), Some("Cancel"));
        let f = gtk::FileFilter::new();
        f.set_name(Some("Pictures"));
        f.add_pixbuf_formats();
        dlg.add_filter(f);
        let pics = join(&home_env(), "Pictures");
        if py::isdir(&pics) {
            dlg.set_current_folder(&pics);
        }
        if dlg.run() == gtk::ResponseType::Accept {
            if let Some(p) = dlg.filename() {
                self.apply(&p.to_string_lossy(), if lock { "lock" } else { "desktop" });
            }
        }
        dlg.destroy();
    }

    fn apply(&self, path: &str, target: &str) {
        if path.is_empty() || !py::isfile(path) {
            return;
        }
        self.msg.hide();
        if target == "desktop" || target == "both" {
            for p in desktop_props() {
                let _ = Command::new("xfconf-query").args(["-c", "xfce4-desktop", "-p", &p, "-s", path]).status();
            }
        }
        if target == "lock" || target == "both" {
            self.set_lock(path);
        }
        let name = monitor_name();
        let tx = self.sender.borrow().clone().unwrap();
        std::thread::spawn(move || load_previews(&tx, &name));
    }

    fn set_lock(&self, path: &str) {
        let dir = std::ffi::CString::new(LOCK_DIR).unwrap();
        if unsafe { libc::access(dir.as_ptr(), libc::W_OK) } != 0 {
            self.show_msg("The lock screen picture needs a one-time setup. In a terminal run:\nsudo sh ~/best-of-both-worlds/greeter/setup.sh");
            return;
        }
        let r: Result<(), String> = (|| {
            let pb = Pixbuf::from_file(path).map_err(|e| py::gerror(&e))?;
            let d = gdk::Display::default().ok_or("no display")?;
            let m = d.primary_monitor().or_else(|| d.monitor(0)).ok_or("no monitor")?;
            let g = m.geometry();
            let sc = m.scale_factor();
            let pb = cover(&pb, g.width() * sc, g.height() * sc).ok_or("could not scale the picture")?;
            let tmp = format!("{LOCK_FILE}.new");
            pb.savev(&tmp, "jpeg", &[("quality", "92")]).map_err(|e| py::gerror(&e))?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).map_err(|e| oserror(&e, &tmp))?;
            std::fs::rename(&tmp, LOCK_FILE).map_err(|e| format!("{} -> '{LOCK_FILE}'", oserror(&e, &tmp)))?;
            Ok(())
        })();
        if let Err(e) = r {
            self.show_msg(&format!("Could not set the lock screen picture: {e}"));
        }
    }

    fn show_msg(&self, text: &str) {
        self.msg.set_text(text);
        self.msg.show();
    }
}

/// An OSError as Python prints it: "[Errno 13] Permission denied: 'path'"
fn oserror(e: &std::io::Error, path: &str) -> String {
    let t = e.to_string();
    let t = t.split(" (os error").next().unwrap_or(&t).to_string();
    match e.raw_os_error() {
        Some(n) => format!("[Errno {n}] {t}: '{path}'"),
        None => t,
    }
}

/// In a thread: the two big previews.
fn load_previews(tx: &glib::Sender<Msg>, name: &str) {
    for (lock, path) in [(false, current_desktop(name)), (true, current_lock())] {
        let pb = if path.is_empty() { None } else { load_cover(&path, PW, PH) };
        let _ = tx.send(Msg::Preview(lock, pb.as_ref().map(Pic::from)));
    }
}

/// In a thread: the pictures to choose from.
fn load_gallery(tx: &glib::Sender<Msg>, name: &str) {
    let mut paths = Vec::new();
    for p in [current_desktop(name), current_lock()] {
        if !p.is_empty() && py::isfile(&p) {
            paths.push(p);
        }
    }
    for d in folders() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        let mut names: Vec<String> = rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        for n in names {
            let low = n.to_lowercase();
            if EXTS.iter().any(|x| low.ends_with(x)) && !n.starts_with('.') {
                paths.push(join(&d, &n));
            }
        }
    }
    let skip = [py::realpath(LOCK_FILE), py::realpath(LOCK_FALLBACK)];
    let mut seen = std::collections::HashSet::new();
    for p in paths {
        let real = py::realpath(&p);
        if seen.contains(&real) || skip.contains(&real) {
            continue;
        }
        seen.insert(real);
        if let Some(pb) = load_cover(&p, TW, TH) {
            let _ = tx.send(Msg::Thumb(p, Pic::from(&pb)));
        }
    }
}

impl crate::Page for Page {
    fn widget(&self) -> gtk::Widget {
        self.widget.clone().upcast()
    }
}
