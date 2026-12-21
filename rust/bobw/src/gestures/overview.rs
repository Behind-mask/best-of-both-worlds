//! Windows-style "Task View" (all windows) and app switcher screens, and Snap Assist's
//! picker (its choices are made in snap.rs). Ported from mac-gestures' overview.py.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::f64::consts::PI;
use std::os::raw::c_ulong;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gdk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use gdk::prelude::*;
use glib::translate::*;
use glib::{ControlFlow, Propagation};
use gtk::cairo;
use gtk::prelude::*;

use super::{snap, ui, wnck, x};

const BLUE: (f64, f64, f64) = (0.25, 0.58, 1.0);
const STRIP_H: f64 = 200.0; // height of the desktops strip (bottom)
const CACHE_SCALE: f64 = 0.5; // size of remembered window pictures
const FADE: f64 = 0.09; // seconds to fade a screen in
pub const HEAD: f64 = 32.0; // title row above each window picture
const FLICK: f64 = 0.12; // Task View: a card dragged up this share of the screen closes

pub type Rect = [f64; 4];

/// A window's picture, kept inside the X server so scaling and drawing it is quick.
#[derive(Clone)]
pub struct Picture {
    surface: cairo::Surface,
    w: f64,
    h: f64,
}

extern "C" {
    fn gdk_x11_window_foreign_new_for_display(d: *mut gdk::ffi::GdkDisplay, w: c_ulong) -> *mut gdk::ffi::GdkWindow;
    fn gdk_x11_get_server_time(w: *mut gdk::ffi::GdkWindow) -> u32;
    fn gdk_x11_window_get_xid(w: *mut gdk::ffi::GdkWindow) -> c_ulong;
}

/// The X server's time, needed to be allowed to raise windows and change desktops.
pub fn server_time(w: &gdk::Window) -> u32 {
    unsafe { gdk_x11_get_server_time(w.to_glib_none().0) }
}

thread_local! {
    /// Hidden X window that pictures are made for.
    static ANCHOR: RefCell<Option<gtk::Window>> = const { RefCell::new(None) };
}

fn new_surface(w: i32, h: i32) -> Option<cairo::Surface> {
    ANCHOR.with(|a| a.borrow().as_ref()?.window()?.create_similar_surface(cairo::Content::ColorAlpha, w, h))
}

/// The picture of a window, or None if it cannot be taken.
fn capture(win: &wnck::Window) -> Option<Picture> {
    let display = gdk::Display::default()?;
    gdk::error_trap_push();
    let r = (|| {
        let xid = x::frame_of(win.xid() as u32)?;
        let gw: Option<gdk::Window> = unsafe {
            from_glib_full(gdk_x11_window_foreign_new_for_display(display.to_glib_none().0, xid as c_ulong))
        };
        let gw = gw?;
        if !gw.is_viewable() {
            return None;
        }
        let (w, h) = (gw.width(), gw.height());
        let tw = 1.max((w as f64 * CACHE_SCALE) as i32);
        let th = 1.max((h as f64 * CACHE_SCALE) as i32);
        let surface = new_surface(tw, th)?;
        let cr = cairo::Context::new(&surface).ok()?;
        cr.scale(tw as f64 / w as f64, th as f64 / h as f64);
        cr.set_source_window(&gw, 0.0, 0.0);
        cr.source().set_filter(cairo::Filter::Bilinear);
        cr.set_operator(cairo::Operator::Source);
        let _ = cr.paint();
        drop(cr);
        surface.flush();
        Some(Picture { surface, w: tw as f64, h: th as f64 })
    })();
    display.sync();
    gdk::error_trap_pop_ignored();
    r
}

pub fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

fn layout(cr: &cairo::Context, s: &str, size: f64, width: f64) -> pango::Layout {
    let layout = pangocairo::functions::create_layout(cr);
    layout.set_font_description(Some(&pango::FontDescription::from_string(&format!("Sans {size}"))));
    layout.set_text(s);
    layout.set_width((width * pango::SCALE as f64) as i32);
    layout.set_ellipsize(pango::EllipsizeMode::End);
    layout
}

fn text(cr: &cairo::Context, s: &str, cx: f64, y: f64, size: f64, width: f64) {
    let layout = layout(cr, s, size, width);
    layout.set_alignment(pango::Alignment::Center);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.55);
    cr.move_to(cx - width / 2.0, y + 1.0);
    pangocairo::functions::show_layout(cr, &layout);
    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
    cr.move_to(cx - width / 2.0, y);
    pangocairo::functions::show_layout(cr, &layout);
}

fn paint(cr: &cairo::Context, pixbuf: &Pixbuf, x: f64, y: f64, w: f64, h: f64) {
    cr.save().ok();
    cr.translate(x, y);
    cr.scale(w / pixbuf.width() as f64, h / pixbuf.height() as f64);
    cr.set_source_pixbuf(pixbuf, 0.0, 0.0);
    let _ = cr.paint();
    cr.restore().ok();
}

/// Draw a captured picture fitted inside the box, without stretching.
fn paint_picture(cr: &cairo::Context, p: &Picture, x: f64, y: f64, w: f64, h: f64) {
    let s = (w / p.w).min(h / p.h);
    cr.save().ok();
    cr.translate(x + (w - p.w * s) / 2.0, y + (h - p.h * s) / 2.0);
    cr.scale(s, s);
    let _ = cr.set_source_surface(&p.surface, 0.0, 0.0);
    cr.source().set_filter(cairo::Filter::Bilinear);
    cr.rectangle(0.0, 0.0, p.w, p.h);
    let _ = cr.fill();
    cr.restore().ok();
}

// ------------------------------------------------------------------ wallpapers

/// One xfconf setting as text ('' if not set), over D-Bus: no xfconf-query process.
fn xfconf_get(channel: &str, prop: &str) -> String {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else { return String::new() };
    bus.call_sync(Some("org.xfce.Xfconf"), "/org/xfce/Xfconf", "org.xfce.Xfconf", "GetProperty",
        Some(&(channel, prop).to_variant()), Some(glib::VariantTy::new("(v)").unwrap()),
        gio::DBusCallFlags::NONE, 1000, gio::Cancellable::NONE)
        .ok()
        .and_then(|v| v.child_value(0).as_variant())
        .map(|v| match v.str() {
            Some(s) => s.trim().to_string(),
            None => v.print(false).trim().to_string(),
        })
        .unwrap_or_default()
}

/// RGB pixels of a picture (any alpha dropped, as Pillow's convert("RGB")).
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

fn from_pixels(px: &[[f32; 3]], w: i32, h: i32) -> Pixbuf {
    let data: Vec<u8> = px.iter().flat_map(|p| p.map(|c| c as u8)).collect();
    Pixbuf::from_bytes(&glib::Bytes::from_owned(data), Colorspace::Rgb, false, 8, w, h, w * 3)
}

/// The wallpaper scaled to cover w x h and cut to it (the middle), as RGB.
fn wallpaper_image(path: &str, w: i32, h: i32) -> Pixbuf {
    let loaded = (|| {
        if path.is_empty() {
            return None;
        }
        let (_, iw, ih) = Pixbuf::file_info(path)?;
        let s = (w as f64 / iw as f64).max(h as f64 / ih as f64);
        let (tw, th) = ((iw as f64 * s).ceil() as i32, (ih as f64 * s).ceil() as i32);
        // decoded straight at about this size: much faster for big photos
        let pb = Pixbuf::from_file_at_scale(path, tw, th, false).ok()?;
        let pb = if pb.width() != tw || pb.height() != th {
            pb.scale_simple(tw, th, InterpType::Bilinear)?
        } else {
            pb
        };
        let sub = pb.new_subpixbuf((tw - w) / 2, (th - h) / 2, w, h);
        Some(from_pixels(&pixels(&sub), w, h))
    })();
    loaded.unwrap_or_else(|| {
        let pb = Pixbuf::new(Colorspace::Rgb, false, 8, w, h).unwrap();
        pb.fill(0x282d46ff); // (40, 45, 70)
        pb
    })
}

impl Overview {
    /// (small thumbnail, blurred full-size picture) of a desktop's wallpaper.
    fn wallpaper(&self, workspace: i32, w: i32, h: i32) -> (Pixbuf, cairo::Surface) {
        let monitor = gdk::Display::default()
            .and_then(|d| d.monitor(0))
            .and_then(|m| m.model())
            .map(|m| m.to_string())
            .unwrap_or_default();
        let mut path = String::new();
        for key in [format!("monitor{monitor}/workspace{workspace}"), format!("monitor{monitor}/workspace0")] {
            path = xfconf_get("xfce4-desktop", &format!("/backdrop/screen0/{key}/last-image"));
            if !path.is_empty() {
                break;
            }
        }
        let k = (path.clone(), w, h);
        if let Some(v) = self.walls.borrow().get(&k) {
            return v.clone();
        }
        let img = wallpaper_image(&path, w, h);
        let (sw, sh) = (w / 6, h / 6);
        let small = img.scale_simple(sw, sh, InterpType::Hyper).unwrap();
        let mut px = pixels(&small);
        crate::control_center::media::gaussian_blur(&mut px, sw as usize, sh as usize, 5.0);
        let soft = from_pixels(&px, sw, sh).scale_simple(w, h, InterpType::Bilinear).unwrap();
        let blurred = new_surface(w, h).expect("anchor window");
        {
            let cr = cairo::Context::new(&blurred).unwrap();
            cr.set_source_pixbuf(&soft, 0.0, 0.0);
            let _ = cr.paint();
            cr.set_source_rgba(0.03, 0.03, 0.05, 0.42);
            let _ = cr.paint();
        }
        let thumb = img.scale_simple(192, (192.0 * h as f64 / w as f64) as i32, InterpType::Hyper).unwrap();
        drop((img, small, soft, px));
        // the decoded photo (often tens of MB) is freed by now: give that memory back
        unsafe { libc::malloc_trim(0) };
        let v = (thumb, blurred);
        self.walls.borrow_mut().insert(k, v.clone());
        v
    }
}

// ------------------------------------------------------------------ cards

/// A window as Windows shows it: icon and name above its picture.
pub fn card(cr: &cairo::Context, win: &wnck::Window, rect: Rect, picture: Option<&Picture>) {
    let [x, y, w, h] = rect;
    for (spread, alpha) in [(7.0, 0.10), (3.0, 0.18)] {
        cr.set_source_rgba(0.0, 0.0, 0.0, alpha);
        rounded(cr, x - spread, y - HEAD - spread + 5.0, w + 2.0 * spread, h + HEAD + 2.0 * spread, 8.0 + spread);
        let _ = cr.fill();
    }
    cr.set_source_rgb(0.17, 0.17, 0.19);
    rounded(cr, x, y - HEAD, w, h + HEAD, 8.0);
    let _ = cr.fill();
    let icon = win.icon();
    if let Some(icon) = &icon {
        paint(cr, icon, x + 10.0, y - HEAD + 8.0, 16.0, 16.0);
    }
    let l = layout(cr, &win.name(), 10.0, 10f64.max(w - 78.0));
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.move_to(x + 34.0, y - HEAD + 8.0);
    pangocairo::functions::show_layout(cr, &l);
    if let Some(p) = picture {
        paint_picture(cr, p, x + 4.0, y, w - 8.0, h - 4.0);
    } else if let Some(icon) = &icon {
        paint(cr, icon, x + w / 2.0 - 24.0, y + h / 2.0 - 24.0, 48.0, 48.0);
    }
}

/// Switcher card: the picture on top, icon and name underneath, a close button.
fn named_card(cr: &cairo::Context, win: &wnck::Window, rect: Rect, picture: Option<&Picture>) {
    let [x, y, w, h] = rect;
    let top = y - HEAD;
    cr.set_source_rgb(0.17, 0.17, 0.19);
    rounded(cr, x, top, w, h + HEAD, 8.0);
    let _ = cr.fill();
    let icon = win.icon();
    if let Some(p) = picture {
        paint_picture(cr, p, x + 4.0, top + 4.0, w - 8.0, h - 4.0);
    } else if let Some(icon) = &icon {
        paint(cr, icon, x + w / 2.0 - 24.0, top + h / 2.0 - 24.0, 48.0, 48.0);
    }
    let l = layout(cr, &win.name(), 10.0, 10f64.max(w - 40.0));
    let tw = l.pixel_size().0 as f64;
    let left = x + 8f64.max((w - tw - 22.0) / 2.0);
    if let Some(icon) = &icon {
        paint(cr, icon, left, y + h - HEAD + 8.0, 16.0, 16.0);
    }
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.move_to(left + 22.0 - l.pixel_extents().1.x() as f64, y + h - HEAD + 7.0);
    pangocairo::functions::show_layout(cr, &l);
    close_button(cr, rect, false);
}

/// The square around a switcher card's close button.
fn close_spot(rect: Rect) -> Rect {
    let [x, y, w, _] = rect;
    [x + w - 30.0, y - HEAD + 4.0, 26.0, 26.0]
}

fn close_button(cr: &cairo::Context, rect: Rect, hot: bool) {
    let [bx, by, size, _] = close_spot(rect);
    let (cx, cy) = (bx + size / 2.0, by + size / 2.0);
    cr.new_sub_path();
    cr.arc(cx, cy, 11.0, 0.0, 2.0 * PI);
    if hot {
        cr.set_source_rgba(0.86, 0.2, 0.15, 1.0);
    } else {
        cr.set_source_rgba(0.05, 0.05, 0.06, 0.78);
    }
    let _ = cr.fill();
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.set_line_width(1.6);
    for sign in [1.0, -1.0] {
        cr.move_to(cx - 4.0, cy - 4.0 * sign);
        cr.line_to(cx + 4.0, cy + 4.0 * sign);
        let _ = cr.stroke();
    }
}

pub fn outline(cr: &cairo::Context, rect: Rect) {
    let [x, y, w, h] = rect;
    cr.set_source_rgb(BLUE.0, BLUE.1, BLUE.2);
    cr.set_line_width(3.0);
    rounded(cr, x - 3.0, y - HEAD - 3.0, w + 6.0, h + HEAD + 6.0, 10.0);
    let _ = cr.stroke();
}

/// Windows in equal-height rows, kept in the order given.
pub fn grid(wins: &[wnck::Window], area_w: f64, area_h: f64, max_h: i32, centre_x: f64, centre_y: f64, gap: f64)
    -> Vec<(wnck::Window, Rect)> {
    let shape: Vec<f64> = wins
        .iter()
        .map(|w| {
            let (_, _, gw, gh) = w.geometry();
            (gw as f64 / 1.max(gh) as f64).min(2.0).max(0.7)
        })
        .collect();
    let mut h = max_h;
    let (mut rows, mut total): (Vec<Vec<(usize, f64)>>, f64);
    loop {
        rows = vec![vec![]];
        let mut used = 0.0;
        for i in 0..wins.len() {
            let wide = (shape[i] * h as f64).trunc();
            if !rows.last().unwrap().is_empty() && used + gap + wide > area_w {
                rows.push(vec![]);
                used = 0.0;
            }
            used += if rows.last().unwrap().is_empty() { 0.0 } else { gap } + wide;
            rows.last_mut().unwrap().push((i, wide));
        }
        total = rows.len() as f64 * (h as f64 + HEAD + gap) - gap;
        if total <= area_h || h <= 90 {
            break;
        }
        h -= 10;
    }
    // even out the rows (2 + 2 rather than 3 + 1) when that still fits
    let items: Vec<(usize, f64)> = rows.concat();
    let per = items.len().div_ceil(rows.len());
    let even: Vec<Vec<(usize, f64)>> = items.chunks(per).map(|c| c.to_vec()).collect();
    let width = |r: &Vec<(usize, f64)>| r.iter().map(|(_, w)| w).sum::<f64>() + gap * (r.len() as f64 - 1.0);
    if even.iter().all(|r| width(r) <= area_w) {
        rows = even;
        total = rows.len() as f64 * (h as f64 + HEAD + gap) - gap;
    }
    let h = h as f64;
    let mut y = centre_y - total / 2.0 + HEAD;
    let mut placed = Vec::new();
    for row in &rows {
        let mut x = centre_x - width(row) / 2.0;
        for &(i, wide) in row {
            placed.push((wins[i].clone(), [x.trunc(), y.trunc(), wide, h]));
            x += wide + gap;
        }
        y += h + HEAD + gap;
    }
    placed
}

fn inside(rect: Rect, p: (f64, f64)) -> bool {
    let [x, y, w, h] = rect;
    x <= p.0 && p.0 < x + w && y <= p.1 && p.1 < y + h
}

// ------------------------------------------------------------------ screens

pub struct Task {
    current: wnck::Workspace,
    spaces: Vec<wnck::Workspace>,
    stack: Vec<wnck::Window>,
    wall: cairo::Surface,
    walls: Vec<Pixbuf>,
    press: Option<(usize, f64)>, // a card being dragged up to close it (as on Android)
    drag: Option<(usize, f64)>,
    thumbs: Vec<Rect>,
    tiles: Vec<(wnck::Window, Rect)>,
}

pub struct Switch {
    keyboard: bool,
    items: Vec<(wnck::Window, Rect)>,
    index: usize,
    grabbed: bool,
    width: f64,
    height: f64,
}

pub struct Assist {
    pub snapped: wnck::Window,
    side: &'static str,
    rect: (i32, i32, i32, i32),
    items: Vec<(wnck::Window, Rect)>,
}

pub enum Kind {
    Task(RefCell<Task>),
    Switch(RefCell<Switch>),
    Assist(RefCell<Assist>),
}

#[derive(Clone, Copy, PartialEq)]
enum Spot {
    Close(usize),
    Window(usize),
    Desktop(usize),
}

/// One overlay window. Its picture is made once; after that only the highlight changes,
/// so it stays quick on a slow graphics chip.
pub struct View {
    window: RefCell<Option<gtk::Window>>,
    w: f64,
    h: f64,
    base: RefCell<Option<cairo::Surface>>,
    mouse: Cell<(f64, f64)>,
    pub kind: Kind,
}

fn screen_geometry() -> (i32, i32) {
    gdk::Display::default()
        .and_then(|d| d.monitor(0))
        .map(|m| (m.geometry().width(), m.geometry().height()))
        .unwrap_or((1366, 768))
}

macro_rules! weak_view {
    ($v:expr, |$me:ident $(, $a:ident)*| $body:expr) => {{
        let weak = Rc::downgrade($v);
        move |$($a),*| match weak.upgrade() {
            Some($me) => $body,
            None => Propagation::Stop,
        }
    }};
}

impl View {
    fn new(kind: Kind, popup: bool) -> Rc<View> {
        let (w, h) = screen_geometry();
        let window = gtk::Window::new(if popup { gtk::WindowType::Popup } else { gtk::WindowType::Toplevel });
        window.set_title("mac-overview");
        window.set_decorated(false);
        window.set_skip_taskbar_hint(true);
        window.set_skip_pager_hint(true);
        window.set_keep_above(true);
        window.set_app_paintable(true);
        if let Some(visual) = WidgetExt::screen(&window).and_then(|s| s.rgba_visual()) {
            window.set_visual(Some(&visual));
        }
        let mut mask = gdk::EventMask::POINTER_MOTION_MASK | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::PROPERTY_CHANGE_MASK | gdk::EventMask::KEY_PRESS_MASK;
        if matches!(kind, Kind::Task(_)) {
            mask |= gdk::EventMask::BUTTON_PRESS_MASK;
        }
        window.add_events(mask);
        let v = Rc::new(View {
            window: RefCell::new(Some(window.clone())),
            w: w as f64,
            h: h as f64,
            base: RefCell::new(None),
            mouse: Cell::new((-1.0, -1.0)),
            kind,
        });
        window.connect_draw(weak_view!(&v, |me, _w, cr| me.on_draw(cr)));
        window.connect_motion_notify_event(weak_view!(&v, |me, _w, e| me.on_motion(e)));
        window.connect_button_release_event(weak_view!(&v, |me, _w, e| me.on_click(e)));
        window.connect_key_press_event(weak_view!(&v, |me, _w, e| me.on_key(e)));
        window.connect_delete_event(weak_view!(&v, |me, _w, _e| {
            me.close(None);
            Propagation::Stop
        }));
        if matches!(v.kind, Kind::Task(_)) {
            window.connect_button_press_event(weak_view!(&v, |me, _w, e| me.on_press(e)));
        }
        if matches!(v.kind, Kind::Assist(_)) {
            let weak = Rc::downgrade(&v);
            window.connect_focus_out_event(move |_, _| {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(me) = weak.upgrade() {
                        me.close(None);
                    }
                });
                Propagation::Proceed
            });
        }
        v
    }

    fn win(&self) -> Option<gtk::Window> {
        self.window.borrow().clone()
    }

    pub fn is_open(&self) -> bool {
        self.window.borrow().is_some()
    }

    pub fn is_switcher(&self) -> bool {
        matches!(self.kind, Kind::Switch(_))
    }

    /// Task View.
    pub fn task_view() -> Option<Rc<View>> {
        let owner = ui()?;
        let screen = &owner.screen;
        screen.force_update();
        let current = screen.active_workspace()?;
        let spaces = screen.workspaces();
        let stack: Vec<wnck::Window> = screen.windows_stacked().into_iter().filter(ordinary).collect();
        owner.remember(Some(&stack));
        let (sw, sh) = screen_geometry();
        let wall = owner.wallpaper(current.number(), sw, sh).1;
        let walls = (0..spaces.len()).map(|i| owner.wallpaper(i as i32, sw, sh).0).collect();
        let (n, tw, th, gap) = (spaces.len() as f64, 192.0, (192.0 * sh as f64 / sw as f64).trunc(), 36.0);
        let x0 = (sw as f64 - n * tw - (n - 1.0) * gap) / 2.0;
        let thumbs = (0..spaces.len())
            .map(|i| [(x0 + i as f64 * (tw + gap)).trunc(), sh as f64 - th - 34.0, tw, th])
            .collect();
        let task = Task { current, spaces, stack, wall, walls, press: None, drag: None, thumbs, tiles: vec![] };
        let v = View::new(Kind::Task(RefCell::new(task)), false);
        v.arrange();
        Some(v)
    }

    /// Alt+Tab panel. With the keyboard: hold Alt, Tab moves, letting go chooses; click a
    /// card's cross (or press W / Delete) to close that window. With the touchpad: keep
    /// sliding to move, lift the fingers to choose.
    pub fn switcher(keyboard: bool) -> Option<Rc<View>> {
        let owner = ui()?;
        let sw = Switch { keyboard, items: vec![], index: 0, grabbed: false, width: 0.0, height: 0.0 };
        // unmanaged with the keyboard, so Alt+click is not taken for "move window"
        let v = View::new(Kind::Switch(RefCell::new(sw)), keyboard);
        owner.screen.force_update();
        let space = owner.screen.active_workspace();
        // minimized windows count too (like Windows' Alt+Tab); choosing one restores it.
        let wins: Vec<wnck::Window> = owner
            .screen
            .windows_stacked()
            .into_iter()
            .rev()
            .filter(|w| ordinary(w) && space.as_ref().is_some_and(|s| w.is_on_workspace(s)))
            .take(12)
            .collect();
        owner.remember(Some(&wins));
        v.layout(&wins);
        Some(v)
    }

    /// Snap Assist: window picker covering the empty half of the screen.
    pub fn assist(snapped: wnck::Window, others: &[wnck::Window], side: &'static str) -> Rc<View> {
        let rect = snap::slots()[side];
        let (_, _, w, h) = rect;
        let items = grid(others, w as f64 - 90.0, h as f64 - 140.0, 220, w as f64 / 2.0, h as f64 / 2.0, 24.0);
        View::new(Kind::Assist(RefCell::new(Assist { snapped, side, rect, items })), false)
    }

    fn arrange(&self) {
        let Kind::Task(t) = &self.kind else { return };
        let mut t = t.borrow_mut();
        let wins: Vec<wnck::Window> = t
            .stack
            .iter()
            .rev() // most recent first
            .filter(|w| !w.is_minimized() && w.is_visible_on_workspace(&t.current))
            .cloned()
            .collect();
        let area_h = self.h - STRIP_H - 120.0;
        t.tiles = if wins.is_empty() {
            vec![]
        } else {
            grid(&wins, self.w - 160.0, area_h, 330, self.w / 2.0, 60.0 + area_h / 2.0, 40.0)
        };
    }

    fn layout(&self, wins: &[wnck::Window]) {
        let Kind::Switch(s) = &self.kind else { return };
        let mut s = s.borrow_mut();
        const PAD: f64 = 28.0;
        s.items = if wins.is_empty() { vec![] } else { grid(wins, self.w - 200.0, self.h - 160.0, 180, 0.0, 0.0, 22.0) };
        if s.items.is_empty() {
            (s.width, s.height) = (420.0, 90.0);
            return;
        }
        let left = s.items.iter().map(|(_, r)| r[0]).fold(f64::INFINITY, f64::min) - PAD;
        let top = s.items.iter().map(|(_, r)| r[1]).fold(f64::INFINITY, f64::min) - HEAD - PAD;
        s.width = s.items.iter().map(|(_, r)| r[0] + r[2]).fold(f64::NEG_INFINITY, f64::max) + PAD - left;
        s.height = s.items.iter().map(|(_, r)| r[1] + r[3]).fold(f64::NEG_INFINITY, f64::max) + PAD - top;
        for (_, r) in s.items.iter_mut() {
            r[0] -= left;
            r[1] -= top;
        }
    }

    fn shape_window(&self) {
        let Some(win) = self.win() else { return };
        match &self.kind {
            Kind::Task(_) => {
                win.set_default_size(self.w as i32, self.h as i32);
                win.fullscreen();
            }
            Kind::Switch(s) => {
                // only as big as the panel, so there is little to draw
                let s = s.borrow();
                let (w, h) = (s.width as i32, s.height as i32);
                let (x, y) = ((self.w as i32 - w).div_euclid(2), (self.h as i32 - h).div_euclid(2));
                win.set_default_size(w, h);
                win.set_size_request(w, h);
                win.resize(w, h);
                win.move_(x, y);
                // Shrinking right after a window was closed (the cross, W, Delete), xfwm4 can
                // still hold the panel's old minimum size and keep it that tall (the Python
                // version was just slow enough not to hit this): check, and ask again.
                let weak = win.downgrade();
                glib::timeout_add_local_once(Duration::from_millis(120), move || {
                    let Some(gw) = weak.upgrade().and_then(|w| w.window()) else { return };
                    let xid = unsafe { gdk_x11_window_get_xid(gw.to_glib_none().0) };
                    if x::size_of(xid as u32).is_some_and(|size| size != (w, h)) {
                        gw.move_resize(x, y, w, h);
                    }
                });
            }
            Kind::Assist(a) => {
                let (x, y, w, h) = a.borrow().rect;
                win.set_default_size(w, h);
                win.set_size_request(w, h);
                win.move_(x, y);
            }
        }
    }

    pub fn open(self: &Rc<Self>) {
        let Some(win) = self.win() else { return };
        self.shape_window();
        win.set_opacity(0.0);
        win.show_all();
        win.present_with_time(self.time());
        let start = Instant::now();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(15), move || {
            let Some(win) = weak.upgrade().and_then(|me| me.win()) else { return ControlFlow::Break };
            let done = start.elapsed().as_secs_f64() / FADE;
            win.set_opacity(done.min(1.0));
            if done < 1.0 {
                ControlFlow::Continue
            } else {
                ControlFlow::Break
            }
        });
        if let Kind::Switch(s) = &self.kind {
            if s.borrow().keyboard {
                let weak = Rc::downgrade(self);
                glib::timeout_add_local(Duration::from_millis(30), move || match weak.upgrade() {
                    Some(me) => me.watch_keys(),
                    None => ControlFlow::Break,
                });
            }
        }
    }

    fn watch_keys(&self) -> ControlFlow {
        let Some(win) = self.win() else { return ControlFlow::Break };
        if !x::alt_held() {
            self.choose();
            return ControlFlow::Break;
        }
        let Kind::Switch(s) = &self.kind else { return ControlFlow::Break };
        if !s.borrow().grabbed {
            // the shortcut still holds the keyboard for a moment
            let seat = gdk::Display::default().and_then(|d| d.default_seat());
            if let (Some(seat), Some(gw)) = (seat, win.window()) {
                let r = seat.grab(&gw, gdk::SeatCapabilities::ALL, true, None, None, None);
                s.borrow_mut().grabbed = r == gdk::GrabStatus::Success;
            }
        }
        ControlFlow::Continue
    }

    pub fn time(&self) -> u32 {
        match self.win() {
            Some(win) => {
                win.realize();
                win.window().map(|w| server_time(&w)).unwrap_or(0)
            }
            None => 0,
        }
    }

    fn on_draw(&self, cr: &cairo::Context) -> Propagation {
        if self.base.borrow().is_none() {
            let Some(win) = self.win() else { return Propagation::Stop };
            let alloc = win.allocation();
            if let Some(base) = new_surface(alloc.width(), alloc.height()) {
                if let Ok(c) = cairo::Context::new(&base) {
                    self.render(&c);
                }
                *self.base.borrow_mut() = Some(base);
            }
        }
        cr.set_operator(cairo::Operator::Source);
        if let Some(base) = self.base.borrow().as_ref() {
            let _ = cr.set_source_surface(base, 0.0, 0.0);
            let _ = cr.paint();
        }
        cr.set_operator(cairo::Operator::Over);
        self.highlight(cr);
        Propagation::Stop
    }

    pub fn redraw(&self, fresh: bool) {
        if fresh {
            *self.base.borrow_mut() = None;
        }
        if let Some(win) = self.win() {
            win.queue_draw();
        }
    }

    /// Close the screen; `after` gets the X time first (to raise a window, change desktop).
    pub fn close(&self, after: Option<Box<dyn FnOnce(u32)>>) {
        if let Kind::Switch(s) = &self.kind {
            if self.is_open() && s.borrow().grabbed {
                if let Some(seat) = gdk::Display::default().and_then(|d| d.default_seat()) {
                    seat.ungrab();
                }
                s.borrow_mut().grabbed = false;
            }
        }
        if !self.is_open() {
            return;
        }
        if let Some(after) = after {
            after(self.time());
        }
        if let Some(win) = self.window.borrow_mut().take() {
            unsafe { win.destroy() };
        }
        if let Some(owner) = ui() {
            owner.closed(self);
        }
    }

    fn pictures(&self) -> std::cell::Ref<'_, HashMap<u64, Picture>> {
        // the owner lives for the whole program; the borrow ends with the drawing
        let owner = ui().expect("overview");
        let p: *const RefCell<HashMap<u64, Picture>> = &owner.cache;
        unsafe { (*p).borrow() }
    }

    fn render(&self, cr: &cairo::Context) {
        match &self.kind {
            Kind::Task(t) => {
                let t = t.borrow();
                let cache = self.pictures();
                let _ = cr.set_source_surface(&t.wall, 0.0, 0.0);
                let _ = cr.paint();
                for (win, rect) in &t.tiles {
                    card(cr, win, *rect, cache.get(&win.xid()));
                }
                if t.tiles.is_empty() {
                    text(cr, "No open windows on this desktop", self.w / 2.0, self.h / 2.0 - 100.0, 15.0, 500.0);
                }
                cr.set_source_rgba(0.1, 0.1, 0.12, 0.72);
                cr.rectangle(0.0, self.h - STRIP_H, self.w, STRIP_H);
                let _ = cr.fill();
                for (i, (space, rect)) in t.spaces.iter().zip(&t.thumbs).enumerate() {
                    let [x, y, w, h] = *rect;
                    cr.save().ok();
                    rounded(cr, x, y, w, h, 7.0);
                    cr.clip();
                    paint(cr, &t.walls[i], x, y, w, h);
                    let k = w / self.w;
                    for win in &t.stack {
                        if win.is_minimized() || !win.is_visible_on_workspace(space) {
                            continue;
                        }
                        let (gx, gy, gw, gh) = win.geometry();
                        let b = [x + gx as f64 * k, y + gy as f64 * k, gw as f64 * k, gh as f64 * k];
                        if let Some(p) = cache.get(&win.xid()) {
                            paint_picture(cr, p, b[0], b[1], b[2], b[3]);
                        } else {
                            cr.set_source_rgba(0.2, 0.2, 0.23, 0.95);
                            rounded(cr, b[0], b[1], b[2], b[3], 4.0);
                            let _ = cr.fill();
                            if let Some(icon) = win.icon() {
                                paint(cr, &icon, b[0] + b[2] / 2.0 - 12.0, b[1] + b[3] / 2.0 - 12.0, 24.0, 24.0);
                            }
                        }
                    }
                    cr.restore().ok();
                    if *space == t.current {
                        cr.set_source_rgb(BLUE.0, BLUE.1, BLUE.2);
                        cr.set_line_width(3.0);
                        rounded(cr, x - 3.0, y - 3.0, w + 6.0, h + 6.0, 9.0);
                        let _ = cr.stroke();
                    }
                    text(cr, &format!("Desktop {}", i + 1), x + w / 2.0, y - 28.0, 11.0, w);
                }
            }
            Kind::Switch(s) => {
                let s = s.borrow();
                let cache = self.pictures();
                cr.set_operator(cairo::Operator::Source);
                cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
                let _ = cr.paint();
                cr.set_operator(cairo::Operator::Over);
                cr.set_source_rgba(0.11, 0.11, 0.13, 0.95);
                rounded(cr, 0.0, 0.0, s.width, s.height, 14.0);
                let _ = cr.fill();
                for (win, rect) in &s.items {
                    named_card(cr, win, *rect, cache.get(&win.xid()));
                }
                if s.items.is_empty() {
                    text(cr, "No open windows", s.width / 2.0, 32.0, 14.0, 380.0);
                }
            }
            Kind::Assist(a) => {
                let a = a.borrow();
                let cache = self.pictures();
                cr.set_operator(cairo::Operator::Source);
                cr.set_source_rgba(0.09, 0.09, 0.11, 0.9);
                let _ = cr.paint();
                cr.set_operator(cairo::Operator::Over);
                for (win, rect) in &a.items {
                    card(cr, win, *rect, cache.get(&win.xid()));
                }
            }
        }
    }

    /// What the mouse is over in Task View.
    fn task_spot(&self, t: &Task) -> Option<Spot> {
        let m = self.mouse.get();
        for (i, (_, [x, y, w, h])) in t.tiles.iter().enumerate() {
            if inside([x + w - 40.0, y - HEAD, 40.0, HEAD], m) {
                return Some(Spot::Close(i));
            }
            if inside([*x, y - HEAD, *w, h + HEAD], m) {
                return Some(Spot::Window(i));
            }
        }
        t.thumbs.iter().position(|r| inside(*r, m)).map(Spot::Desktop)
    }

    /// The card under the mouse (switcher, Snap Assist).
    fn item_at(&self, items: &[(wnck::Window, Rect)]) -> Option<usize> {
        let m = self.mouse.get();
        items.iter().position(|(_, [x, y, w, h])| inside([*x, y - HEAD, *w, h + HEAD], m))
    }

    fn cross(&self, s: &Switch) -> Option<usize> {
        let m = self.mouse.get();
        s.items.iter().position(|(_, r)| inside(close_spot(*r), m))
    }

    fn highlight(&self, cr: &cairo::Context) {
        match &self.kind {
            Kind::Task(t) => {
                let t = t.borrow();
                if let Some((i, dy)) = t.drag {
                    // the card follows the finger up, fading out
                    let (win, [x, y, w, h]) = &t.tiles[i];
                    cr.save().ok();
                    cr.rectangle(x - 12.0, y - HEAD - 12.0, w + 24.0, h + HEAD + 24.0);
                    cr.clip();
                    let _ = cr.set_source_surface(&t.wall, 0.0, 0.0);
                    let _ = cr.paint();
                    cr.restore().ok();
                    cr.push_group();
                    card(cr, win, [*x, y + dy, *w, *h], self.pictures().get(&win.xid()));
                    let _ = cr.pop_group_to_source();
                    let _ = cr.paint_with_alpha((1.0 + dy / (2.0 * FLICK * self.h)).max(0.15));
                    return;
                }
                let Some(spot) = self.task_spot(&t) else { return };
                let i = match spot {
                    Spot::Desktop(i) => {
                        let [x, y, w, h] = t.thumbs[i];
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.7);
                        cr.set_line_width(2.0);
                        rounded(cr, x - 2.0, y - 2.0, w + 4.0, h + 4.0, 8.0);
                        let _ = cr.stroke();
                        return;
                    }
                    Spot::Close(i) | Spot::Window(i) => i,
                };
                let [x, y, w, h] = t.tiles[i].1;
                outline(cr, [x, y, w, h]);
                let (bx, by) = (x + w - 40.0, y - HEAD);
                if matches!(spot, Spot::Close(_)) {
                    cr.set_source_rgb(0.77, 0.17, 0.11);
                    rounded(cr, bx, by, 40.0, HEAD, 8.0);
                } else {
                    cr.set_source_rgb(0.17, 0.17, 0.19);
                    cr.rectangle(bx, by + 2.0, 36.0, HEAD - 4.0);
                }
                let _ = cr.fill();
                cr.set_source_rgb(1.0, 1.0, 1.0);
                cr.set_line_width(1.5);
                for sign in [1.0, -1.0] {
                    cr.move_to(bx + 15.0, by + HEAD / 2.0 - 5.0 * sign);
                    cr.line_to(bx + 25.0, by + HEAD / 2.0 + 5.0 * sign);
                    let _ = cr.stroke();
                }
            }
            Kind::Switch(s) => {
                let s = s.borrow();
                if !s.items.is_empty() {
                    outline(cr, s.items[s.index].1);
                }
                if let Some(i) = self.cross(&s) {
                    close_button(cr, s.items[i].1, true);
                }
            }
            Kind::Assist(a) => {
                let a = a.borrow();
                if let Some(i) = self.item_at(&a.items) {
                    outline(cr, a.items[i].1);
                }
            }
        }
    }

    fn on_press(&self, e: &gdk::EventButton) -> Propagation {
        let Kind::Task(t) = &self.kind else { return Propagation::Stop };
        self.mouse.set(e.position());
        let spot = self.task_spot(&t.borrow());
        let mut t = t.borrow_mut();
        t.press = match spot {
            Some(Spot::Window(i)) => Some((i, e.position().1)),
            _ => None,
        };
        t.drag = None;
        Propagation::Stop
    }

    fn on_motion(&self, e: &gdk::EventMotion) -> Propagation {
        match &self.kind {
            Kind::Task(t) => {
                let press = t.borrow().press;
                if let Some((i, y0)) = press {
                    if e.state().contains(gdk::ModifierType::BUTTON1_MASK) {
                        let dy = (e.position().1 - y0).min(0.0);
                        let dragging = t.borrow().drag.is_some();
                        if dragging || dy < -12.0 {
                            t.borrow_mut().drag = Some((i, dy));
                            self.redraw(false);
                            return Propagation::Stop;
                        }
                    }
                }
                let before = self.task_spot(&t.borrow());
                self.mouse.set(e.position());
                if self.task_spot(&t.borrow()) != before {
                    self.redraw(false);
                }
            }
            Kind::Switch(s) => {
                let before = self.cross(&s.borrow());
                self.mouse.set(e.position());
                let i = self.item_at(&s.borrow().items);
                let index = s.borrow().index;
                if i.is_some_and(|i| i != index) {
                    s.borrow_mut().index = i.unwrap();
                    self.redraw(false);
                } else if self.cross(&s.borrow()) != before {
                    self.redraw(false);
                }
            }
            Kind::Assist(a) => {
                let before = self.item_at(&a.borrow().items);
                self.mouse.set(e.position());
                if self.item_at(&a.borrow().items) != before {
                    self.redraw(false);
                }
            }
        }
        Propagation::Proceed
    }

    fn close_task_window(&self, win: &wnck::Window) {
        let Kind::Task(t) = &self.kind else { return };
        win.close(self.time());
        t.borrow_mut().stack.retain(|w| w != win);
        self.arrange();
        self.redraw(true);
    }

    fn on_click(&self, e: &gdk::EventButton) -> Propagation {
        self.mouse.set(e.position());
        match &self.kind {
            Kind::Task(t) => {
                let drag = {
                    let mut t = t.borrow_mut();
                    t.press = None;
                    t.drag.take()
                };
                if let Some((i, dy)) = drag {
                    if dy <= -FLICK * self.h {
                        // flicked away: the app closes
                        let win = t.borrow().tiles[i].0.clone();
                        self.close_task_window(&win);
                    } else {
                        self.redraw(false);
                    }
                    return Propagation::Stop;
                }
                let spot = self.task_spot(&t.borrow());
                match spot {
                    None => {
                        if e.position().1 < self.h - STRIP_H {
                            self.close(None);
                        }
                    }
                    Some(Spot::Desktop(i)) => {
                        let space = t.borrow().spaces[i].clone();
                        self.close(Some(Box::new(move |ts| space.activate(ts))));
                    }
                    Some(Spot::Window(i)) => {
                        let win = t.borrow().tiles[i].0.clone();
                        self.close(Some(Box::new(move |ts| win.activate(ts))));
                    }
                    Some(Spot::Close(i)) => {
                        let win = t.borrow().tiles[i].0.clone();
                        self.close_task_window(&win);
                    }
                }
            }
            Kind::Switch(s) => {
                let cross = self.cross(&s.borrow());
                let pointed = self.item_at(&s.borrow().items);
                if let Some(i) = cross {
                    self.close_item(i);
                } else if let Some(i) = pointed {
                    s.borrow_mut().index = i;
                    self.choose();
                } else {
                    self.close(None);
                }
            }
            Kind::Assist(a) => {
                let pointed = self.item_at(&a.borrow().items);
                let Some(i) = pointed else {
                    self.close(None);
                    return Propagation::Stop;
                };
                let (win, side) = {
                    let a = a.borrow();
                    (a.items[i].0.clone(), a.side)
                };
                if let Some(snapper) = ui().and_then(|u| u.snapper.borrow().clone()) {
                    let fill = snapper.assist_chose(&win, side);
                    self.close(Some(fill));
                }
            }
        }
        Propagation::Stop
    }

    fn on_key(&self, e: &gdk::EventKey) -> Propagation {
        use gdk::keys::constants as k;
        let key = e.keyval();
        match &self.kind {
            Kind::Task(_) => {
                if key == k::Escape || key == k::Return {
                    self.close(None);
                }
            }
            Kind::Switch(s) => {
                let back = e.state().contains(gdk::ModifierType::SHIFT_MASK);
                if key == k::Escape {
                    self.close(None);
                } else if key == k::Return {
                    self.choose();
                } else if key == k::Tab || key == k::ISO_Left_Tab {
                    self.step(if back { -1 } else { 1 });
                } else if key == k::Left || key == k::Right {
                    self.step(if key == k::Right { 1 } else { -1 });
                } else if (key == k::Delete || key == k::w || key == k::W) && !s.borrow().items.is_empty() {
                    let i = s.borrow().index;
                    self.close_item(i);
                }
            }
            Kind::Assist(_) => {
                if key == k::Escape {
                    self.close(None);
                }
            }
        }
        Propagation::Stop
    }

    pub fn step(&self, n: i32) {
        let Kind::Switch(s) = &self.kind else { return };
        {
            let mut s = s.borrow_mut();
            if s.items.is_empty() {
                return;
            }
            let len = s.items.len() as i32;
            s.index = (s.index as i32 + n).rem_euclid(len) as usize;
        }
        self.redraw(false);
    }

    pub fn choose(&self) {
        let Kind::Switch(s) = &self.kind else { return };
        let win = {
            let s = s.borrow();
            s.items.get(s.index).map(|(w, _)| w.clone())
        };
        self.close(win.map(|w| Box::new(move |ts| w.activate(ts)) as Box<dyn FnOnce(u32)>));
    }

    fn close_item(self: &View, i: usize) {
        let Kind::Switch(s) = &self.kind else { return };
        let win = s.borrow().items[i].0.clone();
        let xid = win.xid();
        win.close(self.time());
        let wins: Vec<wnck::Window> = s.borrow().items.iter().map(|(w, _)| w.clone()).filter(|w| *w != win).collect();
        if wins.is_empty() {
            self.close(None);
        } else {
            s.borrow_mut().index = i.min(wins.len() - 1);
            self.layout(&wins);
            self.shape_window();
            self.redraw(true);
        }
        // the app is asking something ("save changes?"): show it to the user
        let me = ui().and_then(|u| u.view.borrow().clone()).filter(|v| std::ptr::eq(&**v, self));
        glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            let Some(owner) = ui() else { return };
            owner.screen.force_update();
            for w in owner.screen.windows() {
                if w.xid() == xid {
                    if let Some(me) = &me {
                        me.close(None);
                    }
                    w.activate(owner.now());
                }
            }
        });
    }
}

pub fn ordinary(w: &wnck::Window) -> bool {
    matches!(w.window_type(), wnck::TYPE_NORMAL | wnck::TYPE_DIALOG) && !w.is_skip_tasklist() && w.name() != "mac-overview"
}

// ------------------------------------------------------------------ control

pub struct Overview {
    pub screen: wnck::Screen,
    clock: gtk::Window,
    pub view: RefCell<Option<Rc<View>>>,
    cache: RefCell<HashMap<u64, Picture>>,
    walls: RefCell<HashMap<(String, i32, i32), (Pixbuf, cairo::Surface)>>,
    pub snapper: RefCell<Option<Rc<snap::Snapper>>>,
}

impl Overview {
    pub fn new() -> Option<Overview> {
        let anchor = gtk::Window::new(gtk::WindowType::Popup);
        anchor.add_events(gdk::EventMask::PROPERTY_CHANGE_MASK);
        anchor.realize();
        ANCHOR.with(|a| *a.borrow_mut() = Some(anchor.clone()));
        let screen = wnck::Screen::get_default()?;
        screen.force_update();
        Some(Overview {
            screen,
            clock: anchor,
            view: RefCell::new(None),
            cache: RefCell::new(HashMap::new()),
            walls: RefCell::new(HashMap::new()),
            snapper: RefCell::new(None),
        })
    }

    /// Do the slow first-time work before the first swipe.
    pub fn warm_up(&self) {
        let (w, h) = screen_geometry();
        for space in self.screen.workspaces() {
            self.wallpaper(space.number(), w, h);
        }
        self.remember(None);
    }

    /// Keep a picture of windows on this desktop for when they are hidden.
    pub fn remember(&self, windows: Option<&[wnck::Window]>) {
        self.screen.force_update();
        let all;
        let windows = match windows {
            Some(w) => w,
            None => {
                all = self.screen.windows().into_iter().filter(ordinary).collect::<Vec<_>>();
                &all
            }
        };
        let space = self.screen.active_workspace();
        for w in windows {
            if w.is_minimized() || !space.as_ref().is_some_and(|s| w.is_visible_on_workspace(s)) {
                continue;
            }
            if let Some(p) = capture(w) {
                self.cache.borrow_mut().insert(w.xid(), p);
            }
        }
        let alive: std::collections::HashSet<u64> = self.screen.windows().iter().map(|w| w.xid()).collect();
        self.cache.borrow_mut().retain(|xid, _| alive.contains(xid));
    }

    pub fn mode(&self) -> Option<&'static str> {
        self.view.borrow().as_ref().map(|v| if v.is_switcher() { "switch" } else { "windows" })
    }

    fn take_over(&self, v: Option<Rc<View>>) {
        let old = self.view.borrow().clone();
        if let Some(old) = old {
            old.close(None);
        }
        *self.view.borrow_mut() = v;
    }

    pub fn show(&self, mode: &str) {
        let old = self.view.borrow().clone();
        if let Some(old) = old {
            old.close(None);
        }
        let v = if mode == "switch" { View::switcher(false) } else { View::task_view() };
        self.take_over(v.clone());
        if let Some(v) = v {
            v.open();
        }
    }

    /// Show a screen made elsewhere (Snap Assist).
    pub fn show_view(&self, v: Rc<View>) {
        *self.view.borrow_mut() = Some(v.clone());
        v.open();
    }

    pub fn close(&self) {
        let v = self.view.borrow().clone();
        if let Some(v) = v {
            v.close(None);
        }
    }

    /// Alt+Tab (n=1) or Alt+Shift+Tab (n=-1).
    pub fn alt_tab(&self, n: i32) {
        if self.mode() == Some("switch") {
            let v = self.view.borrow().clone();
            if let Some(v) = v {
                v.step(n);
            }
            return;
        }
        self.close();
        let v = View::switcher(true);
        self.take_over(v.clone());
        if let Some(v) = v {
            v.step(n);
            v.open();
        }
    }

    pub fn step(&self, n: i32) {
        if self.mode() == Some("switch") {
            let v = self.view.borrow().clone();
            if let Some(v) = v {
                v.step(n);
            }
        }
    }

    pub fn choose(&self) {
        if self.mode() == Some("switch") {
            let v = self.view.borrow().clone();
            if let Some(v) = v {
                v.choose();
            }
        }
    }

    /// X server time, needed to be allowed to change desktops.
    pub fn now(&self) -> u32 {
        self.clock.window().map(|w| server_time(&w)).unwrap_or(0)
    }

    fn closed(&self, view: &View) {
        let mine = self.view.borrow().as_ref().is_some_and(|v| std::ptr::eq(&**v, view));
        if mine {
            *self.view.borrow_mut() = None;
        }
    }
}
