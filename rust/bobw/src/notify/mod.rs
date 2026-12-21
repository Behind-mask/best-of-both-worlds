//! macOS-style notification banners for Xfce.
//!
//! Replaces xfce4-notifyd as org.freedesktop.Notifications and also announces Bluetooth,
//! charger, battery and Wi-Fi events. When the top-bar island runs, the charger, Bluetooth and
//! Wi-Fi messages and level popups (brightness keys) show there instead of as banners.
//! Hosted by cc-tray when it can take the name; otherwise it runs on its own as the user's
//! xfce4-notifyd.service (systemd override). Undo: ~/.local/bin/mac-notify-undo

mod events;
mod pictures;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::Duration;

use gdk::prelude::*;
use glib::{ControlFlow, Propagation, SourceId, ToVariant, Variant, VariantTy};
use gtk::cairo;
use gtk::prelude::*;

use crate::{island, paths};
use pictures::{app_pixbuf, hint_pixbuf, label, load_pixbuf, markup, picture, play, split_origin, tile};

const BUS_NAME: &str = "org.freedesktop.Notifications";
const PATH: &str = "/org/freedesktop/Notifications";
const SERVER: &str = "mac-notify";
const WIDTH: i32 = 360; // card width
const PAD: i32 = 18; // transparent room around the card for its shadow
const EDGE: i32 = 10; // gap from the screen edge / top bar
const GAP: i32 = 10; // gap between cards
const MAX_CARDS: usize = 4;
const DEFAULT_SECONDS: f64 = 6.0;
const MAX_BROWSER_SECONDS: f64 = 7.0;
const TEAMS_HOSTS: [&str; 3] = ["teams.cloud.microsoft", "teams.microsoft.com", "teams.live.com"];
const TEAMS_ICON: &str = ".local/share/icons/hicolor/512x512/apps/brave-ompifgpmddkgmclendfeacglnodjjndh-Default.png";

pub(crate) const BLUE: &str = "#0a84ff";
pub(crate) const GREEN: &str = "#30b855";
pub(crate) const RED: &str = "#ff453a";
pub(crate) const ORANGE: &str = "#ff9f0a";

const XML: &str = r#"<node><interface name="org.freedesktop.Notifications">
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="Notify">
 <arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/>
 <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/>
 <arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/>
</method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<method name="GetServerInformation">
 <arg type="s" direction="out"/><arg type="s" direction="out"/>
 <arg type="s" direction="out"/><arg type="s" direction="out"/>
</method>
<signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface></node>"#;

fn css(dark: bool) -> String {
    let (bg, border, shadow, fg, dim, button, hover, close) = if dark {
        ("rgba(42,42,46,0.97)", "rgba(255,255,255,0.13)", "0.45", "#f5f5f7", "#a1a1a6",
         "rgba(255,255,255,0.11)", "rgba(255,255,255,0.19)", "#45454a")
    } else {
        ("rgba(244,244,246,0.97)", "rgba(0,0,0,0.10)", "0.22", "#1d1d1f", "#6e6e73",
         "rgba(0,0,0,0.07)", "rgba(0,0,0,0.13)", "#f4f4f6")
    };
    format!(
        "
window.macnotify, window.macnotify decoration {{ background: transparent; box-shadow: none; }}
.macnotify .card {{
  background-color: {bg}; border: 1px solid {border}; border-radius: 18px;
  padding: 13px 14px; box-shadow: 0 6px 16px rgba(0,0,0,{shadow});
}}
.macnotify label {{ color: {fg}; text-shadow: none; font-family: Inter, Roboto, sans-serif; }}
.macnotify label.title {{ font-weight: 700; font-size: 10.5pt; }}
.macnotify label.body {{ font-size: 10.5pt; }}
.macnotify label.dim {{ color: {dim}; font-size: 9pt; }}
.macnotify button {{
  background-image: none; background-color: {button}; color: {fg};
  border: none; box-shadow: none; text-shadow: none; outline: none;
}}
.macnotify button:hover {{ background-color: {hover}; }}
.macnotify button.pill {{ border-radius: 9px; padding: 3px 12px; min-height: 22px; }}
.macnotify button.close {{
  background-color: {close}; border: 1px solid {border}; border-radius: 50%;
  min-width: 22px; min-height: 22px; padding: 0; box-shadow: 0 1px 4px rgba(0,0,0,0.3);
}}
.macnotify button.close label {{ font-size: 11pt; font-weight: 600; }}
.macnotify progressbar trough {{ min-height: 6px; border: none; border-radius: 3px; background: {button}; }}
.macnotify progressbar progress {{ min-height: 6px; border: none; border-radius: 3px; background: #0a84ff; }}
"
    )
}

pub(crate) fn log(msg: &str) {
    let t = glib::DateTime::now_local()
        .ok()
        .and_then(|d| d.format("%F %T").ok())
        .map(|s| s.to_string())
        .unwrap_or_default();
    eprintln!("{t} {msg}");
}

/// How the banner's icon is made.
#[derive(Clone)]
enum IconSpec {
    Picture(gdk::gdk_pixbuf::Pixbuf),
    Tile(String, String),
}

#[derive(Clone)]
struct Spec {
    title: String,
    body: String, // Pango markup
    source: Option<String>,
    icon: IconSpec,
    thumb: Option<gdk::gdk_pixbuf::Pixbuf>,
    round: bool,
    actions: Vec<(String, String)>,
    critical: bool,
    seconds: f64,
    value: Option<f64>,
    buttons: Vec<(String, String)>,
}

impl Spec {
    fn has_action(&self, key: &str) -> bool {
        self.actions.iter().any(|(k, _)| k == key)
    }
}

// ---------------------------------------------------------------- banner

struct Banner {
    id: u32,
    spec: Spec,
    win: gtk::Window,
    close: gtk::Button,
    timer: RefCell<Option<SourceId>>,
    leaving: Cell<bool>,
    x: Cell<Option<f64>>,
    y: Cell<Option<f64>>,
    opacity: Cell<f64>,
    width: i32,
    height: Cell<i32>,
}

impl Banner {
    fn new(m: &Rc<Manager>, id: u32, spec: Spec) -> Rc<Banner> {
        let win = gtk::Window::new(gtk::WindowType::Popup);
        win.set_type_hint(gdk::WindowTypeHint::Notification);
        win.set_title("mac-notify");
        win.set_app_paintable(true);
        if let Some(v) = WidgetExt::screen(&win).and_then(|s| s.rgba_visual()) {
            win.set_visual(Some(&v));
        }
        win.style_context().add_class("macnotify");

        let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
        card.style_context().add_class("card");
        card.set_size_request(WIDTH, -1);
        card.set_margin_start(PAD);
        card.set_margin_end(PAD);
        card.set_margin_top(PAD);
        card.set_margin_bottom(PAD);
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        card.pack_start(&row, false, false, 0);

        let icon = match &spec.icon {
            IconSpec::Picture(pb) => picture(pb, 40, 9.0),
            IconSpec::Tile(name, colour) => tile(name, colour, 40),
        };
        icon.set_valign(gtk::Align::Center);
        row.pack_start(&icon, false, false, 0);

        let text = gtk::Box::new(gtk::Orientation::Vertical, 1);
        text.set_valign(gtk::Align::Center);
        row.pack_start(&text, true, true, 0);
        let head = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        head.pack_start(&label(&spec.title, "title", 1, false, 1), true, true, 0);
        let now = label("now", "dim", 1, false, 3);
        now.set_ellipsize(pango::EllipsizeMode::None);
        head.pack_end(&now, false, false, 0);
        text.pack_start(&head, false, false, 0);

        let low = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let words = gtk::Box::new(gtk::Orientation::Vertical, 1);
        if let Some(src) = spec.source.as_ref().filter(|s| !s.is_empty()) {
            words.pack_start(&label(src, "dim", 1, false, 1), false, false, 0);
        }
        if !spec.body.is_empty() {
            words.pack_start(&label(&spec.body, "body", 3, true, 1), false, false, 0);
        }
        if let Some(v) = spec.value {
            let bar = gtk::ProgressBar::new();
            bar.set_fraction(v.clamp(0.0, 100.0) / 100.0);
            bar.set_margin_top(6);
            words.pack_start(&bar, false, false, 0);
        }
        low.pack_start(&words, true, true, 0);
        if let Some(thumb) = &spec.thumb {
            let t = picture(thumb, 38, if spec.round { 19.0 } else { 8.0 });
            t.set_valign(gtk::Align::Center);
            low.pack_end(&t, false, false, 0);
        }
        text.pack_start(&low, false, false, 0);

        let mut targets: Vec<gtk::Button> = Vec::new();
        let weak_m = Rc::downgrade(m);
        let buttons_box = (!spec.buttons.is_empty()).then(|| {
            let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            buttons.set_homogeneous(true);
            for (key, title) in &spec.buttons {
                let b = gtk::Button::with_label(title);
                b.style_context().add_class("pill");
                let (wm, key) = (weak_m.clone(), key.clone());
                b.connect_clicked(move |_| {
                    if let Some(m) = wm.upgrade() {
                        m.invoke(id, &key);
                    }
                });
                buttons.pack_start(&b, true, true, 0);
                targets.push(b);
            }
            card.pack_start(&buttons, false, false, 0);
            buttons
        });
        let _ = buttons_box;

        let overlay = gtk::Overlay::new();
        overlay.add(&card);
        let close = gtk::Button::with_label("×");
        close.style_context().add_class("close");
        close.set_halign(gtk::Align::Start);
        close.set_valign(gtk::Align::Start);
        close.set_margin_start(PAD - 8);
        close.set_margin_top(PAD - 8);
        close.set_no_show_all(true);
        if let Some(child) = close.child() {
            child.show();
        }
        let wm = weak_m.clone();
        close.connect_clicked(move |_| {
            if let Some(m) = wm.upgrade() {
                m.close(id, 2);
            }
        });
        overlay.add_overlay(&close);

        let events = gtk::EventBox::new();
        events.set_visible_window(false);
        events.add(&overlay);
        events.add_events(gdk::EventMask::ENTER_NOTIFY_MASK | gdk::EventMask::LEAVE_NOTIFY_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK);
        win.add(&events);

        let width = WIDTH + 2 * PAD;
        events.show_all();
        let height = events.preferred_height_for_width(width).1;
        win.set_default_size(width, height);
        win.set_size_request(width, height);

        let banner = Rc::new(Banner {
            id,
            spec,
            win: win.clone(),
            close: close.clone(),
            timer: RefCell::new(None),
            leaving: Cell::new(false),
            x: Cell::new(None),
            y: Cell::new(None),
            opacity: Cell::new(0.0),
            width,
            height: Cell::new(height),
        });

        let hover = |b: &Rc<Banner>, inside: bool| {
            let wb = Rc::downgrade(b);
            move |_: &gtk::Widget, ev: &gdk::EventCrossing| {
                if let Some(b) = wb.upgrade() {
                    b.on_hover(ev, inside);
                }
                Propagation::Proceed
            }
        };
        let (enter, leave) = (hover(&banner, true), hover(&banner, false));
        events.connect_enter_notify_event(move |w, ev| enter(w.upcast_ref(), ev));
        events.connect_leave_notify_event(move |w, ev| leave(w.upcast_ref(), ev));
        let wb = Rc::downgrade(&banner);
        let wm = weak_m.clone();
        events.connect_button_release_event(move |_, ev| match (wb.upgrade(), wm.upgrade()) {
            (Some(b), Some(m)) if b.on_click(&m, ev) => Propagation::Stop,
            _ => Propagation::Proceed,
        });
        // the buttons have their own pointer areas: the pointer can leave the banner from one
        targets.insert(0, close);
        for b in targets {
            let (enter, leave) = (hover(&banner, true), hover(&banner, false));
            b.connect_enter_notify_event(move |w, ev| enter(w.upcast_ref(), ev));
            b.connect_leave_notify_event(move |w, ev| leave(w.upcast_ref(), ev));
        }
        // clicks on the transparent shadow area go to whatever is underneath
        let wb = Rc::downgrade(&banner);
        win.connect_size_allocate(move |win, alloc| {
            if let Some(b) = wb.upgrade() {
                b.height.set(alloc.height());
            }
            let region = cairo::Region::create_rectangle(&cairo::RectangleInt::new(
                PAD - 8, PAD - 8, alloc.width() - 2 * PAD + 8, alloc.height() - 2 * PAD + 8,
            ));
            win.input_shape_combine_region(Some(&region));
        });
        banner
    }

    fn on_hover(self: &Rc<Self>, ev: &gdk::EventCrossing, inside: bool) {
        if ev.detail() == gdk::NotifyType::Inferior {
            return;
        }
        if !inside {
            // moving onto the cross or a button also counts as "leaving": ignore that,
            // or the cross vanishes from under the pointer
            let (x, y) = self.spot(ev.root());
            let (w, h) = (self.width as f64, self.height.get() as f64);
            let p = PAD as f64;
            if p - 8.0 < x && x < w - p - 1.0 && p - 8.0 < y && y < h - p - 1.0 {
                return;
            }
        }
        self.close.set_visible(inside);
        if inside {
            self.disarm();
        } else {
            self.arm();
        }
    }

    /// Where the pointer is inside the banner's window.
    fn spot(&self, root: (f64, f64)) -> (f64, f64) {
        let (ox, oy) = self.win.window().map(|w| {
            let (_, x, y) = w.origin();
            (x, y)
        }).unwrap_or((0, 0));
        (root.0 - ox as f64, root.1 - oy as f64)
    }

    /// True on the corner cross or just beside it (it is a small target).
    fn near_cross(&self, root: (f64, f64)) -> bool {
        let (x, y) = self.spot(root);
        let reach = (PAD - 8 + 22 + 10) as f64; // its margin, its size, and some slack
        x <= reach && y <= reach
    }

    fn on_click(&self, m: &Rc<Manager>, ev: &gdk::EventButton) -> bool {
        // clicks on the cross and the action buttons also arrive here: leave those to the button
        let mut e: gdk::Event = (**ev).clone();
        if gtk::event_widget(&mut e).is_some_and(|w| w.is::<gtk::Button>()) {
            return false;
        }
        if self.leaving.get() {
            return true;
        }
        if ev.button() == 1 && self.spec.has_action("default") && !self.near_cross(ev.root()) {
            m.invoke(self.id, "default");
        } else {
            m.close(self.id, 2);
        }
        true
    }

    fn disarm(&self) {
        if let Some(t) = self.timer.borrow_mut().take() {
            t.remove();
        }
    }

    fn arm(self: &Rc<Self>) {
        self.disarm();
        if self.spec.seconds != 0.0 && !self.leaving.get() {
            let wb = Rc::downgrade(self);
            let ms = (self.spec.seconds * 1000.0) as u64;
            *self.timer.borrow_mut() = Some(glib::timeout_add_local_once(Duration::from_millis(ms), move || {
                if let Some(b) = wb.upgrade() {
                    *b.timer.borrow_mut() = None;
                    if let Some(m) = MANAGER.with(|m| m.borrow().upgrade()) {
                        m.close(b.id, 1);
                    }
                }
            }));
        }
    }
}

thread_local! {
    /// The one manager of this process (banners reach it when they time out).
    static MANAGER: RefCell<Weak<Manager>> = const { RefCell::new(Weak::new()) };
}

// ---------------------------------------------------------------- manager

pub struct Manager {
    banners: RefCell<Vec<Rc<Banner>>>, // newest first
    leaving: RefCell<Vec<Rc<Banner>>>,
    next_id: Cell<u32>,
    tags: RefCell<HashMap<String, u32>>,
    tick: RefCell<Option<SourceId>>,
    bus: gio::DBusConnection,
    link: Option<island::Link>,
    island: RefCell<Option<Rc<island::Island>>>, // the island in this same process (cc-tray)
    css: gtk::CssProvider,
    events: RefCell<Option<Rc<events::Events>>>,
    me: Weak<Manager>,
}

/// Any number in a hint (apps send int, uint, byte or double).
fn number(v: &Variant) -> Option<f64> {
    v.get::<i32>().map(f64::from)
        .or_else(|| v.get::<u32>().map(f64::from))
        .or_else(|| v.get::<u8>().map(f64::from))
        .or_else(|| v.get::<i64>().map(|x| x as f64))
        .or_else(|| v.get::<u64>().map(|x| x as f64))
        .or_else(|| v.get::<i16>().map(f64::from))
        .or_else(|| v.get::<u16>().map(f64::from))
        .or_else(|| v.get::<f64>())
}

/// Python truthiness of a hint value.
fn truthy(v: &Variant) -> bool {
    if let Some(b) = v.get::<bool>() {
        return b;
    }
    if let Some(n) = number(v) {
        return n != 0.0;
    }
    if let Some(s) = v.str() {
        return !s.is_empty();
    }
    v.n_children() > 0
}

impl Manager {
    fn new() -> Option<Rc<Manager>> {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
        let css = gtk::CssProvider::new();
        if let Some(screen) = gdk::Screen::default() {
            gtk::StyleContext::add_provider_for_screen(&screen, &css, gtk::STYLE_PROVIDER_PRIORITY_USER + 10);
        }
        let m = Rc::new_cyclic(|me| Manager {
            banners: RefCell::default(),
            leaving: RefCell::default(),
            next_id: Cell::new(1),
            tags: RefCell::default(),
            tick: RefCell::new(None),
            bus,
            link: island_link(),
            island: RefCell::new(None),
            css,
            events: RefCell::new(None),
            me: me.clone(),
        });
        MANAGER.with(|g| *g.borrow_mut() = Rc::downgrade(&m));
        if let Some(settings) = gtk::Settings::default() {
            let w = Rc::downgrade(&m);
            settings.connect_gtk_theme_name_notify(move |_| {
                if let Some(m) = w.upgrade() {
                    m.restyle()
                }
            });
        }
        m.restyle();
        Some(m)
    }

    /// The island runs in this process: messages and levels go there directly.
    pub fn set_island(&self, island: Rc<island::Island>) {
        *self.island.borrow_mut() = Some(island);
    }

    fn restyle(&self) {
        let dark = gtk::Settings::default()
            .and_then(|s| s.gtk_theme_name())
            .is_some_and(|n| n.to_lowercase().contains("dark"));
        let _ = self.css.load_from_data(css(dark).as_bytes());
    }

    fn island_level(&self, kind: &str, value: f64, icon: Option<&str>) -> Option<bool> {
        if let Some(i) = self.island.borrow().as_ref() {
            return Some(i.level(kind, value, icon));
        }
        self.link.as_ref().map(|l| l.level(kind, value, icon))
    }

    fn island_announce(&self, icon: &str, colour: &str, title: &str, body: &str) -> Option<bool> {
        if let Some(i) = self.island.borrow().as_ref() {
            return Some(i.announce(icon, colour, title, body));
        }
        self.link.as_ref().map(|l| l.announce(icon, colour, title, body))
    }

    fn do_not_disturb(&self) -> bool {
        self.bus
            .call_sync(Some("org.xfce.Xfconf"), "/org/xfce/Xfconf", "org.xfce.Xfconf", "GetProperty",
                Some(&("xfce4-notifyd", "/do-not-disturb").to_variant()), None,
                gio::DBusCallFlags::NONE, 500, gio::Cancellable::NONE)
            .ok()
            .and_then(|r| r.child_value(0).as_variant())
            .is_some_and(|v| truthy(&v))
    }

    fn new_id(&self) -> u32 {
        self.next_id.set(self.next_id.get() + 1);
        self.next_id.get()
    }

    fn signal(&self, name: &str, args: Variant) {
        let _ = self.bus.emit_signal(None, PATH, BUS_NAME, name, Some(&args));
    }

    fn invoke(&self, id: u32, key: &str) {
        self.signal("ActionInvoked", (id, key).to_variant());
        self.close(id, 2);
    }

    fn find(&self, id: u32) -> Option<Rc<Banner>> {
        self.banners.borrow().iter().find(|b| b.id == id).cloned()
    }

    fn show(&self, spec: Spec, nid: u32, tag: Option<&str>) -> u32 {
        let me = self.me.upgrade().expect("manager");
        let mut nid = nid;
        if let Some(tag) = tag {
            nid = self.tags.borrow().get(tag).copied().unwrap_or(nid);
        }
        let old = if nid != 0 { self.find(nid) } else { None };
        if nid == 0 {
            nid = self.new_id();
        }
        if let Some(tag) = tag {
            self.tags.borrow_mut().insert(tag.to_string(), nid);
        }
        if self.do_not_disturb() && !spec.critical {
            if let Some(old) = old {
                self.drop_banner(&old);
            }
            let w = self.me.clone();
            glib::idle_add_local_once(move || {
                if let Some(m) = w.upgrade() {
                    m.signal("NotificationClosed", (nid, 1u32).to_variant());
                }
            });
            return nid;
        }
        let banner = Banner::new(&me, nid, spec);
        if let Some(old) = old {
            // update in place
            banner.x.set(old.x.get());
            banner.y.set(old.y.get());
            banner.opacity.set(old.opacity.get());
            old.disarm();
            unsafe { old.win.destroy() };
            let mut bs = self.banners.borrow_mut();
            if let Some(i) = bs.iter().position(|b| Rc::ptr_eq(b, &old)) {
                bs[i] = banner.clone();
            }
        } else {
            self.banners.borrow_mut().insert(0, banner.clone());
        }
        while self.banners.borrow().len() > MAX_CARDS {
            // prefer dropping the oldest banner that would time out anyway
            let extra = {
                let bs = self.banners.borrow();
                bs[1..].iter().rev().find(|b| b.spec.seconds != 0.0).cloned().unwrap_or_else(|| bs[bs.len() - 1].clone())
            };
            self.close(extra.id, 1);
        }
        self.place();
        banner.win.set_opacity(banner.opacity.get());
        banner.win.move_(banner.x.get().unwrap_or(0.0) as i32, banner.y.get().unwrap_or(0.0) as i32);
        banner.win.show();
        banner.arm();
        self.animate();
        nid
    }

    pub(crate) fn close(&self, id: u32, reason: u32) {
        if let Some(b) = self.find(id) {
            self.drop_banner(&b);
            self.signal("NotificationClosed", (id, reason).to_variant());
        }
    }

    fn drop_banner(&self, b: &Rc<Banner>) {
        b.disarm();
        b.leaving.set(true);
        self.banners.borrow_mut().retain(|x| !Rc::ptr_eq(x, b));
        self.leaving.borrow_mut().push(b.clone());
        self.animate();
    }

    fn targets(&self) -> Vec<(Rc<Banner>, i32, i32)> {
        let Some(display) = gdk::Display::default() else { return vec![] };
        let Some(monitor) = display.primary_monitor().or_else(|| display.monitor(0)) else { return vec![] };
        let (geo, work) = (monitor.geometry(), monitor.workarea());
        let x = geo.x() + geo.width() - WIDTH - PAD - EDGE;
        let mut y = work.y().max(geo.y()) + EDGE - PAD; // follows the top bar when it shows
        let mut out = Vec::new();
        for b in self.banners.borrow().iter() {
            out.push((b.clone(), x, y));
            y += b.height.get() - 2 * PAD + GAP;
        }
        out
    }

    fn place(&self) {
        for (b, x, y) in self.targets() {
            if b.x.get().is_none() {
                b.x.set(Some((x + 80) as f64));
                b.y.set(Some(y as f64));
            }
        }
    }

    fn animate(&self) {
        if let Some(t) = self.tick.borrow_mut().take() {
            t.remove();
        }
        let w = self.me.clone();
        *self.tick.borrow_mut() = Some(glib::timeout_add_local(Duration::from_millis(16), move || {
            match w.upgrade() {
                Some(m) => m.step(),
                None => ControlFlow::Break,
            }
        }));
    }

    fn step(&self) -> ControlFlow {
        let mut moving = false;
        for (b, x, y) in self.targets() {
            let (bx, by, bo) = (b.x.get().unwrap_or(x as f64), b.y.get().unwrap_or(y as f64), b.opacity.get());
            let (xf, yf) = (x as f64, y as f64);
            let mut nx = bx + (xf - bx) * 0.3;
            let mut ny = by + (yf - by) * 0.3;
            let op = (bo + 0.14).min(1.0);
            if (nx - xf).abs() < 1.0 {
                nx = xf;
            }
            if (ny - yf).abs() < 1.0 {
                ny = yf;
            }
            if (nx, ny, op) != (bx, by, bo) {
                moving = true;
                b.x.set(Some(nx));
                b.y.set(Some(ny));
                b.opacity.set(op);
                b.win.move_(nx.round_ties_even() as i32, ny.round_ties_even() as i32);
                b.win.set_opacity(op);
            }
        }
        let leaving: Vec<Rc<Banner>> = self.leaving.borrow().clone();
        for b in leaving {
            moving = true;
            b.opacity.set(b.opacity.get() - 0.13);
            b.x.set(Some(b.x.get().unwrap_or(0.0) + 22.0));
            if b.opacity.get() <= 0.0 {
                unsafe { b.win.destroy() };
                self.leaving.borrow_mut().retain(|x| !Rc::ptr_eq(x, &b));
            } else {
                b.win.move_(b.x.get().unwrap_or(0.0).round_ties_even() as i32,
                    b.y.get().unwrap_or(0.0).round_ties_even() as i32);
                b.win.set_opacity(b.opacity.get());
            }
        }
        if moving {
            return ControlFlow::Continue;
        }
        // Settled: only watch for the top bar showing/hiding while banners are up.
        let next = if self.banners.borrow().is_empty() {
            None
        } else {
            let w = self.me.clone();
            Some(glib::timeout_add_local(Duration::from_millis(120), move || match w.upgrade() {
                Some(m) => m.watch(),
                None => ControlFlow::Break,
            }))
        };
        *self.tick.borrow_mut() = next;
        ControlFlow::Break
    }

    fn watch(&self) -> ControlFlow {
        let off = self.targets().iter().any(|(b, x, y)| {
            (b.x.get().unwrap_or(0.0).round_ties_even() as i32, b.y.get().unwrap_or(0.0).round_ties_even() as i32) != (*x, *y)
        });
        if off {
            let w = self.me.clone();
            *self.tick.borrow_mut() = Some(glib::timeout_add_local(Duration::from_millis(16), move || {
                match w.upgrade() {
                    Some(m) => m.step(),
                    None => ControlFlow::Break,
                }
            }));
            return ControlFlow::Break;
        }
        if self.banners.borrow().is_empty() {
            *self.tick.borrow_mut() = None;
            return ControlFlow::Break;
        }
        ControlFlow::Continue
    }

    // -- requests from apps ------------------------------------------------

    #[allow(clippy::too_many_arguments)]
    fn from_app(&self, app: &str, replaces: u32, app_icon: &str, summary: &str, body: &str,
                actions: &[String], hints: &Variant, expire: i32) -> u32 {
        let hint = |k: &str| crate::island::lookup_value(hints, k);
        let hint_str = |k: &str| hint(k).and_then(|v| v.str().map(String::from)).unwrap_or_default();
        // actions come in pairs: key, label (a later pair with the same key wins)
        let mut acts: Vec<(String, String)> = Vec::new();
        for pair in actions.chunks(2) {
            if pair.len() < 2 {
                break;
            }
            match acts.iter_mut().find(|(k, _)| *k == pair[0]) {
                Some(slot) => slot.1 = pair[1].clone(),
                None => acts.push((pair[0].clone(), pair[1].clone())),
            }
        }
        let entry = hint_str("desktop-entry");
        let urgency = hint("urgency").and_then(|v| number(&v)).unwrap_or(1.0);
        let critical = urgency == 2.0;
        let mut image = ["image-data", "image_data", "icon_data"]
            .iter()
            .filter_map(|k| hint(k))
            .find(truthy)
            .and_then(|d| hint_pixbuf(&d));
        if image.is_none() {
            let p = ["image-path", "image_path"].iter().map(|k| hint_str(k)).find(|s| !s.is_empty()).unwrap_or_default();
            image = load_pixbuf(&p);
        }
        let who = format!("{entry} {app}").to_lowercase();
        let browser = who.contains("brave") || who.contains("chrom");
        let mut body = body.to_string();
        let mut source = None;
        let mut round_thumb = false;
        let mut own = None;
        if browser {
            let (host, rest) = split_origin(&body);
            body = rest;
            acts.retain(|(k, _)| k != "settings");
            match host {
                Some(h) if TEAMS_HOSTS.contains(&h.split(':').next().unwrap_or("")) => {
                    own = load_pixbuf(&paths::home().join(TEAMS_ICON).to_string_lossy());
                    round_thumb = true;
                }
                h => source = h,
            }
        }
        if own.is_none() {
            own = if browser { None } else { load_pixbuf(app_icon) };
            own = own.or_else(|| app_pixbuf(&entry, app));
        }
        if own.is_none() && image.is_some() {
            own = image.take();
        }
        let symbolic = app_icon.ends_with("-symbolic").then(|| app_icon.to_string());
        let icon = match (&own, &symbolic) {
            (Some(pb), None) => IconSpec::Picture(pb.clone()),
            _ => IconSpec::Tile(symbolic.clone().unwrap_or_else(|| "preferences-system-notifications-symbolic".into()), BLUE.into()),
        };
        let seconds = if expire == 0 || critical {
            0.0
        } else if expire < 0 {
            DEFAULT_SECONDS
        } else {
            let s = expire as f64 / 1000.0;
            if browser { s.min(MAX_BROWSER_SECONDS) } else { s }
        };
        if browser {
            // no message text here: just enough to see what a site offers (reply, answer...)
            let keys: Vec<String> = actions.iter().step_by(2).map(|k| format!("'{k}'")).collect();
            log(&format!("web notification: teams={} actions=[{}] expire={} urgency={}",
                if round_thumb { "True" } else { "False" }, keys.join(", "), expire, urgency as i64));
        }
        let suppress = hint("suppress-sound").is_some_and(|v| truthy(&v));
        if round_thumb && !suppress && (critical || !self.do_not_disturb()) {
            thread_local! {
                static CALL: regex::Regex = regex::Regex::new(r"(?i)\bcall(ing|s)?\b").unwrap();
            }
            let call = CALL.with(|re| re.is_match(&format!("{summary} {body}"))) && expire == 0;
            play(if call { "phone-incoming-call" } else { "message-new-instant" });
        }
        let value = hint("value").and_then(|v| number(&v));
        let tag = hint("x-canonical-private-synchronous").and_then(|v| v.str().map(String::from)).filter(|s| !s.is_empty());
        if let Some(v) = value.filter(|_| acts.is_empty()) {
            // a level popup (brightness keys from the power manager, ...): one bar in the island
            let what = format!("{app_icon} {app} {summary}").to_lowercase();
            let kind = if what.contains("bright") {
                "brightness"
            } else if what.contains("volume") || what.contains("audio") {
                "volume"
            } else {
                "level"
            };
            let name = if app_icon.ends_with("-symbolic") {
                Some(app_icon.to_string())
            } else if kind == "brightness" {
                Some("display-brightness-symbolic".to_string())
            } else if !app_icon.is_empty() {
                Some(format!("{app_icon}-symbolic"))
            } else {
                None
            };
            let name = if kind != "volume" { name } else { None };
            if self.island_level(kind, v, name.as_deref()) == Some(true) {
                return if replaces != 0 { replaces } else { self.new_id() };
            }
        }
        let buttons: Vec<(String, String)> = acts.iter()
            .filter(|(k, v)| k != "default" && !v.is_empty()).take(3).cloned().collect();
        let spec = Spec {
            title: if summary.is_empty() { app.to_string() } else { summary.to_string() },
            body: markup(&body),
            source,
            icon,
            thumb: image,
            round: round_thumb,
            actions: acts,
            critical,
            seconds,
            value,
            buttons,
        };
        let tag = tag.map(|t| format!("sync:{t}"));
        self.show(spec, replaces, tag.as_deref())
    }

    /// Bluetooth, charger, battery and Wi-Fi messages (tag: "power", "wifi", "bt:PATH",
    /// "lowbattery", "low:PATH").
    pub(crate) fn event(&self, tag: &str, icon: &str, colour: &str, title: &str, body: &str, critical: bool) {
        if !critical && (tag == "power" || tag == "wifi" || tag.starts_with("bt:"))
            && (self.island.borrow().is_some() || self.link.is_some())
            && !self.do_not_disturb()
            && self.island_announce(icon, colour, title, body) == Some(true)
        {
            return;
        }
        let spec = Spec {
            title: title.into(),
            body: glib::markup_escape_text(body).to_string(),
            source: None,
            icon: IconSpec::Tile(icon.into(), colour.into()),
            thumb: None,
            round: false,
            actions: vec![],
            critical,
            seconds: if critical { 0.0 } else { DEFAULT_SECONDS },
            value: None,
            buttons: vec![],
        };
        self.show(spec, 0, Some(tag));
    }

    pub(crate) fn tag_id(&self, tag: &str) -> Option<u32> {
        self.tags.borrow().get(tag).copied()
    }

    fn method(&self, name: &str, params: &Variant, inv: gio::DBusMethodInvocation) {
        match name {
            "Notify" => {
                let app = params.child_value(0).str().unwrap_or_default().to_string();
                let replaces = params.child_value(1).get::<u32>().unwrap_or(0);
                let icon = params.child_value(2).str().unwrap_or_default().to_string();
                let summary = params.child_value(3).str().unwrap_or_default().to_string();
                let body = params.child_value(4).str().unwrap_or_default().to_string();
                let actions = params.child_value(5).get::<Vec<String>>().unwrap_or_default();
                let hints = params.child_value(6);
                let expire = params.child_value(7).get::<i32>().unwrap_or(-1);
                let id = self.from_app(&app, replaces, &icon, &summary, &body, &actions, &hints, expire);
                inv.return_value(Some(&(id,).to_variant()));
            }
            "CloseNotification" => {
                self.close(params.child_value(0).get::<u32>().unwrap_or(0), 3);
                inv.return_value(None);
            }
            "GetCapabilities" => {
                let caps = vec!["actions", "body", "body-hyperlinks", "body-markup", "icon-static"];
                inv.return_value(Some(&(caps,).to_variant()));
            }
            "GetServerInformation" => {
                inv.return_value(Some(&(SERVER, "local", "1.0", "1.2").to_variant()));
            }
            _ => inv.return_dbus_error("local.MacNotify.Error", &format!("unknown method {name}")),
        }
    }
}

/// The top-bar island in another process, or None when it is not installed.
fn island_link() -> Option<island::Link> {
    island::Link::new()
}

// ---------------------------------------------------------------- the service

fn dbus_u(bus: &gio::DBusConnection, method: &str, args: Variant) -> Option<u32> {
    bus.call_sync(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus", method,
        Some(&args), Some(VariantTy::new("(u)").unwrap()), gio::DBusCallFlags::NONE, 3000, gio::Cancellable::NONE)
        .ok()
        .and_then(|r| r.child_value(0).get::<u32>())
}

fn take_name(bus: &gio::DBusConnection) -> bool {
    // 4: do not queue; 1: we have it now, 4: we had it already
    matches!(dbus_u(bus, "RequestName", (BUS_NAME, 4u32).to_variant()), Some(1) | Some(4))
}

fn owner_pid(bus: &gio::DBusConnection) -> Option<u32> {
    dbus_u(bus, "GetConnectionUnixProcessID", (BUS_NAME,).to_variant())
}

fn is_stock(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe"))
        .ok()
        .and_then(|p| p.file_name().map(|n| n == "xfce4-notifyd"))
        .unwrap_or(false)
}

/// Push the stock Xfce daemon aside (never anyone else) and take the name.
fn push_aside_stock(bus: &gio::DBusConnection, pid: u32) -> bool {
    unsafe { libc::kill(pid as i32, libc::SIGTERM) };
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        if take_name(bus) {
            return true;
        }
    }
    false
}

fn register(m: &Rc<Manager>) -> Option<gio::RegistrationId> {
    let node = gio::DBusNodeInfo::for_xml(XML).ok()?;
    let iface = node.lookup_interface(BUS_NAME)?;
    // D-Bus calls arrive on the main thread, where MANAGER is (the closure must be Send)
    m.bus
        .register_object(PATH, &iface,
            move |_, _, _, _, name, params, inv| {
                match MANAGER.with(|m| m.borrow().upgrade()) {
                    Some(m) => m.method(name, &params, inv),
                    None => inv.return_dbus_error("local.MacNotify.Error", "not running"),
                }
            },
            |_, _, _, _, _| ().to_variant(),
            |_, _, _, _, _, _| false)
        .ok()
}

/// Hosted in cc-tray: only when the macOS-style banners are switched on (mac-notify-undo
/// removes the systemd override) and nobody else serves notifications yet, except the stock
/// Xfce daemon, which it replaces. If cc-tray ever ends, the next notification starts the
/// service again (mac-notify on its own).
pub fn host() -> Option<Rc<Manager>> {
    let conf = paths::home().join(".config/systemd/user/xfce4-notifyd.service.d/mac-notify.conf");
    if !conf.exists() {
        return None;
    }
    let m = Manager::new()?;
    let reg = register(&m)?;
    let mut got = take_name(&m.bus);
    if !got {
        if let Some(pid) = owner_pid(&m.bus).filter(|p| is_stock(*p)) {
            got = push_aside_stock(&m.bus, pid);
        }
    }
    if !got {
        // a separate mac-notify (or another daemon) has it
        let _ = m.bus.unregister_object(reg);
        return None;
    }
    *m.events.borrow_mut() = events::Events::new(&m);
    log("ready (inside cc-tray)");
    Some(m)
}

/// On its own: the user's notification service. Returns the exit status.
pub fn run_standalone() -> i32 {
    glib::set_prgname(Some("mac-notify"));
    if gtk::init().is_err() {
        log("cannot open the display");
        return 1;
    }
    let Some(m) = Manager::new() else { return 1 };
    if register(&m).is_none() {
        log("could not offer the notification service");
        return 1;
    }
    if !take_name(&m.bus) {
        // Someone else holds it. Only ever push aside the stock Xfce daemon.
        let pid = owner_pid(&m.bus).unwrap_or(0);
        if !is_stock(pid) {
            log(&format!("notification service already running (pid {pid})"));
            return 0;
        }
        if !push_aside_stock(&m.bus, pid) {
            log("could not take over from xfce4-notifyd");
            return 1;
        }
    }
    *m.events.borrow_mut() = events::Events::new(&m);
    let _ = std::fs::write(paths::runtime_dir().join("mac-notify.pid"), std::process::id().to_string());
    for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        glib::unix_signal_add_local(sig, || {
            gtk::main_quit();
            ControlFlow::Break
        });
    }
    log("ready");
    gtk::main();
    0
}
