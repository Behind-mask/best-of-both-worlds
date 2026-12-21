//! topbar-buttons-filter: keep each screen's top bar window buttons about the window on
//! THAT screen.
//!
//! The buttons are the 'wckbuttons' panel plugin. It always works on the top maximized window
//! of the whole desktop, so with two screens the buttons in one bar could close the window on
//! the other screen. With one top bar per screen this helper:
//!
//! - hides a bar's buttons when its own screen has no maximized window, or when that window
//!   (or the top window there) draws its own buttons (no double buttons);
//! - when the pointer moves onto a bar's buttons, makes the top maximized window of that
//!   screen the active one first, so a click acts on it; likewise the app menu ('appmenu'
//!   plugin) shows the menu of the app on its own screen when pointed at;
//! - the app menu always shows the active app, on every bar: on the bar of the other screen a
//!   label covers it with the name of that screen's own top app instead.
//!
//! With a single screen nothing gets activated, only the hiding is done. Plain X11 (x11rb, no
//! toolkit) and event-driven: it sleeps until windows, the active window, the screens or the
//! panel change, or the pointer enters a slot. The label's text is drawn with Xft, as the
//! Python one did, through libX11/libXft loaded only once a label is needed (two screens).

use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, c_int, c_long, c_ulong, c_ushort, c_void, CString};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::cookie::VoidCookie;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::NONE;

type Mon = (i32, i32, i32, i32);

/// The top bar's colour (opaque).
const BAR_BG: u32 = 0xFF22_2227;
const FONT_NAME: &str = "Roboto:bold:pixelsize=16";
const ALL_DESKTOPS: u32 = 0xFFFF_FFFF;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Buttons,
    Menu,
}

const PLUGINS: [(&[u8], Kind); 2] = [(b"/libwckbuttons.so", Kind::Buttons), (b"/libappmenu-xfce.so", Kind::Menu)];

fn gone() -> ! {
    eprintln!("topbar-buttons-filter: lost the connection to the X server");
    std::process::exit(1)
}

/// A reply, or None for an X error (windows can vanish under us: apps closing, the panel
/// restarting); a broken connection ends the program, as Xlib does.
fn ok<T>(r: Result<T, ReplyError>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(ReplyError::X11Error(_)) => None,
        Err(ReplyError::ConnectionError(_)) => gone(),
    }
}

fn send(r: Result<VoidCookie<'_, RustConnection>, ConnectionError>) {
    match r {
        Ok(c) => c.ignore_error(),
        Err(_) => gone(),
    }
}

// ---- Xft, through Xlib (a second connection, used only to draw the label's text)

#[repr(C)]
struct XWindowAttributes {
    x: c_int,
    y: c_int,
    width: c_int,
    height: c_int,
    border_width: c_int,
    depth: c_int,
    visual: *mut c_void,
    root: c_ulong,
    class: c_int,
    bit_gravity: c_int,
    win_gravity: c_int,
    backing_store: c_int,
    backing_planes: c_ulong,
    backing_pixel: c_ulong,
    save_under: c_int,
    colormap: c_ulong,
    map_installed: c_int,
    map_state: c_int,
    all_event_masks: c_long,
    your_event_mask: c_long,
    do_not_propagate_mask: c_long,
    override_redirect: c_int,
    screen: *mut c_void,
}

#[repr(C)]
struct XftFont {
    ascent: c_int,
    descent: c_int,
    height: c_int,
    max_advance_width: c_int,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct RenderColor {
    red: c_ushort,
    green: c_ushort,
    blue: c_ushort,
    alpha: c_ushort,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct XftColor {
    pixel: c_ulong,
    color: RenderColor,
}

type ErrorHandler = unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int;

struct Xft {
    dpy: *mut c_void,
    get_attributes: unsafe extern "C" fn(*mut c_void, c_ulong, *mut XWindowAttributes) -> c_int,
    clear: unsafe extern "C" fn(*mut c_void, c_ulong) -> c_int,
    flush: unsafe extern "C" fn(*mut c_void) -> c_int,
    color_alloc: unsafe extern "C" fn(*mut c_void, *mut c_void, c_ulong, *const RenderColor, *mut XftColor) -> c_int,
    draw_create: unsafe extern "C" fn(*mut c_void, c_ulong, *mut c_void, c_ulong) -> *mut c_void,
    draw_string: unsafe extern "C" fn(*mut c_void, *const XftColor, *mut XftFont, c_int, c_int, *const u8, c_int),
    /// None: not tried yet; Some(null): there is no such font, labels stay without text
    font: Option<*mut XftFont>,
    open_font: unsafe extern "C" fn(*mut c_void, c_int, *const c_char) -> *mut XftFont,
}

unsafe extern "C" fn ignore_errors(_: *mut c_void, _: *mut c_void) -> c_int {
    0
}

unsafe extern "C" fn io_error(_: *mut c_void) -> c_int {
    gone()
}

impl Xft {
    fn load() -> Option<Xft> {
        unsafe {
            let open = |name: &str| {
                let n = CString::new(name).unwrap();
                let h = libc::dlopen(n.as_ptr(), libc::RTLD_NOW);
                (!h.is_null()).then_some(h)
            };
            let x11 = open("libX11.so.6")?;
            let xft = open("libXft.so.2")?;
            let sym = |h: *mut c_void, name: &str| {
                let n = CString::new(name).unwrap();
                let p = libc::dlsym(h, n.as_ptr());
                (!p.is_null()).then_some(p)
            };
            let open_display: unsafe extern "C" fn(*const c_char) -> *mut c_void =
                std::mem::transmute(sym(x11, "XOpenDisplay")?);
            let set_error: unsafe extern "C" fn(ErrorHandler) -> *mut c_void =
                std::mem::transmute(sym(x11, "XSetErrorHandler")?);
            let set_io_error: unsafe extern "C" fn(unsafe extern "C" fn(*mut c_void) -> c_int) -> *mut c_void =
                std::mem::transmute(sym(x11, "XSetIOErrorHandler")?);
            let dpy = open_display(std::ptr::null());
            if dpy.is_null() {
                return None;
            }
            set_error(ignore_errors);
            set_io_error(io_error);
            Some(Xft {
                dpy,
                get_attributes: std::mem::transmute(sym(x11, "XGetWindowAttributes")?),
                clear: std::mem::transmute(sym(x11, "XClearWindow")?),
                flush: std::mem::transmute(sym(x11, "XFlush")?),
                color_alloc: std::mem::transmute(sym(xft, "XftColorAllocValue")?),
                draw_create: std::mem::transmute(sym(xft, "XftDrawCreate")?),
                draw_string: std::mem::transmute(sym(xft, "XftDrawStringUtf8")?),
                open_font: std::mem::transmute(sym(xft, "XftFontOpenName")?),
                font: None,
            })
        }
    }
}

struct Label {
    win: u32,
    draw: *mut c_void,
    color: XftColor,
    name: Option<String>,
    shown: bool,
    size: (i32, i32),
    parent: u32,
}

#[derive(Default)]
struct Scr {
    top: u32,
    max: u32,
    all: HashSet<u32>,
}

struct Atoms {
    active: u32,
    stacking: u32,
    cur_desk: u32,
    wm_state: u32,
    wm_desk: u32,
    wm_type: u32,
    max_v: u32,
    max_h: u32,
    hidden: u32,
    type_normal: u32,
    motif: u32,
}

struct App {
    c: RustConnection,
    root: u32,
    a: Atoms,
    full: Mon,
    mons: Vec<Mon>,
    sigfd: i32,
    /// slot window -> kind, in the order found
    slots: Vec<(u32, Kind)>,
    slot_mon: HashMap<u32, usize>,
    /// buttons slot -> hidden state last applied
    hidden: HashMap<u32, bool>,
    /// client windows whose changes we listen to
    watched: HashSet<u32>,
    scr: HashMap<usize, Scr>,
    /// the top maximized window of the whole desktop (what the plugin acts on)
    top_max_all: u32,
    labels: HashMap<u32, Label>,
    /// label window -> its menu slot
    label_win: HashMap<u32, u32>,
    names: Option<HashMap<String, String>>,
    /// None: not loaded yet; Some(None): could not be loaded
    xft: Option<Option<Xft>>,
}

impl App {
    fn flush(&self) {
        if self.c.flush().is_err() {
            gone()
        }
    }

    fn sync(&self) {
        if let Err(ReplyError::ConnectionError(_)) = self.c.sync() {
            gone()
        }
    }

    fn prop(&self, w: u32, atom: u32, n: u32) -> Vec<u32> {
        let r = self.c.get_property(false, w, atom, AtomEnum::ANY, 0, n);
        match ok(r.map_err(ReplyError::from).and_then(|c| c.reply())) {
            Some(r) if r.type_ != 0 => match r.format {
                32 => r.value32().map(|v| v.collect()).unwrap_or_default(),
                16 => r.value16().map(|v| v.map(u32::from).collect()).unwrap_or_default(),
                _ => r.value.iter().map(|&b| b as u32).collect(),
            },
            _ => vec![],
        }
    }

    fn first(&self, w: u32, atom: u32) -> Option<u32> {
        self.prop(w, atom, 1).first().copied()
    }

    /// (x, y, width, height) on the desktop, or None when the window is gone.
    fn geometry(&self, w: u32) -> Option<Mon> {
        let g = ok(self.c.get_geometry(w).map_err(ReplyError::from).and_then(|c| c.reply()))?;
        let t = self.c.translate_coordinates(w, self.root, 0, 0).map_err(ReplyError::from).and_then(|c| c.reply());
        let (x, y) = ok(t).map(|t| (t.dst_x as i32, t.dst_y as i32)).unwrap_or((0, 0));
        Some((x, y, g.width as i32, g.height as i32))
    }

    fn children(&self, w: u32) -> Vec<u32> {
        ok(self.c.query_tree(w).map_err(ReplyError::from).and_then(|c| c.reply())).map(|r| r.children).unwrap_or_default()
    }

    fn parent_of(&self, w: u32) -> u32 {
        ok(self.c.query_tree(w).map_err(ReplyError::from).and_then(|c| c.reply())).map(|r| r.parent).unwrap_or(0)
    }

    fn select(&self, w: u32, mask: EventMask) {
        send(self.c.change_window_attributes(w, &ChangeWindowAttributesAux::new().event_mask(mask)));
    }

    fn monitors(&self) -> Vec<Mon> {
        let r = self.c.randr_get_monitors(self.root, true).map_err(ReplyError::from).and_then(|c| c.reply());
        let out: Vec<Mon> = ok(r)
            .map(|r| r.monitors.iter().map(|m| (m.x as i32, m.y as i32, m.width as i32, m.height as i32)).collect())
            .unwrap_or_default();
        if out.is_empty() { vec![self.full] } else { out }
    }

    /// Index of the screen holding point (x, y); by x alone for a bar tucked above it.
    fn mon_of(&self, x: i32, y: i32) -> usize {
        let has_x = |m: &Mon| m.0 <= x && x < m.0 + m.2;
        if let Some(i) = self.mons.iter().position(|m| has_x(m) && m.1 <= y && y < m.1 + m.3) {
            return i;
        }
        self.mons.iter().position(has_x).unwrap_or(0)
    }

    fn center_mon(&self, g: Mon) -> usize {
        self.mon_of(g.0 + g.2.div_euclid(2), g.1 + g.3.div_euclid(2))
    }

    fn set_hidden(&self, xid: u32, hide: bool) {
        if hide {
            // empty bounding shape: nothing drawn, nothing clickable
            send(self.c.shape_rectangles(shape::SO::SET, shape::SK::BOUNDING, ClipOrdering::UNSORTED, xid, 0, 0, &[]));
        } else {
            // no mask: the normal rectangle again
            send(self.c.shape_mask(shape::SO::SET, shape::SK::BOUNDING, xid, 0, 0, NONE));
        }
        self.sync();
    }

    fn draws_own_buttons(&self, xid: u32) -> bool {
        let v = self.prop(xid, self.a.motif, 5);
        v.len() >= 3 && v[0] & 2 != 0 && v[2] == 0 // app asked for no system title bar
    }

    /// [(panel slot window, kind)] for every buttons / app menu plugin in the panels.
    fn find_slots(&self) -> Vec<(u32, Kind)> {
        let mut out: Vec<(u32, Kind)> = vec![];
        let Ok(dir) = std::fs::read_dir("/proc") else { return out };
        for e in dir.flatten() {
            let name = e.file_name();
            let Some(pid) = name.to_str() else { continue };
            if !pid.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(cmd) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
            let args: Vec<&[u8]> = cmd.split(|&b| b == 0).collect();
            if args.len() > 3 && args[0].ends_with(b"wrapper-2.0") {
                let Some(kind) = PLUGINS.iter().find(|(s, _)| args[1].ends_with(s)).map(|p| p.1) else { continue };
                let Some(w) = std::str::from_utf8(args[3]).ok().and_then(|s| s.trim().parse::<u32>().ok()) else {
                    continue;
                };
                // an old plugin still shutting down may name a dead window
                if self.geometry(w).is_some() {
                    match out.iter_mut().find(|s| s.0 == w) {
                        Some(s) => s.1 = kind,
                        None => out.push((w, kind)),
                    }
                }
            }
        }
        out
    }

    fn kind_of(&self, w: u32) -> Option<Kind> {
        self.slots.iter().find(|s| s.0 == w).map(|s| s.1)
    }

    /// Find each screen's top window and top maximized window.
    fn scan(&mut self) -> HashMap<usize, Scr> {
        let stack = self.prop(self.root, self.a.stacking, 4096); // bottom to top
        let cur = self.first(self.root, self.a.cur_desk).unwrap_or(0);
        for &w in &stack {
            if !self.watched.contains(&w) {
                self.select(w, EventMask::PROPERTY_CHANGE | EventMask::STRUCTURE_NOTIFY);
            }
        }
        self.watched = stack.iter().copied().collect();
        let mut res: HashMap<usize, Scr> = HashMap::new();
        self.top_max_all = 0;
        for &w in &stack {
            let types = self.prop(w, self.a.wm_type, 8);
            if !types.is_empty() && !types.contains(&self.a.type_normal) {
                continue;
            }
            let desk = self.first(w, self.a.wm_desk).unwrap_or(cur);
            if desk != cur && desk != ALL_DESKTOPS {
                continue;
            }
            let st = self.prop(w, self.a.wm_state, 16);
            if st.contains(&self.a.hidden) {
                continue;
            }
            let Some(g) = self.geometry(w) else { continue };
            let s = res.entry(self.center_mon(g)).or_default();
            s.all.insert(w);
            s.top = w; // later in the list = higher up
            if st.contains(&self.a.max_v) && st.contains(&self.a.max_h) {
                s.max = w;
                self.top_max_all = w;
            }
        }
        res
    }

    fn app_name(&mut self, w: u32) -> String {
        if self.names.is_none() {
            self.names = Some(app_names());
        }
        let r = self.c.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 2048);
        let Some(r) = ok(r.map_err(ReplyError::from).and_then(|c| c.reply())) else { return String::new() };
        if r.type_ != u32::from(AtomEnum::STRING) || r.format != 8 {
            return String::new();
        }
        let mut parts = r.value.split(|&b| b == 0);
        let res_name = String::from_utf8_lossy(parts.next().unwrap_or(&[])).into_owned();
        let res_class = String::from_utf8_lossy(parts.next().unwrap_or(&[])).into_owned();
        let names = self.names.as_ref().unwrap();
        for k in [&res_class, &res_name] {
            if let Some(n) = names.get(&k.to_lowercase()) {
                return n.clone();
            }
        }
        let k = if res_class.is_empty() { &res_name } else { &res_class };
        title(&k.rsplit('.').next().unwrap_or("").replace('-', " "))
    }

    fn draw_label(&mut self, slot: u32) {
        let Some(lb) = self.labels.get(&slot) else { return };
        if !lb.shown {
            return;
        }
        // our own requests (the window, its size, mapping) first, then Xlib's drawing
        self.sync();
        let Some(Some(xft)) = &self.xft else { return };
        unsafe {
            (xft.clear)(xft.dpy, lb.win as c_ulong);
            if let (Some(name), Some(font)) = (&lb.name, xft.font) {
                if !name.is_empty() && !font.is_null() {
                    let h = lb.size.1;
                    let f = &*font;
                    let y = (h + f.ascent - f.descent).div_euclid(2);
                    (xft.draw_string)(lb.draw, &lb.color, font, 10, y, name.as_ptr(), name.len() as c_int);
                }
            }
            (xft.flush)(xft.dpy);
        }
    }

    /// Show name over the menu slot (None: no label, the real menu shows).
    fn set_label(&mut self, slot: u32, name: Option<String>) {
        let Some(name) = name else {
            if let Some(lb) = self.labels.get_mut(&slot) {
                if lb.shown {
                    send(self.c.unmap_window(lb.win));
                    lb.shown = false;
                }
            }
            return;
        };
        let (Ok(ga), Ok(gg)) = (self.c.get_window_attributes(slot), self.c.get_geometry(slot)) else { gone() };
        let (Some(a), Some(g)) = (ok(ga.reply()), ok(gg.reply())) else { return };
        let (width, height) = (g.width as i32, g.height as i32);
        if let Some(lb) = self.labels.get(&slot) {
            if !self.children(slot).contains(&lb.parent) {
                let win = lb.win;
                self.label_win.remove(&win); // the menu plugin was replaced
                self.labels.remove(&slot);
            }
        }
        if !self.labels.contains_key(&slot) {
            // inside the menu plugin's own window: the panel's slot itself manages its children
            let Some(parent) = self.children(slot).into_iter().find(|c| !self.label_win.contains_key(c)) else { return };
            let Ok(win) = self.c.generate_id() else { gone() };
            let aux = CreateWindowAux::new()
                .background_pixel(BAR_BG)
                .border_pixel(0)
                .event_mask(EventMask::ENTER_WINDOW | EventMask::EXPOSURE) // pointer entering, Expose
                .colormap(a.colormap);
            send(self.c.create_window(g.depth, win, parent, 0, 0, width.max(1) as u16, height.max(1) as u16, 0,
                                      WindowClass::INPUT_OUTPUT, a.visual, &aux));
            self.sync();
            if self.xft.is_none() {
                self.xft = Some(Xft::load());
            }
            let (mut color, mut draw) = (XftColor::default(), std::ptr::null_mut());
            if let Some(Some(xft)) = &mut self.xft {
                unsafe {
                    if xft.font.is_none() {
                        let n = CString::new(FONT_NAME).unwrap();
                        xft.font = Some((xft.open_font)(xft.dpy, 0, n.as_ptr()));
                    }
                    let mut xa: XWindowAttributes = std::mem::zeroed();
                    if (xft.get_attributes)(xft.dpy, slot as c_ulong, &mut xa) != 0 {
                        let text = RenderColor { red: 0xE0E0, green: 0xE0E0, blue: 0xE0E0, alpha: 0xFFFF };
                        (xft.color_alloc)(xft.dpy, xa.visual, xa.colormap, &text, &mut color);
                        draw = (xft.draw_create)(xft.dpy, win as c_ulong, xa.visual, xa.colormap);
                    }
                }
            }
            self.labels.insert(slot, Label { win, draw, color, name: None, shown: false, size: (width, height), parent });
            self.label_win.insert(win, slot);
        }
        let lb = self.labels.get_mut(&slot).unwrap();
        if lb.size != (width, height) {
            let aux = ConfigureWindowAux::new().width(width.max(1) as u32).height(height.max(1) as u32);
            send(self.c.configure_window(lb.win, &aux));
            lb.size = (width, height);
        }
        if !lb.shown {
            send(self.c.configure_window(lb.win, &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE)));
            send(self.c.map_window(lb.win));
            lb.shown = true;
        }
        if lb.name.as_deref() != Some(name.as_str()) {
            lb.name = Some(name);
        }
        self.draw_label(slot);
    }

    /// Which screen each slot is on (asked each time: a starting panel moves its windows).
    fn place_slots(&mut self) {
        for i in 0..self.slots.len() {
            let w = self.slots[i].0;
            let m = match self.geometry(w) {
                Some(g) => self.mon_of(g.0 + g.2.div_euclid(2), g.1.max(0)),
                None => 0,
            };
            self.slot_mon.insert(w, m);
        }
    }

    fn apply(&mut self) {
        self.scr = self.scan();
        self.place_slots();
        let act = self.first(self.root, self.a.active).unwrap_or(0);
        let act_mon = self.scr.iter().find(|(_, s)| act != 0 && s.all.contains(&act)).map(|(m, _)| *m);
        for i in 0..self.slots.len() {
            let (w, kind) = self.slots[i];
            let mon = self.slot_mon.get(&w).copied().unwrap_or(0);
            if kind == Kind::Menu {
                if act_mon.is_none() || act_mon == Some(mon) || self.mons.len() < 2 {
                    self.set_label(w, None);
                } else {
                    let top = self.scr.get(&mon).map_or(0, |s| s.top);
                    let name = if top != 0 { self.app_name(top) } else { String::new() };
                    self.set_label(w, Some(name));
                }
                continue;
            }
            let (mx, top) = self.scr.get(&mon).map_or((0, 0), |s| (s.max, s.top));
            let hide = mx == 0 || self.draws_own_buttons(mx) || (top != 0 && self.draws_own_buttons(top));
            if self.hidden.get(&w) != Some(&hide) {
                self.set_hidden(w, hide);
                self.hidden.insert(w, hide);
            }
        }
        self.flush();
    }

    fn activate(&self, w: u32, when: u32) {
        // source: pager (a user request), time, none
        let e = ClientMessageEvent::new(32, w, self.a.active, [2, when, 0, 0, 0]);
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        send(self.c.send_event(false, self.root, mask, e));
        self.flush();
    }

    /// Pointer moved onto a slot: make the right window of that bar's screen active.
    fn entered(&mut self, slot: u32, when: u32) {
        if self.mons.len() < 2 {
            return;
        }
        self.apply(); // be sure we judge the current state
        let mon = self.slot_mon.get(&slot).copied().unwrap_or(0);
        let (smax, stop) = self.scr.get(&mon).map_or((0, 0), |s| (s.max, s.top));
        let act = self.first(self.root, self.a.active).unwrap_or(0);
        if self.kind_of(slot) == Some(Kind::Buttons) {
            if smax != 0 && smax != self.top_max_all && smax != act {
                self.activate(smax, when);
            }
        } else {
            let g = if act != 0 { self.geometry(act) } else { None };
            if g.is_some_and(|g| self.center_mon(g) == mon) {
                return; // the active app is already on this screen
            }
            if stop != 0 && stop != act {
                self.activate(stop, when);
            }
        }
    }

    /// (Re)find the slots and their screens; listen for the pointer entering and removal.
    fn look_for_slots(&mut self) {
        self.names = None; // apps may have been installed meanwhile
        let found = self.find_slots();
        for &(w, _) in &found {
            if self.kind_of(w).is_none() {
                self.select(w, EventMask::ENTER_WINDOW | EventMask::STRUCTURE_NOTIFY);
                // the bar itself: hear when it moves (e.g. while starting)
                let mut p = self.parent_of(w);
                while p != 0 && p != self.root {
                    self.select(p, EventMask::STRUCTURE_NOTIFY);
                    p = self.parent_of(p);
                }
            }
        }
        self.slots = found;
        let slots: HashSet<u32> = self.slots.iter().map(|s| s.0).collect();
        self.hidden.retain(|w, _| slots.contains(w));
        self.sync();
        self.apply();
    }

    /// Put the buttons back and exit.
    fn quit(&self) -> ! {
        for &(w, kind) in &self.slots {
            if kind == Kind::Buttons {
                self.set_hidden(w, false);
            }
        }
        std::process::exit(0)
    }

    /// Wait for X input (true) or the timeout (false; None waits for ever). A signal quits.
    fn wait(&self, secs: Option<f64>) -> bool {
        let ts = secs.map(|s| {
            let d = Duration::from_secs_f64(s);
            libc::timespec { tv_sec: d.as_secs() as _, tv_nsec: d.subsec_nanos() as _ }
        });
        let mut fds = [
            libc::pollfd { fd: self.sigfd, events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: self.c.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        let tp = ts.as_ref().map_or(std::ptr::null(), |t| t as *const _);
        let r = unsafe { libc::ppoll(fds.as_mut_ptr(), 2, tp, std::ptr::null()) };
        if r < 0 {
            return true; // interrupted: just look again
        }
        if fds[0].revents != 0 {
            self.quit();
        }
        fds[1].revents != 0
    }

    fn run(&mut self) -> ! {
        self.mons = self.monitors();
        self.select(self.root, EventMask::PROPERTY_CHANGE);
        self.look_for_slots();
        // after a slot vanished: look for the new ones for a while
        let mut search_until = Instant::now();
        let mut want = self.slots.len(); // how many slots a complete panel has
        let root_atoms = [self.a.active, self.a.stacking, self.a.cur_desk];
        let win_atoms = [self.a.wm_state, self.a.wm_desk, self.a.motif];
        let mut queued: Option<Event> = None;
        loop {
            self.flush();
            if queued.is_none() {
                queued = match self.c.poll_for_event() {
                    Ok(e) => e,
                    Err(_) => gone(),
                };
            }
            if queued.is_none() {
                let wait = if self.slots.len() < want.max(1) {
                    // panel (re)starting: look again quickly for a while, slowly otherwise
                    Some(if Instant::now() < search_until { 0.5 } else { 5.0 })
                } else {
                    None
                };
                if !self.wait(wait) {
                    self.look_for_slots();
                    want = want.max(self.slots.len());
                }
                continue;
            }
            let (mut changed, mut enter) = (false, None);
            while let Some(ev) = queued.take().or_else(|| match self.c.poll_for_event() {
                Ok(e) => e,
                Err(_) => gone(),
            }) {
                match ev {
                    Event::PropertyNotify(p) => {
                        if (p.window == self.root && root_atoms.contains(&p.atom))
                            || (p.window != self.root && win_atoms.contains(&p.atom))
                        {
                            changed = true;
                        }
                    }
                    Event::ConfigureNotify(_) => changed = true, // a window moved, maybe to the other screen
                    Event::EnterNotify(e) => {
                        let win = self.label_win.get(&e.event).copied().unwrap_or(e.event);
                        if self.kind_of(win).is_some() {
                            enter = Some((win, e.time));
                        }
                    }
                    Event::Expose(e) => {
                        if let Some(&slot) = self.label_win.get(&e.window) {
                            self.draw_label(slot);
                        }
                    }
                    Event::DestroyNotify(e) => {
                        if self.kind_of(e.window).is_some() {
                            // panel restarting: its new slots may even reuse these window ids
                            want = want.max(self.slots.len());
                            self.slots.clear();
                            self.hidden.clear();
                            self.labels.clear(); // our labels went with it
                            self.label_win.clear();
                            search_until = Instant::now() + Duration::from_secs(30);
                        }
                        self.watched.remove(&e.window);
                    }
                    Event::RandrScreenChangeNotify(_) => {
                        // screens added, removed or moved
                        self.mons = self.monitors();
                        // a screen (and its bar) may have gone: count the slots afresh
                        self.look_for_slots();
                        want = self.slots.len();
                    }
                    _ => {}
                }
            }
            if changed {
                self.apply();
            }
            if let Some((w, t)) = enter {
                self.entered(w, t);
            }
        }
    }
}

/// Python's str.title(): a letter after a letter is lower case, any other letter upper case.
fn title(s: &str) -> String {
    let mut out = String::new();
    let mut prev = false;
    for c in s.chars() {
        let cased = c.is_lowercase() || c.is_uppercase();
        if cased {
            if prev {
                out.extend(c.to_lowercase());
            } else {
                out.extend(c.to_uppercase());
            }
        } else {
            out.push(c);
        }
        prev = cased;
    }
    out
}

/// {lowercase WM class or desktop file name: app name} from the installed .desktop files.
fn app_names() -> HashMap<String, String> {
    let mut out = HashMap::new();
    let home = std::env::var("HOME").unwrap_or_default();
    let mut dirs = vec![format!("{home}/.local/share/applications")];
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    dirs.extend(data.split(':').map(|d| if d.is_empty() { "applications".into() } else { format!("{}/applications", d.trim_end_matches('/')) }));
    for d in dirs.iter().rev() {
        // the user's own files win
        let Ok(files) = std::fs::read_dir(d) else { continue };
        for f in files.flatten() {
            let fname = f.file_name().to_string_lossy().into_owned();
            let Some(stem) = fname.strip_suffix(".desktop") else { continue };
            let Ok(bytes) = std::fs::read(f.path()) else { continue };
            let text = String::from_utf8_lossy(&bytes);
            let (mut name, mut wmc, mut sect): (Option<&str>, Option<&str>, Option<&str>) = (None, None, None);
            for line in text.split(['\n', '\r']) {
                let line = line.trim();
                if line.starts_with('[') {
                    sect = Some(line);
                } else if sect == Some("[Desktop Entry]") {
                    if let Some(n) = line.strip_prefix("Name=") {
                        name.get_or_insert(n);
                    } else if let Some(c) = line.strip_prefix("StartupWMClass=") {
                        wmc = Some(c);
                    }
                }
            }
            if let Some(name) = name.filter(|n| !n.is_empty()) {
                out.insert(stem.to_lowercase(), name.to_string());
                if let Some(c) = wmc.filter(|c| !c.is_empty()) {
                    out.insert(c.to_lowercase(), name.to_string());
                }
            }
        }
    }
    out
}

fn main() {
    // SIGTERM, SIGINT and SIGHUP put the buttons back before exiting
    let sigfd = unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, s);
        }
        libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK)
    };
    let Ok((c, n)) = RustConnection::connect(None) else {
        eprintln!("topbar-buttons-filter: no display");
        std::process::exit(1)
    };
    let s = &c.setup().roots[n];
    let (root, full) = (s.root, (0, 0, s.width_in_pixels as i32, s.height_in_pixels as i32));
    let names = [
        "_NET_ACTIVE_WINDOW", "_NET_CLIENT_LIST_STACKING", "_NET_CURRENT_DESKTOP", "_NET_WM_STATE", "_NET_WM_DESKTOP",
        "_NET_WM_WINDOW_TYPE", "_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_MAXIMIZED_HORZ", "_NET_WM_STATE_HIDDEN",
        "_NET_WM_WINDOW_TYPE_NORMAL", "_MOTIF_WM_HINTS",
    ];
    let cookies: Vec<_> = names.iter().map(|n| c.intern_atom(false, n.as_bytes())).collect();
    let mut v = vec![];
    for ck in cookies {
        match ck.map_err(ReplyError::from).and_then(|ck| ck.reply()) {
            Ok(r) => v.push(r.atom),
            Err(_) => gone(),
        }
    }
    let a = Atoms {
        active: v[0], stacking: v[1], cur_desk: v[2], wm_state: v[3], wm_desk: v[4], wm_type: v[5],
        max_v: v[6], max_h: v[7], hidden: v[8], type_normal: v[9], motif: v[10],
    };
    let rt = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    if let Err(e) = std::fs::write(format!("{rt}/topbar-buttons-filter.pid"), std::process::id().to_string()) {
        eprintln!("topbar-buttons-filter: {e}");
        std::process::exit(1);
    }
    if c.extension_information(randr::X11_EXTENSION_NAME).ok().flatten().is_some() {
        send(c.randr_select_input(root, randr::NotifyMask::SCREEN_CHANGE));
    }
    let _ = c.extension_information(shape::X11_EXTENSION_NAME);
    let mut app = App {
        c, root, a, full, mons: vec![full], sigfd, slots: vec![], slot_mon: HashMap::new(), hidden: HashMap::new(),
        watched: HashSet::new(), scr: HashMap::new(), top_max_all: 0, labels: HashMap::new(),
        label_win: HashMap::new(), names: None, xft: None,
    };
    app.run()
}
