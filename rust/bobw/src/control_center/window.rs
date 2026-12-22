//! The Control Center window: the grid of controls (with "Edit Controls"), and the Wi-Fi and
//! Bluetooth lists.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gdk::gdk_pixbuf::Pixbuf;
use gdk::prelude::*;
use glib::{ControlFlow, Propagation, SourceId, ToVariant};
use gtk::cairo;
use gtk::prelude::*;

use super::layout::{self, arrange, pack, px, rows_of, Item, Size, COLS, GAP, GRID_W, PITCH, WIDTH};
use super::marquee::Marquee;
use super::media::{load_art, Media};
use super::system::{self, bg, bt_icon, run, spawn, wifi_icon_name, Device, Network};
use crate::paths;

const CSS: &str = r#"
window.cc { background: transparent; }
.cc-root { padding: 10px; }
.panel { border-radius: 26px; padding: 12px; }
.tile { border-radius: 22px; padding: 8px; }
.tile.slider-tile { padding: 8px 12px; }
.tile.small { padding: 5px 2px; }
.tile.small .icon-circle { min-width: 38px; min-height: 38px; }
.tile-caption { font-size: 8pt; font-weight: 700; }
button.pill { border-radius: 999px; border: none; box-shadow: none; text-shadow: none; padding: 4px 14px; min-height: 22px; font-size: 9.5pt; font-weight: 700; }
button.pill.primary, button.pill.chosen { background-image: none; background-color: #0a84ff; color: #ffffff; }
button.pill.chip { border-radius: 12px; padding: 6px 10px; }
.edit-title { font-weight: 700; font-size: 11pt; }
.icon-circle { border-radius: 999px; min-width: 40px; min-height: 40px; padding: 0; border: none; box-shadow: none; }
.icon-circle image { -gtk-icon-transform: scale(1); }
.icon-circle.on { background: #ffffff; }
.icon-circle.on image { color: #0a84ff; }
.tile-title { font-weight: 700; font-size: 11pt; }
.tile-sub { font-size: 9.5pt; opacity: 0.75; }
.slider-title { font-weight: 700; font-size: 11pt; margin-bottom: 4px; }
scale { padding: 6px 8px; }
scale trough { min-height: 6px; border-radius: 6px; }
scale highlight { border-radius: 6px; background: #ffffff; }
scale slider { min-width: 18px; min-height: 18px; border-radius: 999px; background: #ffffff; box-shadow: 0 1px 3px rgba(0,0,0,0.35); border: none; }
button.flat-tile { background: none; border: none; box-shadow: none; padding: 0; min-height: 0; min-width: 0; }
.list-section { font-weight: 700; font-size: 10pt; opacity: 0.6; margin: 8px 6px 4px 6px; }
.net-row { border-radius: 10px; padding: 6px 6px; }
.net-row:hover { background: alpha(currentColor, 0.08); }
.net-icon { border-radius: 999px; min-width: 32px; min-height: 32px; }
.net-icon.active { background: #0a84ff; color: #ffffff; }
.net-icon { background-color: alpha(currentColor, 0.10); }
.net-name { font-size: 10.5pt; }
.more-btn { background: none; border: none; box-shadow: none; border-radius: 999px; min-width: 28px; min-height: 28px; padding: 0; opacity: 0.7; }
.more-btn:hover { background: alpha(currentColor, 0.10); opacity: 1; }
.opt-box { margin: 0 6px 4px 50px; }
.opt-row { padding: 5px 8px; border-radius: 8px; }
.opt-row:hover { background: alpha(currentColor, 0.08); }
.opt-row.danger label { color: #ff453a; }
.sep { min-height: 1px; background: alpha(currentColor, 0.12); margin: 6px 4px; }
.header-title { font-weight: 700; font-size: 13pt; }
.footer-btn { padding: 8px 6px; border-radius: 10px; }
.footer-btn:hover { background: alpha(currentColor, 0.08); }
.media-title { font-weight: 700; font-size: 10.5pt; }
.panel .tile.has-art { background-color: transparent; color: #ffffff; }
.panel .tile.has-art label, .panel .tile.has-art .media-title { color: #ffffff; }
.panel .tile.has-art .media-btn image { color: #ffffff; }
.media-btn { background: none; border: none; box-shadow: none; min-width: 30px; min-height: 30px; padding: 0; }
.media-btn image { -gtk-icon-transform: scale(1.3); }
entry.pw { border-radius: 8px; min-height: 30px; }
"#;

const DARK: &str = r#"
.panel { background-color: rgba(38,38,44,0.985); border: 1px solid rgba(255,255,255,0.10); color: #f5f5f7; }
.tile { background-color: rgba(255,255,255,0.10); color: #f5f5f7; }
button.pill { background-image: none; background-color: rgba(255,255,255,0.14); color: #f5f5f7; }
.icon-circle { background-color: rgba(255,255,255,0.16); color: #f5f5f7; }
scale trough { background-color: rgba(255,255,255,0.18); }
"#;

const LIGHT: &str = r#"
.panel { background-color: rgba(246,246,248,0.985); border: 1px solid rgba(0,0,0,0.08); color: #1d1d1f; }
.tile { background-color: rgba(0,0,0,0.06); color: #1d1d1f; }
button.pill { background-image: none; background-color: rgba(0,0,0,0.08); color: #1d1d1f; }
.icon-circle { background-color: rgba(0,0,0,0.08); color: #1d1d1f; }
.icon-circle.on { background: #0a84ff; }
.icon-circle.on image { color: #ffffff; }
scale trough { background-color: rgba(0,0,0,0.12); }
scale highlight { background: #ffffff; }
"#;

/// The theme name GTK got from xsettings (live).
fn dark_mode() -> bool {
    gtk::Settings::default()
        .and_then(|s| s.gtk_theme_name())
        .is_some_and(|n| n.contains("Dark"))
}

fn icon(name: &str, size: i32) -> gtk::Image {
    let img = gtk::Image::from_icon_name(Some(name), gtk::IconSize::Menu);
    img.set_pixel_size(size);
    img
}

fn add_class(w: &impl IsA<gtk::Widget>, c: &str) {
    w.style_context().add_class(c);
}

fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -1.5708, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, 1.5708);
    cr.arc(x + r, y + h - r, r, 1.5708, 3.1416);
    cr.arc(x + r, y + r, r, 3.1416, 4.7124);
    cr.close_path();
}

fn clear(b: &gtk::Box) {
    for c in b.children() {
        b.remove(&c);
    }
}

fn section(b: &gtk::Box, text: &str) {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    add_class(&l, "list-section");
    b.add(&l);
}

struct Drag {
    id: &'static str,
    resize: bool,
    moved: bool,
    x: f64,
    y: f64,
    gx: i32,
    gy: i32,
    size: Size,
    start: Vec<Item>,
    rows: i32,
}

/// The parts of the Now Playing control (rebuilt when it is resized).
struct MediaParts {
    mp: gtk::Box,
    title: Rc<Marquee>,
    artist: gtk::Label,
    art: gtk::DrawingArea,
    play: gtk::Image,
    full: bool,
    tiny: bool,
}

#[derive(Default)]
struct Last {
    wifi: Option<(bool, String)>,
    bt: Option<(bool, Vec<Device>)>,
    dnd: Option<bool>,
    dark: Option<bool>,
}

type ArtFiles = (Option<PathBuf>, Option<PathBuf>);

pub struct ControlCenter {
    pub win: gtk::Window,
    pub anchor: Option<i32>,
    me: Weak<ControlCenter>,
    media: Media,
    dark: bool,
    layout: RefCell<Vec<Item>>,
    editing: Cell<bool>,
    closed: Cell<bool>,
    drag: RefCell<Option<Drag>>,
    selected: Cell<Option<&'static str>>,
    pub stack: gtk::Stack,
    // main view
    edit_header: gtk::Box,
    canvas: gtk::DrawingArea,
    edit_tools: gtk::Box,
    edit_button: gtk::Button,
    fixed: gtk::Fixed,
    widgets: RefCell<HashMap<&'static str, gtk::Widget>>,
    built: RefCell<HashMap<&'static str, Size>>,
    at: RefCell<HashMap<&'static str, (f64, f64)>>,
    goal: RefCell<HashMap<&'static str, (i32, i32)>>,
    anim: RefCell<Option<SourceId>>,
    bl_dev: RefCell<Option<String>>,
    last: RefCell<Last>,
    muted: Cell<bool>,
    toggles: RefCell<HashMap<&'static str, (gtk::Button, gtk::Label)>>,
    media_parts: RefCell<Option<MediaParts>>,
    art_url: RefCell<String>,
    art_have: RefCell<Option<(String, ArtFiles)>>,
    art_wanted: RefCell<Option<String>>,
    backdrop: RefCell<Option<((PathBuf, i32), Pixbuf)>>,
    cover: RefCell<Option<((PathBuf, i32, i32), Pixbuf)>>,
    bright_pending: RefCell<Option<SourceId>>,
    vol_scale: RefCell<Option<gtk::Scale>>,
    vol_sync: Cell<bool>, // setting the slider from the system: not a change to apply
    sound_watch: RefCell<Option<std::process::Child>>,
    // Wi-Fi list
    wifi_sw: gtk::Switch,
    wifi_body: gtk::Box,
    wifi_sync: Cell<bool>,
    scanned: Cell<bool>,
    // Bluetooth list
    bt_sw: gtk::Switch,
    bt_body: gtk::Box,
    bt_sync: Cell<bool>,
    bt_other_box: RefCell<Option<gtk::Box>>,
    bt_other_key: RefCell<Option<Vec<(String, String)>>>,
    bt_adapter: RefCell<Option<String>>,
    bt_poll: RefCell<Option<SourceId>>,
    busy_dialog: Cell<bool>,
}

macro_rules! weak {
    ($s:expr, |$me:ident| $body:expr) => {{
        let w = $s.me.clone();
        move || {
            if let Some($me) = w.upgrade() {
                $body;
            }
        }
    }};
}

impl ControlCenter {
    pub fn new(app: &gtk::Application, start: &str, anchor: Option<i32>) -> Rc<ControlCenter> {
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_application(Some(app));
        // same name/class as when it ran as its own program (cc-tray now hosts it)
        unsafe {
            use glib::translate::ToGlibPtr;
            gtk::ffi::gtk_window_set_wmclass(win.to_glib_none().0, c"control-center".as_ptr(), c"Control-center".as_ptr());
        }
        win.set_title("control-center");
        add_class(&win, "cc");
        win.set_decorated(false);
        win.set_resizable(false);
        win.set_skip_taskbar_hint(true);
        win.set_skip_pager_hint(true);
        win.set_keep_above(true);
        win.set_type_hint(gdk::WindowTypeHint::Dialog);
        let screen = WidgetExt::screen(&win).expect("screen");
        if let Some(vis) = screen.rgba_visual() {
            win.set_visual(Some(&vis));
        }
        win.set_app_paintable(true);

        let prov = gtk::CssProvider::new();
        let dark = dark_mode();
        let _ = prov.load_from_data(format!("{CSS}{}", if dark { DARK } else { LIGHT }).as_bytes());
        gtk::StyleContext::add_provider_for_screen(&screen, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 10);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
        stack.set_transition_duration(180);
        stack.set_hhomogeneous(false);
        stack.set_vhomogeneous(false);
        stack.set_interpolate_size(true);
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        add_class(&root, "cc-root");
        root.add(&stack);
        win.add(&root);

        let cc = Rc::new_cyclic(|me| ControlCenter {
            win: win.clone(),
            anchor,
            me: me.clone(),
            media: Media::new(),
            dark,
            layout: RefCell::new(layout::load()),
            editing: Cell::new(false),
            closed: Cell::new(false),
            drag: RefCell::new(None),
            selected: Cell::new(None),
            stack: stack.clone(),
            edit_header: gtk::Box::new(gtk::Orientation::Horizontal, 6),
            canvas: gtk::DrawingArea::new(),
            edit_tools: gtk::Box::new(gtk::Orientation::Vertical, 8),
            edit_button: gtk::Button::with_label("Edit Controls"),
            fixed: gtk::Fixed::new(),
            widgets: RefCell::default(),
            built: RefCell::default(),
            at: RefCell::default(),
            goal: RefCell::default(),
            anim: RefCell::new(None),
            bl_dev: RefCell::new(None),
            last: RefCell::default(),
            muted: Cell::new(false),
            toggles: RefCell::default(),
            media_parts: RefCell::new(None),
            art_url: RefCell::default(),
            art_have: RefCell::new(None),
            art_wanted: RefCell::new(None),
            backdrop: RefCell::new(None),
            cover: RefCell::new(None),
            bright_pending: RefCell::new(None),
            vol_scale: RefCell::new(None),
            vol_sync: Cell::new(false),
            sound_watch: RefCell::new(None),
            wifi_sw: gtk::Switch::new(),
            wifi_body: gtk::Box::new(gtk::Orientation::Vertical, 2),
            wifi_sync: Cell::new(false),
            scanned: Cell::new(false),
            bt_sw: gtk::Switch::new(),
            bt_body: gtk::Box::new(gtk::Orientation::Vertical, 2),
            bt_sync: Cell::new(false),
            bt_other_box: RefCell::new(None),
            bt_other_key: RefCell::new(None),
            bt_adapter: RefCell::new(None),
            bt_poll: RefCell::new(None),
            busy_dialog: Cell::new(false),
        });

        stack.add_named(&cc.build_main(), "main");
        stack.add_named(&cc.build_wifi(), "wifi");
        stack.add_named(&cc.build_bt(), "bt");

        let w = cc.me.clone();
        win.connect_key_press_event(move |_, ev| {
            if let Some(cc) = w.upgrade() {
                cc.on_key(ev);
            }
            Propagation::Proceed
        });
        let w = cc.me.clone();
        win.connect_focus_out_event(move |_, _| {
            let w = w.clone();
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                if let Some(cc) = w.upgrade() {
                    cc.maybe_close();
                }
            });
            Propagation::Proceed
        });
        let w = cc.me.clone();
        win.connect_size_allocate(move |_, _| {
            if let Some(cc) = w.upgrade() {
                cc.place();
            }
        });
        let w = cc.me.clone();
        win.connect_destroy(move |_| {
            if let Some(cc) = w.upgrade() {
                cc.closed.set(true);
                cc.bt_stop_discovery();
                if let Some(mut c) = cc.sound_watch.borrow_mut().take() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
            }
            gtk::StyleContext::remove_provider_for_screen(&screen, &prov);
        });
        // open straight on the requested view: no slide from the main panel
        stack.set_transition_type(gtk::StackTransitionType::None);
        stack.set_interpolate_size(false);
        stack.show_all();
        cc.show_view(start);
        win.show_all();
        cc.place();
        win.present();
        let s = stack.clone();
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            s.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
            s.set_interpolate_size(true);
        });
        cc.refresh_main(false);
        // sound changes (keys, other apps) arrive as events instead of being polled
        let w = cc.me.clone();
        *cc.sound_watch.borrow_mut() = system::watch_sound(move || {
            if let Some(cc) = w.upgrade() {
                cc.refresh_sound();
            }
        });
        let w = cc.me.clone();
        glib::timeout_add_seconds_local(2, move || match w.upgrade() {
            Some(cc) => cc.tick(),
            None => ControlFlow::Break,
        });
        cc
    }

    fn rc(&self) -> Rc<ControlCenter> {
        self.me.upgrade().expect("control center alive")
    }

    pub fn close(&self) {
        self.win.close();
    }

    pub fn view(&self) -> String {
        self.stack.visible_child_name().map(|s| s.to_string()).unwrap_or_default()
    }

    // --- window behaviour ---
    /// Open on the screen that was clicked: the one under the icon's x position, or else the
    /// one the mouse pointer is on.
    fn place(&self) {
        let disp = self.win.display();
        let (px_, py) = disp
            .default_seat()
            .and_then(|s| s.pointer())
            .map(|p| {
                let (_, x, y) = p.position();
                (x, y)
            })
            .unwrap_or((0, 0));
        let mon = disp
            .monitor_at_point(self.anchor.unwrap_or(px_), py)
            .or_else(|| disp.primary_monitor())
            .or_else(|| disp.monitor(0));
        let Some(mon) = mon else { return };
        let g = mon.geometry();
        let (w, _) = self.win.size();
        let x = match self.anchor {
            Some(a) => (g.x() + 6).max((g.x() + g.width() - w - 6).min(a - w.div_euclid(2))),
            None => g.x() + g.width() - w - 6,
        };
        self.win.move_(x, g.y() + 26);
    }

    fn on_key(&self, ev: &gdk::EventKey) {
        if ev.keyval() == gdk::keys::constants::Escape {
            if self.editing.get() {
                self.rc().set_editing(false);
            } else if self.view() != "main" {
                self.rc().show_view("main");
            } else {
                self.close();
            }
        }
    }

    fn maybe_close(&self) {
        if self.editing.get() || self.drag.borrow().is_some() {
            return; // stay open while the layout is being edited
        }
        if !self.win.is_active() && !self.busy_dialog.get() {
            self.close();
        }
    }

    pub fn show_view(self: &Rc<Self>, name: &str) {
        self.stack.set_visible_child_name(name);
        if name != "bt" {
            self.bt_stop_discovery();
        }
        if name == "wifi" {
            self.refresh_wifi(false);
        } else if name == "bt" {
            self.refresh_bt();
        }
    }

    fn tick(self: &Rc<Self>) -> ControlFlow {
        if !self.win.is_visible() {
            return ControlFlow::Break;
        }
        if self.view() == "main" {
            self.refresh_main(true);
        }
        ControlFlow::Continue
    }

    // --- main view ---
    /// A toggle control drawn for a w x h cell size. Returns (widget, round button, subtitle).
    fn tile(&self, w: i32, h: i32, icon_name: &str, title: &str, on_icon: impl Fn() + 'static,
            on_open: impl Fn() + 'static) -> (gtk::Box, gtk::Button, gtk::Label) {
        let (small, tall) = (w == 1, h > 1);
        let t = gtk::Box::new(
            if small || tall { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal }, 8);
        add_class(&t, "tile");
        let b = gtk::Button::new();
        add_class(&b, "icon-circle");
        b.set_valign(gtk::Align::Center);
        b.set_halign(if small { gtk::Align::Center } else { gtk::Align::Start });
        b.add(&icon(icon_name, 18));
        b.connect_clicked(move |_| on_icon());
        let tb = gtk::Button::new();
        add_class(&tb, "flat-tile");
        let v = gtk::Box::new(gtk::Orientation::Vertical, 0);
        v.set_valign(if tall { gtk::Align::End } else { gtk::Align::Center });
        let l1 = gtk::Label::new(Some(title));
        l1.set_xalign(if small { 0.5 } else { 0.0 });
        add_class(&l1, if small { "tile-caption" } else { "tile-title" });
        l1.set_ellipsize(pango::EllipsizeMode::End);
        let l2 = gtk::Label::new(Some(""));
        l2.set_xalign(0.0);
        add_class(&l2, "tile-sub");
        l2.set_ellipsize(pango::EllipsizeMode::End);
        l2.set_max_width_chars(14);
        v.add(&l1);
        if !small {
            v.add(&l2);
        }
        tb.add(&v);
        tb.connect_clicked(move |_| on_open());
        if small {
            add_class(&t, "small");
            t.set_spacing(2);
            t.set_tooltip_text(Some(title));
            t.pack_start(&b, true, false, 0);
            t.pack_start(&tb, false, false, 0);
        } else {
            t.pack_start(&b, false, false, 0);
            t.pack_start(&tb, true, true, 0);
        }
        (t, b, l2)
    }

    fn build_control(self: &Rc<Self>, cid: &'static str, w: i32, h: i32) -> gtk::Widget {
        let toggle = |t: (gtk::Box, gtk::Button, gtk::Label)| {
            self.toggles.borrow_mut().insert(cid, (t.1.clone(), t.2.clone()));
            t.0
        };
        let t: gtk::Widget = match cid {
            "wifi" => toggle(self.tile(w, h, "network-wireless-signal-excellent-symbolic", "Wi-Fi",
                weak!(self, |s| s.toggle_wifi()), weak!(self, |s| s.show_view("wifi")))).upcast(),
            "bt" => toggle(self.tile(w, h, "bluetooth-active-symbolic", "Bluetooth",
                weak!(self, |s| s.toggle_bt()), weak!(self, |s| s.show_view("bt")))).upcast(),
            "dark" => toggle(self.tile(w, h, "weather-clear-night-symbolic", if w == 1 { "Dark" } else { "Dark Mode" },
                weak!(self, |s| s.toggle_dark()), weak!(self, |s| s.toggle_dark()))).upcast(),
            "sound" => toggle(self.tile(w, h, "audio-volume-high-symbolic", "Sound",
                weak!(self, |s| s.toggle_mute()), weak!(self, |s| s.toggle_mute()))).upcast(),
            "focus" => {
                let t = toggle(self.tile(w, h, "notifications-disabled-symbolic", "Focus",
                    weak!(self, |s| s.toggle_dnd()), weak!(self, |s| s.toggle_dnd())));
                t.set_tooltip_text(Some("Do Not Disturb: hides notifications, including Teams calls"));
                t.upcast()
            }
            "shot" => {
                let (t, _b, sub) = self.tile(w, h, "camera-photo-symbolic", if w == 1 { "Capture" } else { "Screenshot" },
                    weak!(self, |s| s.screenshot()), weak!(self, |s| s.screenshot()));
                sub.set_text("Take a picture");
                t.upcast()
            }
            "rotate" => {
                let t = toggle(self.tile(w, h, "rotation-locked-symbolic", "Rotation",
                    weak!(self, |s| s.toggle_rotation()), weak!(self, |s| s.toggle_rotation())));
                t.set_tooltip_text(Some("Keep the screen the way it is now, however the laptop is held"));
                t.upcast()
            }
            "keyboard" => {
                let (t, _b, sub) = self.tile(w, h, "input-keyboard-symbolic", "Keyboard",
                    weak!(self, |s| s.touch_keyboard()), weak!(self, |s| s.touch_keyboard()));
                sub.set_text("On-screen");
                t.upcast()
            }
            "media" => self.build_media(w, h),
            _ => self.build_slider(cid, w),
        };
        t.set_size_request(px(w), px(h));
        t
    }

    fn build_media(self: &Rc<Self>, w: i32, h: i32) -> gtk::Widget {
        let row = h == 1 && w == 4; // text beside the buttons
        let mp = gtk::Box::new(if row { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical }, 2);
        add_class(&mp, "tile");
        let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
        text.set_valign(gtk::Align::Center);
        let center = w == 4 && h >= 2;
        let full = h == 4; // the whole album picture fills the box
        let w_ = self.me.clone();
        mp.connect_draw(move |b, cr| {
            if let Some(cc) = w_.upgrade() {
                cc.draw_backdrop(b, cr);
            }
            Propagation::Proceed // then the text and buttons draw on top
        });
        let title = Marquee::new("Not Playing", center);
        add_class(&title.area, "media-title");
        let artist = gtk::Label::new(Some(""));
        artist.set_xalign(if center { 0.5 } else { 0.0 });
        add_class(&artist, "tile-sub");
        artist.set_ellipsize(pango::EllipsizeMode::End);
        artist.set_max_width_chars(12);
        text.add(&title.area);
        if !(w == 2 && h == 1) {
            text.add(&artist);
        }
        // album / song cover, shown only when the player provides one
        let size = if center { 64 } else { 54 };
        let tiny = (w, h) == (2, 1) || full; // no separate little cover
        let art = gtk::DrawingArea::new();
        art.set_size_request(size, size);
        art.set_no_show_all(true);
        art.set_halign(if center { gtk::Align::Center } else { gtk::Align::Start });
        art.set_valign(gtk::Align::Center);
        let w_ = self.me.clone();
        art.connect_draw(move |a, cr| {
            if let Some(cc) = w_.upgrade() {
                cc.draw_art(a, cr);
            }
            Propagation::Proceed
        });
        let ctr = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        ctr.set_homogeneous(true);
        ctr.set_valign(gtk::Align::Center);
        if center {
            ctr.set_halign(gtk::Align::Center);
            ctr.set_spacing(24);
        }
        let mut play = None;
        for (nm, m) in [("media-skip-backward-symbolic", "Previous"), ("media-playback-start-symbolic", "PlayPause"),
                        ("media-skip-forward-symbolic", "Next")] {
            let b = gtk::Button::new();
            add_class(&b, "media-btn");
            let img = icon(nm, 16);
            b.add(&img);
            let w_ = self.me.clone();
            b.connect_clicked(move |_| {
                if let Some(cc) = w_.upgrade() {
                    cc.media.cmd(m);
                    let w2 = cc.me.clone();
                    glib::timeout_add_local_once(Duration::from_millis(300), move || {
                        if let Some(cc) = w2.upgrade() {
                            cc.refresh_media();
                        }
                    });
                }
            });
            ctr.add(&b);
            if m == "PlayPause" {
                play = Some(img);
            }
        }
        if full {
            // title and buttons along the bottom of the picture
            text.set_margin_start(8);
            text.set_margin_end(8);
            ctr.set_margin_bottom(4);
            mp.pack_end(&ctr, false, false, 0);
            mp.pack_end(&text, false, false, 0);
        } else if row {
            text.set_margin_start(6);
            mp.pack_start(&art, false, false, 0);
            mp.pack_start(&text, true, true, 0);
            mp.pack_end(&ctr, false, false, 0);
        } else if (w, h) == (2, 1) {
            // too small for a cover: the blurred one is enough
            text.set_margin_start(4);
            text.set_margin_end(4);
            mp.pack_start(&text, true, true, 0);
            mp.pack_end(&ctr, false, false, 0);
        } else {
            mp.pack_start(&art, false, false, 0);
            mp.pack_start(&text, true, true, 0);
            mp.pack_end(&ctr, false, false, 0);
        }
        // a click anywhere but the buttons opens the app that is playing
        let click = gtk::EventBox::new();
        click.set_visible_window(false);
        click.add(&mp);
        click.add_events(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK);
        let w_ = self.me.clone();
        click.connect_button_release_event(move |_, ev| match w_.upgrade() {
            Some(cc) => cc.open_media(ev),
            None => Propagation::Proceed,
        });
        // drawing areas swallow clicks unless asked not to
        title.area.add_events(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK);
        art.add_events(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK);
        *self.media_parts.borrow_mut() = Some(MediaParts {
            mp, title, artist, art, play: play.unwrap(), full, tiny,
        });
        click.upcast()
    }

    fn open_media(&self, ev: &gdk::EventButton) -> Propagation {
        let mut e: gdk::Event = (**ev).clone();
        if ev.button() != 1 || self.editing.get() || gtk::event_widget(&mut e).is_some_and(|w| w.is::<gtk::Button>()) {
            return Propagation::Proceed;
        }
        if self.media.open_source() {
            self.close();
        }
        Propagation::Stop
    }

    fn set_art(self: &Rc<Self>, url: &str) {
        *self.art_url.borrow_mut() = url.to_string();
        let have = self.art_have.borrow().clone();
        let wanted = self.art_wanted.borrow().clone();
        if !url.is_empty() && have.as_ref().map(|h| h.0.as_str()) != Some(url) && wanted.as_deref() != Some(url) {
            *self.art_wanted.borrow_mut() = Some(url.to_string());
            let (u, w) = (url.to_string(), self.me.clone());
            let u2 = u.clone();
            bg(move || load_art(&u2), move |files| {
                if let Some(cc) = w.upgrade() {
                    if cc.closed.get() {
                        return;
                    }
                    *cc.art_have.borrow_mut() = Some((u, files)); // (cover file, blurred file)
                    let cur = cc.art_url.borrow().clone();
                    cc.set_art(&cur);
                }
            });
        }
        let ready_have = have.as_ref().filter(|h| !url.is_empty() && h.0 == url && h.1 .0.is_some());
        let parts = self.media_parts.borrow();
        let Some(p) = parts.as_ref() else { return };
        p.art.set_visible(ready_have.is_some() && !p.tiny);
        if ready_have.is_some_and(|h| h.1 .1.is_some()) {
            add_class(&p.mp, "has-art");
        } else {
            p.mp.style_context().remove_class("has-art");
        }
        p.art.queue_draw();
        p.mp.queue_draw();
    }

    /// Paint the blurred cover under the Now Playing box's contents.
    fn draw_backdrop(&self, b: &gtk::Box, cr: &cairo::Context) {
        let have = self.art_have.borrow();
        let Some(blur) = have.as_ref().and_then(|h| h.1 .1.clone()) else { return };
        if !b.style_context().has_class("has-art") {
            return;
        }
        let (w, h) = (b.allocated_width(), b.allocated_height());
        let key = (blur, w.max(h));
        let mut cache = self.backdrop.borrow_mut();
        if cache.as_ref().map(|c| &c.0) != Some(&key) {
            // scale once; the sliding title redraws often
            match Pixbuf::from_file_at_scale(&key.0, key.1, key.1, false) {
                Ok(pb) => *cache = Some((key.clone(), pb)),
                Err(_) => return,
            }
        }
        let pb = &cache.as_ref().unwrap().1;
        let _ = cr.save();
        rounded(cr, 0.0, 0.0, w as f64, h as f64, 22.0);
        cr.clip();
        cr.set_source_pixbuf(pb, (w - key.1) as f64 / 2.0, (h - key.1) as f64 / 2.0);
        let _ = cr.paint();
        let full = self.media_parts.borrow().as_ref().is_some_and(|p| p.full);
        if full {
            if let Some(path) = have.as_ref().and_then(|h| h.1 .0.clone()) {
                self.draw_full_cover(cr, path, w, h);
            }
        }
        let _ = cr.restore();
    }

    fn draw_full_cover(&self, cr: &cairo::Context, path: PathBuf, w: i32, h: i32) {
        let key = (path, w, h);
        let mut cache = self.cover.borrow_mut();
        if cache.as_ref().map(|c| &c.0) != Some(&key) {
            // whole picture, never cropped
            match Pixbuf::from_file_at_scale(&key.0, w, h, true) {
                Ok(pb) => *cache = Some((key.clone(), pb)),
                Err(_) => return,
            }
        }
        let pb = &cache.as_ref().unwrap().1;
        cr.set_source_pixbuf(pb, (w - pb.width()) as f64 / 2.0, (h - pb.height()) as f64 / 2.0);
        let _ = cr.paint();
        let (w, h) = (w as f64, h as f64);
        let shade = cairo::LinearGradient::new(0.0, h - 130.0, 0.0, h); // keeps the text readable
        shade.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, 0.0);
        shade.add_color_stop_rgba(0.5, 0.0, 0.0, 0.0, 0.6);
        shade.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.85);
        let _ = cr.set_source(&shade);
        cr.rectangle(0.0, h - 130.0, w, 130.0);
        let _ = cr.fill();
    }

    fn draw_art(&self, area: &gtk::DrawingArea, cr: &cairo::Context) {
        let Some(path) = self.art_have.borrow().as_ref().and_then(|h| h.1 .0.clone()) else { return };
        let n = area.allocated_width();
        let Ok(pb) = Pixbuf::from_file_at_scale(&path, n, n, true) else { return };
        let r = 5.max(n / 6) as f64;
        rounded(cr, 0.0, 0.0, n as f64, n as f64, r);
        cr.clip();
        cr.set_source_pixbuf(&pb, (n - pb.width()) as f64 / 2.0, (n - pb.height()) as f64 / 2.0);
        let _ = cr.paint();
    }

    fn build_slider(self: &Rc<Self>, cid: &str, w: i32) -> gtk::Widget {
        let (title, lo, hi) = if cid == "display" {
            ("Display", "display-brightness-low-symbolic", "display-brightness-high-symbolic")
        } else {
            ("Volume", "audio-volume-low-symbolic", "audio-volume-high-symbolic")
        };
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
        add_class(&bx, "tile");
        add_class(&bx, "slider-tile");
        let l = gtk::Label::new(Some(title));
        l.set_xalign(0.0);
        add_class(&l, "slider-title");
        l.set_valign(gtk::Align::End);
        bx.pack_start(&l, true, true, 0);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, if w == 2 { 2 } else { 6 });
        row.pack_start(&icon(lo, 14), false, false, 0);
        let sc = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        sc.set_draw_value(false);
        sc.set_hexpand(true);
        row.pack_start(&sc, true, true, 0);
        row.pack_start(&icon(hi, 16), false, false, 0);
        bx.pack_start(&row, false, false, 0);
        // set the value before connecting, so building a slider never changes anything
        let w_ = self.me.clone();
        if cid == "display" {
            let (_d, cur, mx) = system::backlight();
            sc.set_range(5.0, 100.0);
            let have = self.bl_dev.borrow().is_some();
            sc.set_value(if have { (cur as f64 * 100.0 / mx as f64).round_ties_even() } else { 100.0 });
            sc.connect_value_changed(move |sc| {
                if let Some(cc) = w_.upgrade() {
                    cc.on_bright(sc);
                }
            });
        } else {
            // the level arrives from refresh_main (asking pactl here would hold up opening)
            *self.vol_scale.borrow_mut() = Some(sc.clone());
            sc.connect_value_changed(move |sc| {
                if let Some(cc) = w_.upgrade() {
                    cc.on_vol(sc);
                }
            });
        }
        bx.upcast()
    }

    fn pill(self: &Rc<Self>, label: &str, cb: impl Fn() + 'static, classes: &[&str]) -> gtk::Button {
        let b = gtk::Button::with_label(label);
        b.set_can_focus(false);
        add_class(&b, "pill");
        for c in classes {
            add_class(&b, c);
        }
        b.connect_clicked(move |_| cb());
        b
    }

    fn build_main(self: &Rc<Self>) -> gtk::Box {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
        add_class(&panel, "panel");
        panel.set_size_request(WIDTH, -1);

        let hdr = &self.edit_header;
        hdr.set_margin_bottom(10);
        hdr.pack_start(&self.pill("Reset to default", weak!(self, |s| s.reset_layout()), &[]), false, false, 0);
        let t = gtk::Label::new(Some("Edit Controls"));
        add_class(&t, "edit-title");
        hdr.set_center_widget(Some(&t));
        hdr.pack_end(&self.pill("Done", weak!(self, |s| s.set_editing(false)), &["primary"]), false, false, 0);
        hdr.set_no_show_all(true);
        panel.add(hdr);

        *self.bl_dev.borrow_mut() = system::backlight().0;
        // mute state: filled in by refresh_main (asking pactl here would hold up opening)
        let canvas = &self.canvas;
        canvas.add_events(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK);
        let w = self.me.clone();
        canvas.connect_draw(move |_, cr| {
            if let Some(cc) = w.upgrade() {
                cc.draw_edit(cr);
            }
            Propagation::Proceed
        });
        let w = self.me.clone();
        canvas.connect_button_press_event(move |_, ev| {
            if let Some(cc) = w.upgrade() {
                cc.edit_press(ev);
            }
            Propagation::Stop
        });
        let w = self.me.clone();
        canvas.connect_motion_notify_event(move |_, ev| {
            if let Some(cc) = w.upgrade() {
                cc.edit_motion(ev.position());
            }
            Propagation::Stop
        });
        let w = self.me.clone();
        canvas.connect_button_release_event(move |_, ev| {
            if let Some(cc) = w.upgrade() {
                cc.edit_release(ev);
            }
            Propagation::Stop
        });
        let w = self.me.clone();
        canvas.connect_grab_broken_event(move |_, _| {
            if let Some(cc) = w.upgrade() {
                cc.end_drag();
            }
            Propagation::Proceed
        });
        // build hidden ones too, so state updates always work
        let items = self.layout.borrow().clone();
        for it in &items {
            let wdg = self.build_control(it.id, it.w, it.h);
            self.widgets.borrow_mut().insert(it.id, wdg);
            self.built.borrow_mut().insert(it.id, (it.w, it.h));
        }
        let overlay = gtk::Overlay::new();
        overlay.add(&self.fixed);
        canvas.set_no_show_all(true);
        overlay.add_overlay(canvas);
        panel.add(&overlay);

        self.edit_tools.set_margin_top(10);
        self.edit_tools.set_no_show_all(true);
        panel.add(&self.edit_tools);

        let foot = &self.edit_button;
        foot.set_can_focus(false);
        add_class(foot, "pill");
        let w = self.me.clone();
        foot.connect_clicked(move |_| {
            if let Some(cc) = w.upgrade() {
                cc.set_editing(true);
            }
        });
        foot.set_halign(gtk::Align::Center);
        foot.set_margin_top(10);
        panel.add(foot);
        self.apply_layout(false);
        self.show_sound(self.muted.get());
        panel
    }

    // --- placing the controls ---
    fn shown_of(&self, items: &[Item]) -> Vec<Item> {
        let bl = self.bl_dev.borrow().is_some();
        items.iter().filter(|i| !i.hidden && (i.id != "display" || bl)).cloned().collect()
    }

    fn shown(&self) -> Vec<Item> {
        self.shown_of(&self.layout.borrow())
    }

    /// Store a new order of the visible controls; hidden ones keep their slots.
    fn put_order(&self, order: Vec<Item>) {
        let vis: Vec<&str> = order.iter().map(|i| i.id).collect();
        let mut it = order.iter();
        let new: Vec<Item> = self
            .layout
            .borrow()
            .iter()
            .map(|i| if vis.contains(&i.id) { it.next().unwrap().clone() } else { i.clone() })
            .collect();
        *self.layout.borrow_mut() = new;
    }

    /// Make the screen match the layout.
    fn apply_layout(self: &Rc<Self>, animate: bool) {
        let items = self.shown();
        let pos = pack(&items);
        let mut rebuilt = false;
        let all = self.layout.borrow().clone();
        for it in &all {
            let size = (it.w, it.h);
            if self.built.borrow()[it.id] != size {
                let old = self.widgets.borrow()[it.id].clone();
                if old.parent().is_some() {
                    self.fixed.remove(&old);
                }
                unsafe { old.destroy() };
                let new = self.build_control(it.id, size.0, size.1);
                self.widgets.borrow_mut().insert(it.id, new);
                self.built.borrow_mut().insert(it.id, size);
                rebuilt = true;
            }
        }
        let visible: Vec<&str> = items.iter().map(|i| i.id).collect();
        let widgets: Vec<(&'static str, gtk::Widget)> =
            self.widgets.borrow().iter().map(|(k, v)| (*k, v.clone())).collect();
        for (cid, w) in widgets {
            if !visible.contains(&cid) {
                if w.parent().is_some() {
                    self.fixed.remove(&w);
                }
                self.at.borrow_mut().remove(cid);
                self.goal.borrow_mut().remove(cid);
                continue;
            }
            let (x, y) = (pos[cid].0 * PITCH, pos[cid].1 * PITCH);
            self.goal.borrow_mut().insert(cid, (x, y));
            if w.parent().is_none() {
                let start = if animate {
                    self.at.borrow().get(cid).copied().unwrap_or((x as f64, y as f64))
                } else {
                    (x as f64, y as f64)
                };
                self.at.borrow_mut().insert(cid, start);
                self.fixed.put(&w, start.0 as i32, start.1 as i32);
                w.show_all();
            }
            if !animate {
                self.at.borrow_mut().insert(cid, (x as f64, y as f64));
                self.fixed.move_(&w, x, y);
            }
        }
        let mut rows = rows_of(&items);
        if let Some(d) = self.drag.borrow_mut().as_mut() {
            // room to drop something below the last row
            rows = (rows + 1).max(d.rows);
            d.rows = rows;
        }
        self.fixed.set_size_request(GRID_W, px(rows).max(0));
        if animate && self.anim.borrow().is_none() {
            let w = self.me.clone();
            *self.anim.borrow_mut() = Some(glib::timeout_add_local(Duration::from_millis(16), move || {
                match w.upgrade() {
                    Some(cc) => cc.animate(),
                    None => ControlFlow::Break,
                }
            }));
        }
        if rebuilt && self.built.borrow().len() == layout::CONTROLS.len() {
            self.apply_state();
        }
        if self.editing.get() {
            let w = self.me.clone();
            glib::idle_add_local_once(move || {
                if let Some(cc) = w.upgrade() {
                    // rebuilt controls must stay under the edit layer
                    if let (true, Some(win)) = (cc.editing.get(), cc.canvas.window()) {
                        win.raise();
                    }
                }
            });
            self.canvas.queue_draw();
        }
        self.win.resize(1, 1);
    }

    fn animate(&self) -> ControlFlow {
        let mut moving = false;
        let dragged = self.drag.borrow().as_ref().filter(|d| !d.resize).map(|d| d.id);
        let goals: Vec<(&'static str, (i32, i32))> = self.goal.borrow().iter().map(|(k, v)| (*k, *v)).collect();
        for (cid, (gx, gy)) in goals {
            if dragged == Some(cid) {
                continue; // follows the pointer instead
            }
            let (mut x, mut y) = self.at.borrow()[cid];
            let (gxf, gyf) = (gx as f64, gy as f64);
            if (x, y) == (gxf, gyf) {
                continue;
            }
            x += (gxf - x) * 0.4;
            y += (gyf - y) * 0.4;
            if (gxf - x).abs() < 1.5 && (gyf - y).abs() < 1.5 {
                x = gxf;
                y = gyf;
            } else {
                moving = true;
            }
            self.at.borrow_mut().insert(cid, (x, y));
            if let Some(w) = self.widgets.borrow().get(cid) {
                self.fixed.move_(w, x.round_ties_even() as i32, y.round_ties_even() as i32);
            }
        }
        self.canvas.queue_draw();
        if !moving {
            *self.anim.borrow_mut() = None;
            return ControlFlow::Break;
        }
        ControlFlow::Continue
    }

    // --- edit mode ---
    fn set_editing(self: &Rc<Self>, on: bool) {
        self.end_drag();
        self.editing.set(on);
        self.selected.set(None);
        let parts: [(&gtk::Widget, bool); 4] = [
            (self.edit_header.upcast_ref(), on),
            (self.canvas.upcast_ref(), on),
            (self.edit_tools.upcast_ref(), on),
            (self.edit_button.upcast_ref(), !on),
        ];
        for (w, show) in parts {
            if show {
                w.set_no_show_all(false);
                w.show_all();
            } else {
                w.hide();
                w.set_no_show_all(true);
            }
        }
        if on {
            self.fill_edit_tools();
        } else {
            layout::save(&self.layout.borrow());
            self.refresh_main(false);
        }
        self.apply_layout(true);
    }

    fn fill_edit_tools(self: &Rc<Self>) {
        let bx = &self.edit_tools;
        clear(bx);
        let note = |text: &str| {
            let l = gtk::Label::new(Some(text));
            l.set_xalign(0.5);
            l.set_line_wrap(true);
            l.set_max_width_chars(36);
            l.set_justify(gtk::Justification::Center);
            add_class(&l, "tile-sub");
            bx.add(&l);
        };
        let sel = self.selected.get().and_then(|s| self.shown().into_iter().find(|i| i.id == s));
        if let Some(sel) = sel {
            note(&format!("Size of {}", layout::name(sel.id)));
            let new_row = || {
                let r = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                r.set_halign(gtk::Align::Center);
                r
            };
            let mut row = new_row();
            let slider = sel.id == "display" || sel.id == "volume";
            let name = |s: Size| match s {
                (1, 1) => "Small",
                (2, 1) => if slider { "Half" } else { "Medium" },
                (2, 2) => "Large",
                (4, 1) => if slider { "Full" } else { "Wide" },
                (4, 2) => "Extra large",
                _ => "Album cover",
            };
            let sizes = layout::sizes(sel.id);
            for (n, &size) in sizes.iter().enumerate() {
                if sizes.len() > 4 && n == 3 {
                    // too many for one line
                    bx.add(&row);
                    row = new_row();
                }
                let chosen: &[&str] = if size == (sel.w, sel.h) { &["chosen"] } else { &[] };
                let (w, c) = (self.me.clone(), sel.id);
                row.add(&self.pill(name(size), move || {
                    if let Some(cc) = w.upgrade() {
                        cc.resize_control(c, size);
                    }
                }, chosen));
            }
            bx.add(&row);
        } else {
            note("Drag a control to move it. Drag its corner to resize. Press − to remove it.");
        }
        let bl = self.bl_dev.borrow().is_some();
        let hidden: Vec<Item> = self.layout.borrow().iter().filter(|i| i.hidden && (i.id != "display" || bl)).cloned().collect();
        if !hidden.is_empty() {
            note("Removed controls (press to add back)");
            let g = gtk::Grid::new();
            g.set_column_spacing(6);
            g.set_row_spacing(6);
            g.set_column_homogeneous(true);
            for (n, it) in hidden.iter().enumerate() {
                let (w, c) = (self.me.clone(), it.id);
                let chip = self.pill(&format!("+  {}", layout::name(it.id)), move || {
                    if let Some(cc) = w.upgrade() {
                        cc.add_control(c);
                    }
                }, &["chip"]);
                chip.set_hexpand(true);
                g.attach(&chip, (n % 2) as i32, (n / 2) as i32, 1, 1);
            }
            bx.add(&g);
        }
        bx.show_all();
    }

    fn changed(self: &Rc<Self>) {
        layout::save(&self.layout.borrow());
        self.fill_edit_tools();
        self.apply_layout(true);
    }

    fn hide_control(self: &Rc<Self>, cid: &str) {
        if let Some(i) = self.layout.borrow_mut().iter_mut().find(|i| i.id == cid) {
            i.hidden = true;
        }
        if self.selected.get() == Some(cid) {
            self.selected.set(None);
        }
        self.changed();
    }

    fn add_control(self: &Rc<Self>, cid: &'static str) {
        {
            let mut l = self.layout.borrow_mut();
            let n = l.iter().position(|i| i.id == cid).unwrap();
            let mut it = l.remove(n);
            it.hidden = false;
            l.push(it);
        }
        self.selected.set(Some(cid));
        self.changed();
    }

    /// Change one control's size, keeping it as near its old spot as the grid allows.
    fn resize_control(self: &Rc<Self>, cid: &'static str, size: Size) {
        let mut items = self.shown();
        let (col, row) = pack(&items)[cid];
        let it = items.iter_mut().find(|i| i.id == cid).unwrap();
        if (it.w, it.h) == size {
            return;
        }
        (it.w, it.h) = size;
        let order = arrange(&items, cid, col.min(COLS - size.0) as f64, row as f64);
        self.put_order(order);
        self.changed();
    }

    fn reset_layout(self: &Rc<Self>) {
        self.end_drag();
        *self.layout.borrow_mut() = layout::default_layout();
        self.selected.set(None);
        self.changed();
    }

    /// (control id, part) under the pointer; part is "remove", "corner" or "body".
    fn hit(&self, x: f64, y: f64) -> Option<(&'static str, &'static str)> {
        for it in self.shown() {
            let (tx, ty) = self.goal.borrow().get(it.id).copied().unwrap_or((-999, -999));
            let (tx, ty) = (tx as f64, ty as f64);
            let (w, h) = (px(it.w) as f64, px(it.h) as f64);
            if tx <= x && x < tx + w && ty <= y && y < ty + h {
                if x < tx + 24.0 && y < ty + 24.0 {
                    return Some((it.id, "remove"));
                }
                if x >= tx + w - 26.0 && y >= ty + h - 26.0 {
                    return Some((it.id, "corner"));
                }
                return Some((it.id, "body"));
            }
        }
        None
    }

    fn edit_press(self: &Rc<Self>, ev: &gdk::EventButton) {
        if ev.button() != 1 || ev.event_type() != gdk::EventType::ButtonPress || self.drag.borrow().is_some() {
            return;
        }
        let (x, y) = ev.position();
        let Some((cid, part)) = self.hit(x, y) else { return };
        if part == "remove" {
            self.hide_control(cid);
            return;
        }
        let it = self.layout.borrow().iter().find(|i| i.id == cid).cloned().unwrap();
        let (gx, gy) = self.goal.borrow()[cid];
        let start = self.layout.borrow().clone();
        let rows = rows_of(&self.shown());
        *self.drag.borrow_mut() = Some(Drag {
            id: cid, resize: part == "corner", moved: false, x, y, gx, gy, size: (it.w, it.h), start, rows,
        });
    }

    fn set_cursor(&self, name: &str) {
        if let Some(win) = self.canvas.window() {
            win.set_cursor(gdk::Cursor::from_name(&self.win.display(), name).as_ref());
        }
    }

    fn edit_motion(self: &Rc<Self>, (ex, ey): (f64, f64)) {
        let Some((cid, resize, moved, dx, dy, gx, gy, dsize, start)) = self.drag.borrow().as_ref().map(|d| {
            (d.id, d.resize, d.moved, ex - d.x, ey - d.y, d.gx, d.gy, d.size, d.start.clone())
        }) else {
            let name = match self.hit(ex, ey).map(|h| h.1) {
                Some("remove") => "pointer",
                Some("corner") => "se-resize",
                Some("body") => "grab",
                _ => "default",
            };
            self.set_cursor(name);
            return;
        };
        if !moved {
            if dx.abs() < 6.0 && dy.abs() < 6.0 {
                return;
            }
            if let Some(d) = self.drag.borrow_mut().as_mut() {
                d.moved = true;
            }
            if !resize {
                // lift the control above the others
                let w = self.widgets.borrow()[cid].clone();
                self.fixed.remove(&w);
                self.fixed.put(&w, gx, gy);
                self.set_cursor("grabbing");
            }
            self.selected.set(Some(cid));
            self.fill_edit_tools();
            self.apply_layout(true);
        }
        // always work from the layout as it was when the drag began, so it doesn't wander
        let base = start;
        let mut items = self.shown_of(&base);
        let (col0, row0) = (gx.div_euclid(PITCH), gy.div_euclid(PITCH));
        let order = if !resize {
            let it = items.iter().find(|i| i.id == cid).unwrap();
            let (x, y) = (gx as f64 + dx, gy as f64 + dy);
            self.at.borrow_mut().insert(cid, (x, y));
            if let Some(w) = self.widgets.borrow().get(cid) {
                self.fixed.move_(w, x as i32, y as i32);
            }
            let col = (x / PITCH as f64).min((COLS - it.w) as f64).max(0.0);
            arrange(&items, cid, col, (y / PITCH as f64).max(0.0))
        } else {
            let want = ((px(dsize.0) as f64 + dx + GAP as f64) / PITCH as f64,
                        (px(dsize.1) as f64 + dy + GAP as f64) / PITCH as f64);
            let sizes = layout::sizes(cid);
            let mut size = sizes[0];
            let dist = |s: Size| (s.0 as f64 - want.0).powi(2) + (s.1 as f64 - want.1).powi(2);
            for &s in sizes {
                if dist(s) < dist(size) {
                    size = s;
                }
            }
            let it = items.iter_mut().find(|i| i.id == cid).unwrap();
            (it.w, it.h) = size;
            if size == dsize { items } else { arrange(&items, cid, col0.min(COLS - size.0) as f64, row0 as f64) }
        };
        let key = |v: &[Item]| v.iter().map(|i| (i.id, i.w, i.h)).collect::<Vec<_>>();
        let before = key(&self.shown());
        *self.layout.borrow_mut() = base;
        self.put_order(order);
        if key(&self.shown()) != before {
            self.apply_layout(true);
            if resize {
                self.fill_edit_tools();
            }
        } else {
            self.canvas.queue_draw();
        }
    }

    fn edit_release(self: &Rc<Self>, ev: &gdk::EventButton) {
        let Some((id, resize, moved, size)) = self.drag.borrow().as_ref().map(|d| (d.id, d.resize, d.moved, d.size)) else { return };
        if ev.button() != 1 {
            return;
        }
        if !moved {
            *self.drag.borrow_mut() = None;
            self.selected.set(Some(id));
            if resize {
                // a click on the corner steps to the next size
                let sizes = layout::sizes(id);
                let n = sizes.iter().position(|s| *s == size).unwrap_or(0);
                self.resize_control(id, sizes[(n + 1) % sizes.len()]);
            } else {
                self.fill_edit_tools();
                self.apply_layout(true);
            }
            return;
        }
        self.end_drag();
    }

    fn end_drag(self: &Rc<Self>) {
        if self.drag.borrow_mut().take().is_none() {
            return;
        }
        self.changed(); // the dropped control glides into its slot
    }

    fn draw_edit(&self, cr: &cairo::Context) {
        let light = if self.dark { 1.0 } else { 0.0 };
        let moving = self.drag.borrow().as_ref().filter(|d| d.moved && !d.resize).map(|d| d.id);
        for it in self.shown() {
            let cid = it.id;
            let Some((x, y)) = self.at.borrow().get(cid).copied() else { continue };
            let (w, h) = (px(it.w) as f64, px(it.h) as f64);
            if Some(cid) == moving {
                // where it will land
                let (gx, gy) = self.goal.borrow()[cid];
                rounded(cr, gx as f64 + 1.0, gy as f64 + 1.0, w - 2.0, h - 2.0, 22.0);
                cr.set_source_rgba(0.04, 0.52, 1.0, 0.18);
                let _ = cr.fill_preserve();
                cr.set_source_rgba(0.04, 0.52, 1.0, 0.9);
                cr.set_line_width(2.0);
                cr.set_dash(&[6.0, 4.0], 0.0);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
            rounded(cr, x + 1.0, y + 1.0, w - 2.0, h - 2.0, 22.0);
            if Some(cid) == moving || Some(cid) == self.selected.get() {
                cr.set_source_rgba(0.04, 0.52, 1.0, 1.0);
                cr.set_line_width(2.0);
            } else {
                cr.set_source_rgba(light, light, light, 0.30);
                cr.set_line_width(1.0);
            }
            let _ = cr.stroke();
            // remove badge, top left
            cr.arc(x + 11.0, y + 11.0, 9.0, 0.0, 6.2832);
            cr.set_source_rgb(0.56, 0.56, 0.58);
            let _ = cr.fill();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.set_line_width(2.2);
            cr.move_to(x + 6.5, y + 11.0);
            cr.line_to(x + 15.5, y + 11.0);
            let _ = cr.stroke();
            // resize handle, bottom right
            let small = it.w == 1; // keep the caption readable on small ones
            let (cx, cy) = if small { (x + w - 9.0, y + h - 9.0) } else { (x + w - 12.0, y + h - 12.0) };
            cr.arc(cx, cy, if small { 8.0 } else { 10.0 }, 0.0, 6.2832);
            cr.set_source_rgb(0.04, 0.52, 1.0);
            let _ = cr.fill();
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.set_line_width(1.8);
            cr.move_to(cx - 4.0, cy - 4.0);
            cr.line_to(cx + 4.0, cy + 4.0);
            cr.move_to(cx - 4.0, cy);
            cr.line_to(cx - 4.0, cy - 4.0);
            cr.line_to(cx, cy - 4.0);
            cr.move_to(cx + 4.0, cy);
            cr.line_to(cx + 4.0, cy + 4.0);
            cr.line_to(cx, cy + 4.0);
            let _ = cr.stroke();
        }
    }

    fn set_on(btn: &gtk::Button, on: bool) {
        if on {
            add_class(btn, "on");
        } else {
            btn.style_context().remove_class("on");
        }
    }

    fn toggle_parts(&self, id: &str) -> Option<(gtk::Button, gtk::Label)> {
        self.toggles.borrow().get(id).cloned()
    }

    fn refresh_main(self: &Rc<Self>, light: bool) {
        let w = self.me.clone();
        // with `pactl subscribe` running, sound changes come as events: no need to ask
        let sound = !light || self.sound_watch.borrow().is_none();
        bg(move || {
            let bt = if light { None } else { Some(system::bt_state()) };
            (system::wifi_state(), bt, system::dnd_state(), sound.then(system::volume))
        }, move |(wifi, bt, dnd, vol)| {
            let Some(cc) = w.upgrade() else { return };
            if cc.closed.get() {
                return; // the answer came back after the window shut
            }
            if let Some((v, muted)) = vol {
                cc.muted.set(muted);
                cc.set_vol_slider(v);
            }
            {
                let mut last = cc.last.borrow_mut();
                last.wifi = Some(wifi);
                last.dnd = Some(dnd);
                last.dark = Some(dark_mode());
                if bt.is_some() {
                    last.bt = bt;
                }
            }
            cc.apply_state();
        });
    }

    /// Write the last known system state onto the controls.
    fn apply_state(self: &Rc<Self>) {
        self.show_sound(self.muted.get());
        let last = self.last.borrow();
        if let (Some((won, ssid)), Some((b, sub))) = (&last.wifi, self.toggle_parts("wifi")) {
            Self::set_on(&b, *won);
            sub.set_text(if *won && !ssid.is_empty() { ssid } else if *won { "On" } else { "Off" });
        }
        if let (Some((bon, devs)), Some((b, sub))) = (&last.bt, self.toggle_parts("bt")) {
            Self::set_on(&b, *bon);
            let conn = devs.iter().find(|d| d.connected).map(|d| d.name.as_str());
            sub.set_text(match (bon, conn) {
                (true, Some(n)) => n,
                (true, None) => "On",
                _ => "Off",
            });
        }
        if let (Some(dk), Some((b, sub))) = (last.dark, self.toggle_parts("dark")) {
            Self::set_on(&b, dk);
            sub.set_text(if dk { "On" } else { "Off" });
        }
        if let Some((b, sub)) = self.toggle_parts("rotate") {
            let lk = system::rotation_locked();
            Self::set_on(&b, lk);
            sub.set_text(if lk { "Locked" } else { "Auto" });
        }
        if let (Some(dnd), Some((b, sub))) = (last.dnd, self.toggle_parts("focus")) {
            Self::set_on(&b, dnd);
            sub.set_text(if dnd { "Do Not Disturb" } else { "Off" });
        }
        drop(last);
        self.refresh_media();
    }

    fn refresh_media(self: &Rc<Self>) {
        let info = self.media.info().filter(|i| !i.title.is_empty() || !i.artist.is_empty());
        {
            let parts = self.media_parts.borrow();
            let Some(p) = parts.as_ref() else { return };
            match &info {
                Some(i) => {
                    p.title.set_text(if i.title.is_empty() { "Unknown" } else { &i.title });
                    p.artist.set_text(&i.artist);
                    p.play.set_from_icon_name(Some(if i.playing { "media-playback-pause-symbolic" }
                        else { "media-playback-start-symbolic" }), gtk::IconSize::Menu);
                }
                None => {
                    p.title.set_text("Not Playing");
                    p.artist.set_text("");
                    p.play.set_from_icon_name(Some("media-playback-start-symbolic"), gtk::IconSize::Menu);
                }
            }
            p.play.set_pixel_size(16);
        }
        self.set_art(info.as_ref().map(|i| i.art.as_str()).unwrap_or(""));
    }

    fn show_sound(&self, muted: bool) {
        self.muted.set(muted);
        let Some((b, sub)) = self.toggle_parts("sound") else { return };
        Self::set_on(&b, !muted);
        sub.set_text(if muted { "Silent" } else { "On" });
        if let Some(img) = b.child().and_downcast::<gtk::Image>() {
            img.set_from_icon_name(Some(if muted { "audio-volume-muted-symbolic" } else { "audio-volume-high-symbolic" }),
                gtk::IconSize::Menu);
            img.set_pixel_size(18);
        }
    }

    // --- actions ---
    fn toggle_mute(self: &Rc<Self>) {
        let muted = !self.muted.get();
        self.show_sound(muted);
        bg(move || run(&["pactl", "set-sink-mute", "@DEFAULT_SINK@", if muted { "1" } else { "0" }], 15), |_| {});
    }

    /// Volume and mute from pactl, after a sound change event.
    fn refresh_sound(self: &Rc<Self>) {
        let w = self.me.clone();
        bg(system::volume, move |(v, muted)| {
            if let Some(cc) = w.upgrade() {
                if !cc.closed.get() {
                    cc.show_sound(muted);
                    cc.set_vol_slider(v);
                }
            }
        });
    }

    fn set_vol_slider(&self, v: i32) {
        let Some(sc) = self.vol_scale.borrow().clone() else { return };
        if (sc.value() - v as f64).abs() >= 1.0 && !sc.has_grab() {
            self.vol_sync.set(true);
            sc.set_value(v as f64);
            self.vol_sync.set(false);
        }
    }

    fn after(self: &Rc<Self>, ms: u64, f: impl FnOnce(&Rc<Self>) + 'static) {
        let w = self.me.clone();
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if let Some(cc) = w.upgrade() {
                f(&cc);
            }
        });
    }

    fn toggle_wifi(self: &Rc<Self>) {
        let on = match self.last.borrow().wifi.clone() {
            Some((on, _)) => on,
            None => system::wifi_state().0,
        };
        self.set_wifi(!on);
    }

    /// Show the new state at once, switch in the background, then read the real state back.
    fn set_wifi(self: &Rc<Self>, on: bool) {
        self.last.borrow_mut().wifi = Some((on, String::new()));
        self.apply_state();
        let w = self.me.clone();
        bg(move || system::set_wifi(on), move |_| {
            let Some(cc) = w.upgrade() else { return };
            cc.refresh_main(true);
            if cc.view() == "wifi" {
                cc.refresh_wifi(false);
            }
            if on {
                // networks and the connection come a moment after the radio
                cc.after(1500, |cc| {
                    cc.refresh_main(true);
                    if cc.view() == "wifi" {
                        cc.refresh_wifi(false);
                    }
                });
            }
        });
    }

    fn toggle_bt(self: &Rc<Self>) {
        let on = match self.last.borrow().bt.as_ref() {
            Some((on, _)) => *on,
            None => system::bt_state().0,
        };
        self.set_bt(!on);
    }

    fn set_bt(self: &Rc<Self>, on: bool) {
        if !on {
            self.bt_stop_discovery();
        }
        let devs = self.last.borrow().bt.as_ref().map(|b| b.1.clone()).unwrap_or_default();
        self.last.borrow_mut().bt = Some((on, if on { devs } else { vec![] }));
        self.apply_state();
        let w = self.me.clone();
        bg(move || system::set_bt(on), move |_| {
            let Some(cc) = w.upgrade() else { return };
            cc.refresh_main(false);
            if cc.view() == "bt" {
                cc.refresh_bt();
            }
            if on {
                // paired devices reconnect a moment after the radio
                cc.after(1500, |cc| cc.refresh_main(false));
            }
        });
    }

    fn toggle_dark(&self) {
        spawn(&[&paths::helper("theme-toggle").to_string_lossy()]);
        self.close();
    }

    fn toggle_dnd(self: &Rc<Self>) {
        let on = !self.last.borrow().dnd.unwrap_or_else(system::dnd_state);
        self.last.borrow_mut().dnd = Some(on);
        self.apply_state();
        let w = self.me.clone();
        bg(move || system::set_dnd(on), move |_| {
            if let Some(cc) = w.upgrade() {
                cc.refresh_main(true);
            }
        });
    }

    fn toggle_rotation(self: &Rc<Self>) {
        run(&[&paths::helper("auto-rotate").to_string_lossy(), "--toggle-lock"], 15);
        self.apply_state();
    }

    /// Shows the on-screen keyboard (Onboard), starting it first if needed.
    fn touch_keyboard(&self) {
        self.close();
        bg(|| {
            let (code, _, _) = run(&["dbus-send", "--session", "--type=method_call", "--dest=org.onboard.Onboard",
                "/org/onboard/Onboard/Keyboard", "org.onboard.Onboard.Keyboard.Show"], 5);
            if code != 0 {
                use std::os::unix::process::CommandExt;
                let _ = std::process::Command::new("onboard")
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .process_group(0)
                    .spawn();
            }
        }, |_| {});
    }

    fn screenshot(&self) {
        self.close();
        glib::timeout_add_local_once(Duration::from_millis(350), || spawn(&["xfce4-screenshooter"]));
    }

    fn on_bright(self: &Rc<Self>, sc: &gtk::Scale) {
        let Some(dev) = self.bl_dev.borrow().clone() else { return };
        let (_, _, mx) = system::backlight();
        let val = sc.value() * mx as f64 / 100.0;
        if let Some(t) = self.bright_pending.borrow_mut().take() {
            t.remove();
        }
        let w = self.me.clone();
        *self.bright_pending.borrow_mut() = Some(glib::timeout_add_local_once(Duration::from_millis(60), move || {
            bg(move || system::set_backlight(&dev, val), |_| {});
            if let Some(cc) = w.upgrade() {
                *cc.bright_pending.borrow_mut() = None;
            }
        }));
    }

    fn on_vol(&self, sc: &gtk::Scale) {
        if self.vol_sync.get() {
            return;
        }
        // moving the slider unmutes, as before; only the latest level is applied, in order
        system::set_volume(sc.value() as i32, self.muted.get());
        self.show_sound(false);
    }

    // --- list views (Wi-Fi / Bluetooth) ---
    fn list_view(self: &Rc<Self>, title: &str, sw: &gtk::Switch, body: &gtk::Box,
                 on_switch: fn(&Rc<Self>, bool), footer_label: &str, footer_cmd: Vec<String>) -> gtk::Box {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 2);
        add_class(&panel, "panel");
        panel.set_size_request(WIDTH, -1);
        let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        hdr.set_margin_bottom(4);
        let back = gtk::Button::new();
        add_class(&back, "media-btn");
        back.add(&icon("go-previous-symbolic", 16));
        let w = self.me.clone();
        back.connect_clicked(move |_| {
            if let Some(cc) = w.upgrade() {
                cc.show_view("main");
            }
        });
        back.set_no_show_all(self.anchor.is_some());
        hdr.pack_start(&back, false, false, 0);
        let t = gtk::Label::new(Some(title));
        t.set_xalign(0.0);
        add_class(&t, "header-title");
        hdr.pack_start(&t, true, true, 0);
        sw.set_valign(gtk::Align::Center);
        let w = self.me.clone();
        sw.connect_state_set(move |_, st| {
            if let Some(cc) = w.upgrade() {
                on_switch(&cc, st);
            }
            Propagation::Proceed
        });
        hdr.pack_end(sw, false, false, 0);
        panel.add(&hdr);
        let sep = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        add_class(&sep, "sep");
        panel.add(&sep);
        panel.add(body);
        let sep2 = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        add_class(&sep2, "sep");
        panel.add(&sep2);
        let f = gtk::Button::new();
        add_class(&f, "flat-tile");
        add_class(&f, "footer-btn");
        let fl = gtk::Label::new(Some(footer_label));
        fl.set_xalign(0.0);
        f.add(&fl);
        let w = self.me.clone();
        f.connect_clicked(move |_| {
            let args: Vec<&str> = footer_cmd.iter().map(|s| s.as_str()).collect();
            spawn(&args);
            if let Some(cc) = w.upgrade() {
                cc.close();
            }
        });
        panel.add(&f);
        panel
    }

    /// One network/device row. options: (label, callback) pairs shown under the row.
    fn net_row(self: &Rc<Self>, icon_name: &str, name: &str, active: bool, lock: bool, cb: impl Fn() + 'static,
               sub: Option<&str>, options: Vec<(String, Box<dyn Fn()>)>) -> gtk::Box {
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let b = gtk::Button::new();
        add_class(&b, "flat-tile");
        add_class(&b, "net-row");
        b.set_hexpand(true);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let ic = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        add_class(&ic, "net-icon");
        ic.set_size_request(32, 32);
        ic.set_valign(gtk::Align::Center);
        if active {
            add_class(&ic, "active");
        }
        let im = icon(icon_name, 16);
        im.set_halign(gtk::Align::Center);
        im.set_valign(gtk::Align::Center);
        ic.set_center_widget(Some(&im));
        row.pack_start(&ic, false, false, 0);
        let v = gtk::Box::new(gtk::Orientation::Vertical, 0);
        v.set_valign(gtk::Align::Center);
        let nl = gtk::Label::new(Some(name));
        nl.set_xalign(0.0);
        nl.set_ellipsize(pango::EllipsizeMode::End);
        add_class(&nl, "net-name");
        v.add(&nl);
        if let Some(sub) = sub {
            let sl = gtk::Label::new(Some(sub));
            sl.set_xalign(0.0);
            add_class(&sl, "tile-sub");
            v.add(&sl);
        }
        row.pack_start(&v, true, true, 0);
        if lock {
            let lk = icon("system-lock-screen-symbolic", 13);
            lk.set_opacity(0.6);
            row.pack_end(&lk, false, false, 4);
        }
        b.add(&row);
        b.connect_clicked(move |_| cb());
        line.pack_start(&b, true, true, 0);
        if !options.is_empty() {
            let more = gtk::Button::new();
            add_class(&more, "more-btn");
            more.set_valign(gtk::Align::Center);
            more.set_tooltip_text(Some("Options"));
            more.add(&icon("view-more-horizontal-symbolic", 16));
            line.pack_end(&more, false, false, 0);
            let rev = gtk::Revealer::new();
            rev.set_transition_type(gtk::RevealerTransitionType::SlideDown);
            rev.set_transition_duration(150);
            let ob = gtk::Box::new(gtk::Orientation::Vertical, 0);
            add_class(&ob, "opt-box");
            for (label, ocb) in options {
                let o = gtk::Button::new();
                add_class(&o, "flat-tile");
                add_class(&o, "opt-row");
                let ol = gtk::Label::new(Some(&label));
                ol.set_xalign(0.0);
                o.add(&ol);
                if label.starts_with("Forget") || label.starts_with("Remove") {
                    add_class(&o, "danger");
                }
                o.connect_clicked(move |_| ocb());
                ob.add(&o);
            }
            rev.add(&ob);
            let (r, w) = (rev.clone(), self.me.clone());
            more.connect_clicked(move |_| {
                r.set_reveal_child(!r.reveals_child());
                let w = w.clone();
                glib::timeout_add_local_once(Duration::from_millis(170), move || {
                    if let Some(cc) = w.upgrade() {
                        cc.win.resize(1, 1);
                    }
                });
            });
            outer.add(&line);
            outer.add(&rev);
        } else {
            outer.add(&line);
        }
        outer
    }

    // Wi-Fi
    fn build_wifi(self: &Rc<Self>) -> gtk::Box {
        let panel = self.list_view("Wi-Fi", &self.wifi_sw, &self.wifi_body, Self::wifi_switch, "Network Settings…",
            vec![paths::helper("system-settings").to_string_lossy().into_owned(), "network".into()]);
        // set the real state before the switch is shown, so it doesn't slide on open
        self.wifi_sync.set(true);
        self.wifi_sw.set_active(system::wifi_state().0);
        self.wifi_sync.set(false);
        panel
    }

    fn wifi_switch(self: &Rc<Self>, state: bool) {
        if self.wifi_sync.get() {
            return;
        }
        self.set_wifi(state);
    }

    fn refresh_wifi(self: &Rc<Self>, rescan: bool) {
        if self.wifi_body.children().is_empty() {
            section(&self.wifi_body, "Searching…");
            self.wifi_body.show_all();
        }
        let w = self.me.clone();
        bg(move || {
            let (on, _) = system::wifi_state();
            (on, if on { system::wifi_networks(rescan) } else { (vec![], vec![]) })
        }, move |(on, (known, other))| {
            let Some(cc) = w.upgrade() else { return };
            cc.fill_wifi(on, known, other, rescan);
        });
    }

    fn fill_wifi(self: &Rc<Self>, on: bool, known: Vec<Network>, other: Vec<Network>, rescan: bool) {
        self.wifi_sync.set(true);
        self.wifi_sw.set_active(on);
        self.wifi_sync.set(false);
        let body = &self.wifi_body;
        clear(body);
        if !on {
            section(body, "Wi-Fi is off");
        } else {
            if !known.is_empty() {
                section(body, "Known Networks");
                for n in &known {
                    let mut opts: Vec<(String, Box<dyn Fn()>)> = Vec::new();
                    let (w, n2) = (self.me.clone(), n.clone());
                    if n.active {
                        opts.push(("Disconnect".into(), Box::new(move || {
                            if let Some(cc) = w.upgrade() {
                                cc.wifi_cmd(vec!["nmcli".into(), "con".into(), "down".into(), "id".into(), n2.ssid.clone()], "Disconnecting…");
                            }
                        })));
                    } else {
                        opts.push(("Connect".into(), Box::new(move || {
                            if let Some(cc) = w.upgrade() {
                                cc.connect_wifi(&n2);
                            }
                        })));
                    }
                    let (w, s) = (self.me.clone(), n.ssid.clone());
                    opts.push(("Network Settings…".into(), Box::new(move || {
                        if let Some(cc) = w.upgrade() {
                            let uuid = system::con_uuid(&s);
                            cc.open_and_close(&["nm-connection-editor", "--edit", &uuid]);
                        }
                    })));
                    let (w, s) = (self.me.clone(), n.ssid.clone());
                    opts.push(("Forget This Network".into(), Box::new(move || {
                        if let Some(cc) = w.upgrade() {
                            cc.wifi_cmd(vec!["nmcli".into(), "con".into(), "delete".into(), "id".into(), s.clone()], "Forgetting…");
                        }
                    })));
                    let (w, n2) = (self.me.clone(), n.clone());
                    body.add(&self.net_row(&wifi_icon_name(n.signal), &n.ssid, n.active, n.secure, move || {
                        if let Some(cc) = w.upgrade() {
                            cc.connect_wifi(&n2);
                        }
                    }, if n.active { Some("Connected") } else { None }, opts));
                }
            }
            let exp = gtk::Expander::new(Some("Other Networks"));
            add_class(&exp, "list-section");
            let ob = gtk::Box::new(gtk::Orientation::Vertical, 2);
            for n in other.iter().take(12) {
                let (w, n2) = (self.me.clone(), n.clone());
                ob.add(&self.net_row(&wifi_icon_name(n.signal), &n.ssid, false, n.secure, move || {
                    if let Some(cc) = w.upgrade() {
                        cc.connect_wifi(&n2);
                    }
                }, None, vec![]));
            }
            if other.is_empty() {
                section(&ob, "None found");
            }
            exp.add(&ob);
            exp.set_expanded(known.is_empty());
            body.add(&exp);
        }
        body.show_all();
        self.win.resize(1, 1);
        // show the cached list instantly, then scan once for fresh results
        if on && !rescan && !self.scanned.get() {
            self.scanned.set(true);
            self.after(300, |cc| cc.refresh_wifi(true));
        }
    }

    fn open_and_close(&self, cmd: &[&str]) {
        let args: Vec<&str> = if cmd.last().is_some_and(|c| !c.is_empty()) {
            cmd.iter().copied().filter(|c| !c.is_empty()).collect()
        } else {
            cmd[..1].to_vec()
        };
        spawn(&args);
        self.close();
    }

    fn busy(&self, msg: &str) {
        clear(&self.wifi_body);
        section(&self.wifi_body, msg);
        self.wifi_body.show_all();
    }

    fn wifi_cmd(self: &Rc<Self>, cmd: Vec<String>, msg: &str) {
        self.busy(msg);
        let w = self.me.clone();
        bg(move || {
            let args: Vec<&str> = cmd.iter().map(|s| s.as_str()).collect();
            run(&args, 30)
        }, move |_| {
            if let Some(cc) = w.upgrade() {
                cc.refresh_wifi(false);
                cc.refresh_main(false);
            }
        });
    }

    fn connect_wifi(self: &Rc<Self>, n: &Network) {
        if n.active {
            return;
        }
        if n.known || !n.secure {
            let cmd: Vec<String> = if n.known {
                vec!["nmcli".into(), "con".into(), "up".into(), "id".into(), n.ssid.clone()]
            } else {
                vec!["nmcli".into(), "dev".into(), "wifi".into(), "connect".into(), n.ssid.clone()]
            };
            self.busy(&format!("Connecting to {}…", n.ssid));
            let w = self.me.clone();
            bg(move || {
                let args: Vec<&str> = cmd.iter().map(|s| s.as_str()).collect();
                run(&args, 40)
            }, move |_| {
                if let Some(cc) = w.upgrade() {
                    cc.refresh_wifi(false);
                    cc.refresh_main(false);
                }
            });
        } else {
            self.ask_password(n);
        }
    }

    fn ask_password(self: &Rc<Self>, n: &Network) {
        let body = &self.wifi_body;
        clear(body);
        section(body, &format!("Password for “{}”", n.ssid));
        let e = gtk::Entry::new();
        e.set_visibility(false);
        add_class(&e, "pw");
        e.set_input_purpose(gtk::InputPurpose::Password);
        e.set_margin_start(6);
        e.set_margin_end(6);
        body.add(&e);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_halign(gtk::Align::End);
        row.set_margin_top(6);
        row.set_margin_end(6);
        let cancel = gtk::Button::with_label("Cancel");
        let w = self.me.clone();
        cancel.connect_clicked(move |_| {
            if let Some(cc) = w.upgrade() {
                cc.refresh_wifi(false);
            }
        });
        let ok = gtk::Button::with_label("Join");
        add_class(&ok, "suggested-action");
        let (w, ssid, entry) = (self.me.clone(), n.ssid.clone(), e.clone());
        let join = Rc::new(move || {
            let Some(cc) = w.upgrade() else { return };
            let pw = entry.text().to_string();
            cc.busy(&format!("Joining {ssid}…"));
            let (w2, ssid2) = (cc.me.clone(), ssid.clone());
            bg(move || run(&["nmcli", "dev", "wifi", "connect", &ssid2, "password", &pw], 45), move |r| {
                let Some(cc) = w2.upgrade() else { return };
                if r.0 != 0 {
                    cc.busy("Could not join. Check the password.");
                    cc.after(2000, |cc| cc.refresh_wifi(false));
                } else {
                    cc.refresh_wifi(false);
                    cc.refresh_main(false);
                }
            });
        });
        let j = join.clone();
        ok.connect_clicked(move |_| j());
        e.connect_activate(move |_| join());
        row.add(&cancel);
        row.add(&ok);
        body.add(&row);
        body.show_all();
        e.grab_focus();
    }

    // Bluetooth
    fn build_bt(self: &Rc<Self>) -> gtk::Box {
        let panel = self.list_view("Bluetooth", &self.bt_sw, &self.bt_body, Self::bt_switch, "Bluetooth Settings…",
            vec!["blueman-manager".into()]);
        // set the real state before the switch is shown, so it doesn't slide on open
        self.bt_sync.set(true);
        self.bt_sw.set_active(system::bt_state().0);
        self.bt_sync.set(false);
        *self.bt_other_box.borrow_mut() = None;
        panel
    }

    fn bt_switch(self: &Rc<Self>, state: bool) {
        if self.bt_sync.get() {
            return;
        }
        self.set_bt(state);
    }

    fn bt_busy(&self, msg: &str) {
        clear(&self.bt_body);
        section(&self.bt_body, msg);
        self.bt_body.show_all();
    }

    fn refresh_bt(self: &Rc<Self>) {
        if self.bt_body.children().is_empty() {
            section(&self.bt_body, "Loading…");
            self.bt_body.show_all();
        }
        let w = self.me.clone();
        bg(|| system::bt_adapter_and_devices().unwrap_or((None, false, vec![])), move |(adapter, on, devs)| {
            let Some(cc) = w.upgrade() else { return };
            *cc.bt_adapter.borrow_mut() = adapter;
            if cc.bt_sw.is_active() != on {
                cc.bt_sync.set(true);
                cc.bt_sw.set_active(on);
                cc.bt_sync.set(false);
            }
            let body = &cc.bt_body;
            clear(body);
            *cc.bt_other_box.borrow_mut() = None;
            if !on {
                cc.bt_stop_discovery();
                section(body, "Bluetooth is off");
            } else {
                let mine: Vec<&Device> = devs.iter().filter(|d| d.paired).collect();
                section(body, "My Devices");
                for d in &mine {
                    let mut opts: Vec<(String, Box<dyn Fn()>)> = Vec::new();
                    let (w, d2) = (cc.me.clone(), (*d).clone());
                    opts.push((if d.connected { "Disconnect" } else { "Connect" }.into(), Box::new(move || {
                        if let Some(cc) = w.upgrade() {
                            cc.bt_connect(&d2);
                        }
                    })));
                    let w = cc.me.clone();
                    opts.push(("Bluetooth Settings…".into(), Box::new(move || {
                        if let Some(cc) = w.upgrade() {
                            cc.open_and_close(&["blueman-manager"]);
                        }
                    })));
                    let (w, d2) = (cc.me.clone(), (*d).clone());
                    opts.push(("Remove Device".into(), Box::new(move || {
                        if let Some(cc) = w.upgrade() {
                            cc.bt_remove(&d2);
                        }
                    })));
                    let (w, d2) = (cc.me.clone(), (*d).clone());
                    body.add(&cc.net_row(&bt_icon(d), &d.name, d.connected, false, move || {
                        if let Some(cc) = w.upgrade() {
                            cc.bt_connect(&d2);
                        }
                    }, Some(if d.connected { "Connected" } else { "Not Connected" }), opts));
                }
                if mine.is_empty() {
                    section(body, "No paired devices");
                }
                // Other Devices: found by a live search while this view is open
                let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let l = gtk::Label::new(Some("Other Devices"));
                l.set_xalign(0.0);
                add_class(&l, "list-section");
                hdr.pack_start(&l, false, false, 0);
                let sp = gtk::Spinner::new();
                sp.start();
                sp.set_valign(gtk::Align::Center);
                sp.set_opacity(0.6);
                hdr.pack_start(&sp, false, false, 0);
                body.add(&hdr);
                let other = gtk::Box::new(gtk::Orientation::Vertical, 2);
                body.add(&other);
                *cc.bt_other_box.borrow_mut() = Some(other);
                *cc.bt_other_key.borrow_mut() = None;
                cc.fill_bt_other(&devs);
                cc.bt_start_discovery();
            }
            body.show_all();
            cc.win.resize(1, 1);
        });
    }

    fn fill_bt_other(self: &Rc<Self>, devs: &[Device]) {
        let Some(bx) = self.bt_other_box.borrow().clone() else { return };
        // only named devices seen during this search (they have a signal reading)
        let mut others: Vec<&Device> = devs.iter().filter(|d| !d.paired && d.named && d.rssi.is_some()).collect();
        others.sort_by_key(|d| d.name.to_lowercase());
        others.truncate(12);
        let key: Vec<(String, String)> = others.iter().map(|d| (d.mac.clone(), d.name.clone())).collect();
        if self.bt_other_key.borrow().as_ref() == Some(&key) {
            return;
        }
        *self.bt_other_key.borrow_mut() = Some(key);
        clear(&bx);
        for d in &others {
            let (w, d2) = (self.me.clone(), (*d).clone());
            bx.add(&self.net_row(&bt_icon(d), &d.name, false, false, move || {
                if let Some(cc) = w.upgrade() {
                    cc.bt_pair(&d2);
                }
            }, None, vec![]));
        }
        if others.is_empty() {
            let l = gtk::Label::new(Some("Looking for devices…"));
            l.set_xalign(0.0);
            add_class(&l, "tile-sub");
            l.set_margin_start(6);
            l.set_margin_bottom(4);
            bx.add(&l);
        }
        bx.show_all();
        self.win.resize(1, 1);
    }

    fn adapter_call(&self, method: &str, timeout: i32) {
        let Some(adapter) = self.bt_adapter.borrow().clone() else { return };
        if let Some(sys) = system::system_bus() {
            sys.call(Some("org.bluez"), &adapter, "org.bluez.Adapter1", method, None, None,
                gio::DBusCallFlags::NONE, timeout, gio::Cancellable::NONE, |_| {});
        }
    }

    fn bt_start_discovery(self: &Rc<Self>) {
        if self.bt_poll.borrow().is_some() || self.bt_adapter.borrow().is_none() {
            return;
        }
        self.adapter_call("StartDiscovery", 5000);
        let w = self.me.clone();
        *self.bt_poll.borrow_mut() = Some(glib::timeout_add_local(Duration::from_millis(2000), move || {
            match w.upgrade() {
                Some(cc) => cc.bt_poll_tick(),
                None => ControlFlow::Break,
            }
        }));
    }

    fn bt_poll_tick(self: &Rc<Self>) -> ControlFlow {
        if !self.win.is_visible() || self.view() != "bt" || self.bt_other_box.borrow().is_none() {
            *self.bt_poll.borrow_mut() = None;
            self.bt_stop_discovery();
            return ControlFlow::Break;
        }
        let w = self.me.clone();
        bg(|| system::bt_adapter_and_devices().map(|r| r.2).unwrap_or_default(), move |devs| {
            if let Some(cc) = w.upgrade() {
                cc.fill_bt_other(&devs);
            }
        });
        ControlFlow::Continue
    }

    fn bt_stop_discovery(&self) {
        if let Some(src) = self.bt_poll.borrow_mut().take() {
            src.remove();
        }
        self.adapter_call("StopDiscovery", 3000);
    }

    fn bt_pair(self: &Rc<Self>, d: &Device) {
        self.bt_stop_discovery();
        *self.bt_other_box.borrow_mut() = None;
        self.busy_dialog.set(true); // a "confirm the code" dialog may appear; don't auto-close
        let body = &self.bt_body;
        clear(body);
        section(body, &format!("Connecting to {}…", d.name));
        let hint = gtk::Label::new(Some("If a code appears, confirm it on both devices."));
        hint.set_xalign(0.0);
        add_class(&hint, "tile-sub");
        hint.set_margin_start(6);
        hint.set_line_wrap(true);
        body.add(&hint);
        body.show_all();
        self.win.resize(1, 1);

        let finished = {
            let (w, name) = (self.me.clone(), d.name.clone());
            move |ok: bool| {
                let Some(cc) = w.upgrade() else { return };
                cc.busy_dialog.set(false);
                cc.win.present();
                if ok {
                    cc.refresh_bt();
                    cc.refresh_main(false);
                } else {
                    cc.bt_busy(&format!("Couldn’t connect to {name}."));
                    cc.win.resize(1, 1);
                    cc.after(2500, |cc| cc.refresh_bt());
                }
            }
        };
        let Some(sys) = system::system_bus() else { return finished(false) };
        let path = d.path.clone();
        sys.call(Some("org.bluez"), &d.path, "org.bluez.Device1", "Pair", None, None,
            gio::DBusCallFlags::NONE, 60000, gio::Cancellable::NONE, move |res| {
                let ok = match res {
                    Ok(_) => true,
                    Err(e) => e.to_string().contains("AlreadyExists"),
                };
                if !ok {
                    return finished(false);
                }
                bg(move || {
                    if let Some(sys) = system::system_bus() {
                        let _ = sys.call_sync(Some("org.bluez"), &path, "org.freedesktop.DBus.Properties", "Set",
                            Some(&("org.bluez.Device1", "Trusted", true.to_variant()).to_variant()), None,
                            gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE);
                        let _ = sys.call_sync(Some("org.bluez"), &path, "org.bluez.Device1", "Connect", None, None,
                            gio::DBusCallFlags::NONE, 20000, gio::Cancellable::NONE);
                    }
                    true
                }, finished);
            });
    }

    fn bt_remove(self: &Rc<Self>, d: &Device) {
        self.bt_busy(&format!("Removing {}…", d.name));
        let (w, mac) = (self.me.clone(), d.mac.clone());
        bg(move || run(&["bluetoothctl", "remove", &mac], 15), move |_| {
            if let Some(cc) = w.upgrade() {
                cc.refresh_bt();
                cc.refresh_main(false);
            }
        });
    }

    fn bt_connect(self: &Rc<Self>, d: &Device) {
        self.bt_busy(&format!("{}{}…", if d.connected { "Disconnecting " } else { "Connecting " }, d.name));
        let (w, mac, connected) = (self.me.clone(), d.mac.clone(), d.connected);
        bg(move || run(&["bluetoothctl", if connected { "disconnect" } else { "connect" }, &mac], 20), move |_| {
            if let Some(cc) = w.upgrade() {
                cc.refresh_bt();
                cc.refresh_main(false);
            }
        });
    }
}
