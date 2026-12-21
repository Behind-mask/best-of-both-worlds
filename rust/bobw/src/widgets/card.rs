//! The glass card every widget sits on, the frosted wallpaper behind it, and the check for
//! windows covering it.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gdk::gdk_pixbuf::{InterpType, Pixbuf};
use gdk::prelude::*;
use gtk::cairo;
use gtk::prelude::*;
use serde_json::{json, Value};

use super::{app, cache_dir, rounded, Kind, MARGIN, RADIUS, TOP_BAR};
use crate::gestures::wnck;

// ---------------------------------------------------------------- frosted wallpaper

/// A blurred copy of each monitor's wallpaper, so a card can look like frosted glass over
/// the part of the wallpaper it covers (Xfce's compositor cannot blur by itself).
pub struct Backdrop {
    /// connector -> ((path, width, height), the picture and its serial number)
    cache: RefCell<HashMap<String, ((String, i32, i32), Option<(Pixbuf, u64)>)>>,
    serial: Cell<u64>,
}

fn xfconf_get(channel: &str, prop: &str) -> String {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return String::new() };
    bus.call_sync(Some("org.xfce.Xfconf"), "/org/xfce/Xfconf", "org.xfce.Xfconf", "GetProperty",
        Some(&(channel, prop).to_variant()), Some(glib::VariantTy::new("(v)").unwrap()),
        gio::DBusCallFlags::NONE, -1, gio::Cancellable::NONE)
        .ok()
        .and_then(|v| v.child_value(0).as_variant())
        .map(|v| match v.str() {
            Some(s) => s.trim().to_string(),
            None => v.print(false).trim().to_string(),
        })
        .unwrap_or_default()
}

impl Backdrop {
    pub fn new() -> Rc<Backdrop> {
        let me = Rc::new(Backdrop { cache: RefCell::default(), serial: Cell::new(0) });
        if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            bus.signal_subscribe(None, Some("org.xfce.Xfconf"), Some("PropertyChanged"), Some("/org/xfce/Xfconf"),
                Some("xfce4-desktop"), gio::DBusSignalFlags::NONE, |_, _, _, _, _, params| {
                    let prop = params.try_child_value(1).and_then(|v| v.str().map(String::from)).unwrap_or_default();
                    if prop.ends_with("last-image") || prop.ends_with("image-style") {
                        if let Some(b) = app().backdrop.get() {
                            b.clear();
                        }
                        glib::timeout_add_local_once(Duration::from_millis(400), || {
                            for (_, w) in app().windows.borrow().iter() {
                                w.win.queue_draw();
                            }
                        });
                    }
                });
        }
        me
    }

    pub fn clear(&self) {
        self.cache.borrow_mut().clear();
    }

    fn wallpaper(connector: &str) -> String {
        for mon in [format!("monitor{connector}"), "monitor0".to_string()] {
            let path = xfconf_get("xfce4-desktop", &format!("/backdrop/screen0/{mon}/workspace0/last-image"));
            if !path.is_empty() && std::path::Path::new(&path).exists() {
                return path;
            }
        }
        String::new()
    }

    /// (picture, its serial number, x, y) of the blurred wallpaper of a monitor, or None.
    pub fn get(&self, monitor: &gdk::Monitor) -> Option<(Pixbuf, u64, i32, i32)> {
        let geo = monitor.geometry();
        let conn = monitor.model().map(|m| m.to_string()).filter(|m| !m.is_empty()).unwrap_or_else(|| "0".into());
        if let Some(((_, w, h), pix)) = self.cache.borrow().get(&conn) {
            if (*w, *h) == (geo.width(), geo.height()) {
                return pix.as_ref().map(|(p, n)| (p.clone(), *n, geo.x(), geo.y()));
            }
        }
        let path = Self::wallpaper(&conn);
        let mut pix = None;
        if !path.is_empty() {
            match blur(&path, geo.width(), geo.height()) {
                Ok(p) => {
                    self.serial.set(self.serial.get() + 1);
                    pix = Some((p, self.serial.get()));
                }
                Err(e) => eprintln!("desktop-widgets: no frosted backdrop: {e}"),
            }
        }
        self.cache.borrow_mut().insert(conn, ((path, geo.width(), geo.height()), pix.clone()));
        pix.map(|(p, n)| (p, n, geo.x(), geo.y()))
    }
}

fn pixels(pb: &Pixbuf) -> Vec<[f32; 3]> {
    let (w, h) = (pb.width() as usize, pb.height() as usize);
    let (stride, ch) = (pb.rowstride() as usize, pb.n_channels() as usize);
    let bytes = pb.read_pixel_bytes();
    (0..w * h)
        .map(|i| {
            let o = (i / w) * stride + (i % w) * ch;
            [bytes[o] as f32, bytes[o + 1] as f32, bytes[o + 2] as f32]
        })
        .collect()
}

/// The wallpaper made small, blurred and more colourful (macOS vibrancy), then brought back
/// to full size: frost-<key>.png in the cache, made once per picture and size.
fn blur(path: &str, w: i32, h: i32) -> Result<Pixbuf, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    use std::os::unix::fs::MetadataExt;
    let mtime = meta.mtime() as f64 + meta.mtime_nsec() as f64 * 1e-9;
    let key = super::sha1(&format!("{path}{}{w}x{h}", crate::pyjson::float(mtime)))
        .map(|g| g.to_string())
        .unwrap_or_default();
    let dir = cache_dir();
    let out = dir.join(format!("frost-{key}.png"));
    if !out.exists() {
        // blur small: fast. Cut to the screen's shape, as ImageOps.fit.
        let (sw, sh) = ((w / 4).max(1), (h / 4).max(1));
        let (_, iw, ih) = Pixbuf::file_info(path).ok_or("not a picture")?;
        let s = (2.0 * sw as f64 / iw as f64).max(2.0 * sh as f64 / ih as f64).min(1.0);
        let (tw, th) = (((iw as f64 * s).ceil() as i32).max(1), ((ih as f64 * s).ceil() as i32).max(1));
        let big = Pixbuf::from_file_at_scale(path, tw, th, false).map_err(|e| e.to_string())?;
        let (bw, bh) = (big.width() as f64, big.height() as f64);
        let (cw, ch) = if bw / bh > sw as f64 / sh as f64 { (bh * sw as f64 / sh as f64, bh) } else { (bw, bw * sh as f64 / sw as f64) };
        let crop = big.new_subpixbuf(((bw - cw) / 2.0) as i32, ((bh - ch) / 2.0) as i32,
            (cw as i32).max(1), (ch as i32).max(1));
        let small = crop.scale_simple(sw, sh, InterpType::Hyper).ok_or("cannot scale")?;
        drop((big, crop));
        let mut px = pixels(&small);
        crate::control_center::media::gaussian_blur(&mut px, sw as usize, sh as usize, 9.0);
        // ImageEnhance.Color(1.5): away from the grey of each pixel
        let mut data = Vec::with_capacity(px.len() * 3);
        for p in &px {
            let l = ((p[0] as u32 * 19595 + p[1] as u32 * 38470 + p[2] as u32 * 7471 + 0x8000) >> 16) as f32;
            for c in p {
                data.push((l + 1.5 * (c - l)).trunc().clamp(0.0, 255.0) as u8);
            }
        }
        let vivid = Pixbuf::from_bytes(&glib::Bytes::from_owned(data), gdk::gdk_pixbuf::Colorspace::Rgb,
            false, 8, sw, sh, sw * 3);
        let full = vivid.scale_simple(w, h, InterpType::Bilinear).ok_or("cannot scale")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("frost-") {
                    let _ = std::fs::remove_file(e.path());
                }
            }
        }
        let tmp = dir.join(format!("frost-{key}.png.tmp"));
        full.savev(&tmp, "png", &[]).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())?;
        drop((small, px, vivid, full));
        unsafe { libc::malloc_trim(0) }; // the decoded photo can be tens of MB
    }
    Pixbuf::from_file(&out).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- is anyone looking?

/// Tells the widgets when windows hide them, so they can stop updating. With a compositor X
/// never reports a window as covered, so this asks Wnck instead: a widget counts as hidden
/// when one window on the current workspace (not minimized) covers all of it. Event-driven,
/// no polling.
pub struct Cover {
    screen: Option<wnck::Screen>,
    pending: Cell<bool>,
}

fn soon() {
    if let Some(c) = app().cover.get() {
        c.soon();
    }
}

impl Cover {
    pub fn new() -> Rc<Cover> {
        let screen = if wnck::available() { wnck::Screen::get_default() } else { None };
        let me = Rc::new(Cover { screen: screen.clone(), pending: Cell::new(false) });
        if let Some(s) = screen {
            s.force_update();
            for sig in ["window-stacking-changed", "active-workspace-changed", "showing-desktop-changed"] {
                s.object().connect_local(sig, false, |_| {
                    soon();
                    None
                });
            }
            let weak = Rc::downgrade(&me);
            s.object().connect_local("window-opened", false, move |args| {
                if let (Some(me), Some(w)) = (weak.upgrade(), args.get(1).and_then(|v| v.get::<glib::Object>().ok())) {
                    me.watch(&wnck::Window::from_object(w));
                }
                None
            });
            for w in s.windows() {
                me.watch(&w);
            }
        }
        me
    }

    fn watch(&self, w: &wnck::Window) {
        for sig in ["geometry-changed", "state-changed"] {
            w.object().connect_local(sig, false, |_| {
                soon();
                None
            });
        }
        self.soon();
    }

    /// Window changes come in bursts (a drag sends dozens): look once per burst.
    pub fn soon(&self) {
        if self.pending.replace(true) {
            return;
        }
        glib::timeout_add_local_once(Duration::from_millis(300), || {
            let a = app();
            if let Some(c) = a.cover.get() {
                c.pending.set(false);
            }
            let cards: Vec<Rc<Card>> = a.windows.borrow().iter().map(|(_, c)| c.clone()).collect();
            for c in cards {
                c.check_cover();
            }
        });
    }

    /// True when some window covers the whole rectangle.
    pub fn hides(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
        let Some(screen) = &self.screen else { return false };
        if screen.showing_desktop() {
            return false;
        }
        let ws = screen.active_workspace();
        for win in screen.windows_stacked() {
            if ![wnck::TYPE_NORMAL, wnck::TYPE_DIALOG].contains(&win.window_type()) {
                continue;
            }
            if win.is_minimized() || ws.as_ref().is_some_and(|ws| !win.is_visible_on_workspace(ws)) {
                continue;
            }
            let (wx, wy, ww, wh) = win.geometry();
            if wx <= x && wy <= y && wx + ww >= x + w && wy + wh >= y + h {
                return true;
            }
        }
        false
    }
}

// ---------------------------------------------------------------- the glass card

type GlassKey = (i32, i32, bool, Option<u64>, Option<(i32, i32)>);
pub type MenuItems = Vec<(String, Rc<dyn Fn()>)>;

pub struct Card {
    pub kind: Kind,
    pub win: gtk::Window,
    pub body: gtk::Box,
    press: Cell<Option<(f64, f64, u32)>>,
    moved: Cell<bool>,
    pub save_id: RefCell<Option<glib::SourceId>>,
    /// the card, painted once into a surface and copied after
    glass: RefCell<Option<(GlassKey, cairo::Surface)>>,
    hidden: Cell<bool>,
    placed: Cell<Option<(i32, i32)>>,
    /// the widget's own menu items
    pub menu: RefCell<Option<Box<dyn Fn() -> MenuItems>>>,
    pub on_visibility: RefCell<Option<Box<dyn Fn(bool)>>>,
    /// the widget inside, kept for as long as the card
    pub inner: RefCell<Option<Rc<dyn Any>>>,
}

impl Card {
    pub fn new(kind: Kind) -> Rc<Card> {
        let a = app();
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        a.adopt(&win);
        win.set_title(&format!("{} widget", kind.label()));
        super::add_class(&win, &["widget", "dw"]);
        if let Some(vis) = WidgetExt::screen(&win).and_then(|s| s.rgba_visual()) {
            win.set_visual(Some(&vis));
        }
        win.set_app_paintable(true);
        win.set_decorated(false);
        win.set_resizable(false);
        win.set_skip_taskbar_hint(true);
        win.set_skip_pager_hint(true);
        win.set_accept_focus(false);
        win.set_type_hint(gdk::WindowTypeHint::Desktop); // stays on the desktop, under windows
        win.stick();
        win.set_keep_below(true);
        win.add_events(gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK);
        let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
        body.set_margin_top(MARGIN + 14);
        body.set_margin_bottom(MARGIN + 14);
        body.set_margin_start(MARGIN + 16);
        body.set_margin_end(MARGIN + 16);
        let (cw, ch) = kind.size();
        body.set_size_request(cw - 32, ch - 28);
        win.add(&body);
        let me = Rc::new(Card {
            kind,
            win: win.clone(),
            body,
            press: Cell::new(None),
            moved: Cell::new(false),
            save_id: RefCell::default(),
            glass: RefCell::default(),
            hidden: Cell::new(false),
            placed: Cell::new(None),
            menu: RefCell::default(),
            on_visibility: RefCell::default(),
            inner: RefCell::default(),
        });
        let w = Rc::downgrade(&me);
        win.connect_draw(move |_, cr| {
            if let Some(me) = w.upgrade() {
                me.on_draw(cr);
            }
            glib::Propagation::Proceed
        });
        let w = Rc::downgrade(&me);
        win.connect_button_press_event(move |_, ev| {
            if let Some(me) = w.upgrade() {
                if ev.button() == 1 && ev.event_type() == gdk::EventType::ButtonPress {
                    let (x, y) = ev.root();
                    me.press.set(Some((x, y, ev.time())));
                    me.moved.set(false);
                } else if ev.button() == 3 {
                    me.popup_menu(ev);
                }
            }
            glib::Propagation::Proceed
        });
        let w = Rc::downgrade(&me);
        win.connect_motion_notify_event(move |win, ev| {
            if let Some(me) = w.upgrade() {
                if let Some((px, py, t)) = me.press.get() {
                    let (x, y) = ev.root();
                    if !me.moved.get() && (x - px).abs() + (y - py).abs() > 6.0 {
                        me.moved.set(true);
                        win.begin_move_drag(1, px as i32, py as i32, t);
                    }
                }
            }
            glib::Propagation::Proceed
        });
        let w = Rc::downgrade(&me);
        win.connect_button_release_event(move |_, _| {
            if let Some(me) = w.upgrade() {
                me.press.set(None);
            }
            glib::Propagation::Proceed
        });
        let w = Rc::downgrade(&me);
        win.connect_configure_event(move |_, _| {
            if let Some(me) = w.upgrade() {
                me.on_configure();
            }
            false
        });

        match kind {
            Kind::System => super::system::build(&me),
            Kind::Calendar => super::calendar::build(&me),
        }
        me.body.show_all();
        me.place();
        // xfdesktop is a desktop window too: if it (re)starts after us it would cover the widgets
        for secs in [8, 60] {
            let w = win.downgrade();
            glib::timeout_add_seconds_local(secs, move || {
                let Some(win) = w.upgrade() else { return glib::ControlFlow::Break };
                if let Some(gw) = win.window() {
                    gw.raise();
                }
                if win.is_mapped() { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
            });
        }
        me
    }

    /// Stop updating while a window hides the card; catch up when it shows again.
    pub fn check_cover(&self) {
        let (x, y) = self.win.position();
        let (w, h) = self.win.size();
        let m = MARGIN;
        let hidden = self.win.is_mapped()
            && app().cover.get().is_some_and(|c| c.hides(x + m, y + m, w - 2 * m, h - 2 * m));
        if hidden != self.hidden.get() {
            self.hidden.set(hidden);
            if let Some(f) = self.on_visibility.borrow().as_ref() {
                f(!hidden);
            }
        }
    }

    /// A plain click (not the end of a drag): for the event boxes inside.
    pub fn clicked(&self) -> bool {
        !self.moved.get()
    }

    // where it goes
    fn default_pos(&self, geo: &gdk::Rectangle) -> (f64, f64) {
        let (cw, ch) = self.kind.size();
        let x = geo.x() + geo.width() - cw - 24 - MARGIN;
        let y = geo.y() + TOP_BAR + 16 - MARGIN + self.kind.index() * (ch + 16);
        (x as f64, y as f64)
    }

    /// Put the card where it was last left on a screen of this shape. Each shape (landscape,
    /// portrait, with a monitor...) keeps its own spot, so turning the screen and back brings
    /// the card back where it was.
    pub fn place(&self) {
        let a = app();
        let Some(disp) = gdk::Display::default() else { return };
        let Some(mon) = disp.primary_monitor().or_else(|| disp.monitor(0)) else { return };
        let geo = mon.geometry();
        let key = a.layout();
        let at: serde_json::Map<String, Value> = a.conf.borrow()["widgets"]
            .get(self.kind.name())
            .and_then(|w| w.get("at"))
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        let pair = |v: &Value| -> Option<(f64, f64)> {
            let a = v.as_array()?;
            Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
        };
        let (cw, ch) = self.kind.size();
        let (cw, ch) = (cw as f64, ch as f64);
        let mut pos: Option<(f64, f64)> = None;
        if let Some(v) = at.get(&key) {
            pos = pair(v);
        } else if !at.is_empty() {
            // a new shape: same distance from the nearest edges
            let mut found = None;
            for (k, v) in &at {
                let size = k.split(' ').next().unwrap_or("");
                let nums: Vec<&str> = size.split('x').collect();
                if nums.len() != 2 {
                    continue;
                }
                let (Ok(ow), Ok(oh)) = (nums[0].trim().parse::<i64>(), nums[1].trim().parse::<i64>()) else { continue };
                found = pair(v).map(|(ox, oy)| (ox, oy, ow as f64, oh as f64));
                break;
            }
            if let Some((ox, oy, ow, oh)) = found.filter(|f| f.2 != 0.0) {
                let (sw, sh) = App::screen_size();
                let (sw, sh) = (sw as f64, sh as f64);
                let x = if ox + cw / 2.0 < ow / 2.0 { ox } else { sw - (ow - ox) };
                let y = if oy + ch / 2.0 < oh / 2.0 { oy } else { sh - (oh - oy) };
                pos = Some((x.min(sw - cw).max(0.0), y.min(sh - ch).max(0.0)));
            }
        }
        let fits = pos.is_some_and(|(x, _)| {
            (0..disp.n_monitors()).filter_map(|i| disp.monitor(i)).any(|m| {
                let g = m.geometry();
                let m = MARGIN as f64;
                g.x() as f64 - m <= x + m && x + cw + m <= (g.x() + g.width()) as f64 + m
            })
        });
        let (x, y) = if fits { pos.unwrap() } else { self.default_pos(&geo) };
        let (x, y) = (x as i32, y as i32);
        self.placed.set(Some((x, y)));
        self.win.move_(x, y);
    }

    // moving it
    fn on_configure(&self) {
        self.win.queue_draw();
        if let Some(c) = app().cover.get() {
            c.soon();
        }
        if let Some(id) = self.save_id.take() {
            id.remove();
        }
        let a = app();
        if !a.settling() {
            // moved by a screen change, not by you: don't keep it
            let key = a.layout();
            let kind = self.kind;
            let id = glib::timeout_add_local_once(Duration::from_millis(700), move || {
                let a = app();
                let card = a.windows.borrow().iter().find(|(k, _)| *k == kind).map(|(_, c)| c.clone());
                if let Some(card) = card {
                    card.save_id.replace(None);
                    card.save_pos(&key);
                }
            });
            self.save_id.replace(Some(id));
        }
    }

    fn save_pos(&self, key: &str) {
        let a = app();
        if a.settling() || key != a.layout() {
            return;
        }
        let (x, y) = self.win.position();
        let known = a.conf.borrow()["widgets"]
            .get(self.kind.name())
            .and_then(|w| w.get("at"))
            .and_then(|at| at.get(key))
            .is_some();
        if Some((x, y)) == self.placed.get() && known {
            return;
        }
        a.widget_conf(self.kind.name(), |w| {
            w.remove("x"); // the old single spot
            w.remove("y");
            let at = w.entry("at").or_insert_with(|| json!({}));
            if !at.is_object() {
                *at = json!({});
            }
            at.as_object_mut().unwrap().insert(key.to_string(), json!([x, y]));
        });
        a.save_conf();
    }

    // the glass
    /// Paint the card. Every change inside it (the graph each second, say) repaints the card
    /// under it too, so the card is drawn once into a surface and copied after.
    fn on_draw(&self, cr: &cairo::Context) {
        let a = app();
        let (w, h) = (self.win.allocated_width(), self.win.allocated_height());
        let gw = self.win.window();
        let mut frost = None;
        let (mut ox, mut oy) = (0, 0);
        if let Some(gw) = &gw {
            let mon = self.win.display().monitor_at_window(gw);
            frost = mon.and_then(|m| a.backdrop.get().and_then(|b| b.get(&m)));
            let (_, x, y) = gw.origin();
            (ox, oy) = (x, y);
        }
        let key: GlassKey = (w, h, a.dark.get(), frost.as_ref().map(|f| f.1),
            frost.as_ref().map(|f| (f.2 - ox, f.3 - oy)));
        let fresh = self.glass.borrow().as_ref().map(|g| g.0 != key).unwrap_or(true);
        if let (Some(gw), true) = (&gw, fresh) {
            if let Some(surf) = gw.create_similar_surface(cairo::Content::ColorAlpha, w, h) {
                if let Ok(c) = cairo::Context::new(&surf) {
                    self.paint_glass(&c, w, h, frost.as_ref(), ox, oy);
                }
                self.glass.replace(Some((key, surf)));
            }
        }
        cr.set_operator(cairo::Operator::Source);
        match self.glass.borrow().as_ref().filter(|g| g.0 == key) {
            Some((_, surf)) => {
                let _ = cr.set_source_surface(surf, 0.0, 0.0);
                let _ = cr.paint();
            }
            None => {
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
                let _ = cr.paint();
                cr.set_operator(cairo::Operator::Over);
                self.paint_glass(cr, w, h, frost.as_ref(), ox, oy);
            }
        }
        cr.set_operator(cairo::Operator::Over);
    }

    fn paint_glass(&self, cr: &cairo::Context, w: i32, h: i32, frost: Option<&(Pixbuf, u64, i32, i32)>, ox: i32, oy: i32) {
        let m = MARGIN as f64;
        let (cw, ch) = (w as f64 - 2.0 * m, h as f64 - 2.0 * m);
        let dark = app().dark.get();
        let pick = |light: f64, dk: f64| if dark { dk } else { light };

        // soft shadow
        for i in 1..MARGIN {
            let i = i as f64;
            rounded(cr, m - i, m - i + 5.0, cw + 2.0 * i, ch + 2.0 * i, RADIUS + i);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.018 * (1.0 - i / m).powf(1.5) * pick(1.0, 2.0));
            let _ = cr.fill();
        }

        let _ = cr.save();
        rounded(cr, m, m, cw, ch, RADIUS);
        cr.clip();
        // frosted wallpaper behind the card
        if let Some((pix, _, mx, my)) = frost {
            cr.set_source_pixbuf(pix, (mx - ox) as f64, (my - oy) as f64);
            let _ = cr.paint();
            if dark {
                cr.set_source_rgba(0.11, 0.11, 0.13, 0.55);
            } else {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.50);
            }
        } else if dark {
            cr.set_source_rgba(0.16, 0.16, 0.18, 0.92);
        } else {
            cr.set_source_rgba(0.97, 0.97, 0.98, 0.92);
        }
        let _ = cr.paint();
        // gloss: a bright sheen over the top, fading out, and a soft diagonal light
        let g = cairo::LinearGradient::new(0.0, m, 0.0, m + ch);
        g.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, pick(0.30, 0.14));
        g.add_color_stop_rgba(0.45, 1.0, 1.0, 1.0, 0.04);
        g.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, pick(0.05, 0.12));
        let _ = cr.set_source(&g);
        let _ = cr.paint();
        let g = cairo::LinearGradient::new(m, m, m + cw * 0.6, m + ch);
        g.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, pick(0.16, 0.06));
        g.add_color_stop_rgba(0.5, 1.0, 1.0, 1.0, 0.0);
        let _ = cr.set_source(&g);
        let _ = cr.paint();
        let _ = cr.restore();

        // edges: a light rim on top (glass catching light) and a hairline outline
        cr.set_line_width(1.0);
        rounded(cr, m + 0.5, m + 0.5, cw - 1.0, ch - 1.0, RADIUS - 0.5);
        let g = cairo::LinearGradient::new(0.0, m, 0.0, m + ch);
        g.add_color_stop_rgba(0.0, 1.0, 1.0, 1.0, pick(0.75, 0.28));
        g.add_color_stop_rgba(0.5, 1.0, 1.0, 1.0, pick(0.15, 0.06));
        g.add_color_stop_rgba(1.0, 1.0, 1.0, 1.0, pick(0.35, 0.10));
        let _ = cr.set_source(&g);
        let _ = cr.stroke();
        rounded(cr, m - 0.5, m - 0.5, cw + 1.0, ch + 1.0, RADIUS + 0.5);
        cr.set_source_rgba(0.0, 0.0, 0.0, pick(0.12, 0.45));
        let _ = cr.stroke();
    }

    // menu
    fn popup_menu(&self, ev: &gdk::EventButton) {
        let menu = gtk::Menu::new();
        let mut items: Vec<Option<(String, Rc<dyn Fn()>)>> =
            self.menu.borrow().as_ref().map(|f| f()).unwrap_or_default().into_iter().map(Some).collect();
        let kind = self.kind;
        items.push(None);
        items.push(Some(("Edit Widgets…".into(), Rc::new(|| app().show_chooser()))));
        items.push(Some(("Remove Widget".into(), Rc::new(move || app().set_shown(kind, false)))));
        for it in items {
            match it {
                None => menu.append(&gtk::SeparatorMenuItem::new()),
                Some((text, f)) => {
                    let mi = gtk::MenuItem::with_label(&text);
                    mi.connect_activate(move |_| f());
                    menu.append(&mi);
                }
            }
        }
        menu.show_all();
        super::attach_menu(&menu, &self.win);
        menu.popup_at_pointer(Some(ev));
    }
}

use super::App;
