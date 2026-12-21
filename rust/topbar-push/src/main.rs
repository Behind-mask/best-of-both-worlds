//! topbar-push: when the auto-hiding top bar slides in, push maximized windows down so the
//! bar doesn't cover them; when it hides again, let them use the full screen.
//!
//! How: an invisible helper window reserves ("struts") the top strip only while the bar is
//! visible. The window manager then re-fits maximized windows by itself. It also fades the
//! bar in when it appears and out while it slides away (the panel itself just pops in;
//! moving it ourselves makes it fight back, fading doesn't).
//!
//! Immersive browser mode (macOS full-screen style): windows marked with the
//! `_TOPBAR_IMMERSIVE` property (set by `immersive-toggle`, Super+Ctrl+F) sit with their
//! toolbar tucked above the screen; when the bar appears they slide down with it, showing
//! tabs, address bar and bookmarks; they stay while the pointer is on the toolbar.
//!
//! Event-driven (sleeps until the bar moves), so it uses no CPU while idle. With more than
//! one screen each screen has its own top bar; each one only pushes the windows on its own
//! screen (one reserved strip per bar, covering that screen only).
//!
//! The same program as the Python `topbar-push` it replaces, step for step: plain X11
//! (x11rb), no toolkit. X errors (windows vanishing under us, say when the panel restarts)
//! are ignored, as the Python one did with its error handler.

use std::collections::HashSet;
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

type Mon = (i32, i32, i32, i32); // x, y, width, height

const SHOW_MS: f64 = 220.0;
const HIDE_MS: f64 = 180.0;
const VIEWABLE: MapState = MapState::VIEWABLE;
const ALL_DESKTOPS: u32 = 0xFFFF_FFFF;

/// Browsers' toolbar heights, by a part of their instance name (checked in this order).
const TOOLBAR: [(&str, i64); 7] = [
    ("brave", 115),
    ("chrom", 115),
    ("google-chrome", 115),
    ("vivaldi", 115),
    ("microsoft-edge", 115),
    ("opera", 115),
    ("firefox", 110),
];

fn gone() -> ! {
    eprintln!("topbar-push: lost the connection to the X server");
    std::process::exit(1)
}

/// A reply, or None for an X error; a broken connection ends the program (as Xlib does).
fn ok<T>(r: Result<T, ReplyError>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(ReplyError::X11Error(_)) => None,
        Err(ReplyError::ConnectionError(_)) => gone(),
    }
}

/// Send a request whose errors don't matter.
fn send(r: Result<VoidCookie<'_, RustConnection>, ConnectionError>) {
    match r {
        Ok(c) => c.ignore_error(),
        Err(_) => gone(),
    }
}

struct Atoms {
    cardinal: u32,
    strut: u32,
    strut_p: u32,
    opacity: u32,
    client_list: u32,
    wm_state: u32,
    cur_desk: u32,
    wm_desk: u32,
    max_v: u32,
    max_h: u32,
    hidden: u32,
    fullscreen: u32,
    immersive: u32,
    win_type: u32,
    type_normal: u32,
    type_dock: u32,
    skip_taskbar: u32,
    skip_pager: u32,
    below: u32,
}

#[derive(Clone, Copy, Default)]
struct Attr {
    width: i32,
    height: i32,
    viewable: bool,
}

struct Bar {
    win: u32,
    h: i32,
    mon: Mon,
    helper: u32,
    current: Option<i32>,
    shown: bool,
    /// immersive toolbar kept down (bar gone, pointer on the toolbar)
    hold: bool,
    hold_since: Option<Instant>,
}

struct X {
    c: RustConnection,
    root: u32,
    a: Atoms,
    mons: Vec<Mon>,
    full: Mon,
    sigfd: i32,
    rescan: bool,
    /// when to look for bars again after a screen change
    late_scans: Vec<Instant>,
    watched: [u32; 4],
}

impl X {
    fn flush(&self) {
        if self.c.flush().is_err() {
            gone()
        }
    }

    /// Sleep, ending the program cleanly if asked to stop meanwhile.
    fn nap(&self, bars: &mut Vec<(u32, Bar)>, secs: f64) {
        self.wait_fds(bars, false, secs);
    }

    /// Wait up to `secs` for a signal (handled: we exit) or, with `x`, X input.
    /// True when X input is ready.
    fn wait_fds(&self, bars: &mut Vec<(u32, Bar)>, x: bool, secs: f64) -> bool {
        let deadline = Instant::now() + Duration::from_secs_f64(secs.max(0.0));
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let ts = libc::timespec { tv_sec: left.as_secs() as _, tv_nsec: left.subsec_nanos() as _ };
            let mut fds = [
                libc::pollfd { fd: self.sigfd, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: self.c.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 },
            ];
            let n = if x { 2 } else { 1 };
            let r = unsafe { libc::ppoll(fds.as_mut_ptr(), n, &ts, std::ptr::null()) };
            if r < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return false;
            }
            if fds[0].revents != 0 {
                self.restore(bars);
                std::process::exit(0);
            }
            return x && fds[1].revents != 0;
        }
    }

    fn children(&self, w: u32) -> (Vec<u32>, u32) {
        match self.c.query_tree(w).map_err(ReplyError::from).and_then(|c| c.reply()) {
            Ok(r) => (r.children, r.parent),
            Err(e) => {
                ok::<()>(Err(e));
                (vec![], 0)
            }
        }
    }

    /// The active screens (the whole desktop if XRandR fails).
    fn monitors(&self) -> Vec<Mon> {
        let r = self.c.randr_get_monitors(self.root, true).map_err(ReplyError::from).and_then(|c| c.reply());
        let out: Vec<Mon> = match r {
            Ok(r) => r.monitors.iter().map(|m| (m.x as i32, m.y as i32, m.width as i32, m.height as i32)).collect(),
            Err(e) => {
                ok::<()>(Err(e));
                vec![]
            }
        };
        if out.is_empty() { vec![self.full] } else { out }
    }

    /// The screen containing point (x, y), else the first one.
    fn mon_at(&self, x: i64, y: i64) -> Mon {
        for &m in &self.mons {
            let (mx, my, mw, mh) = (m.0 as i64, m.1 as i64, m.2 as i64, m.3 as i64);
            if mx <= x && x < mx + mw && my <= y && y < my + mh {
                return m;
            }
        }
        self.mons[0]
    }

    fn abs_xy(&self, w: u32) -> (i32, i32) {
        let r = self.c.translate_coordinates(w, self.root, 0, 0).map_err(ReplyError::from).and_then(|c| c.reply());
        match ok(r) {
            Some(r) => (r.dst_x as i32, r.dst_y as i32),
            None => (0, 0),
        }
    }

    fn abs_y(&self, w: u32) -> i32 {
        self.abs_xy(w).1
    }

    /// XGetWindowAttributes: the map state and size, None if the window is gone.
    fn attr(&self, w: u32) -> Option<Attr> {
        let (Ok(a), Ok(g)) = (self.c.get_window_attributes(w), self.c.get_geometry(w)) else { gone() };
        let a = ok(a.reply())?;
        let g = ok(g.reply())?;
        Some(Attr { width: g.width as i32, height: g.height as i32, viewable: a.map_state == VIEWABLE })
    }

    /// XGetClassHint's res_name (None when WM_CLASS is missing or not a string).
    fn instance(&self, w: u32) -> Option<Vec<u8>> {
        let r = self.c.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 2048);
        let r = ok(r.map_err(ReplyError::from).and_then(|c| c.reply()))?;
        if r.type_ != u32::from(AtomEnum::STRING) || r.format != 8 {
            return None;
        }
        Some(r.value.split(|&b| b == 0).next().unwrap_or(&[]).to_vec())
    }

    fn prop_list(&self, w: u32, atom: u32) -> Vec<u32> {
        let r = self.c.get_property(false, w, atom, AtomEnum::ANY, 0, 4096);
        match ok(r.map_err(ReplyError::from).and_then(|c| c.reply())) {
            Some(r) if r.type_ != 0 => match r.format {
                32 => r.value32().map(|v| v.collect()).unwrap_or_default(),
                16 => r.value16().map(|v| v.map(u32::from).collect()).unwrap_or_default(),
                _ => r.value.iter().map(|&b| b as u32).collect(),
            },
            _ => vec![],
        }
    }

    fn set32(&self, w: u32, prop: u32, ty: u32, v: &[u32]) {
        send(self.c.change_property32(PropMode::REPLACE, w, prop, ty, v));
    }

    fn delete(&self, w: u32, prop: u32) {
        send(self.c.delete_property(w, prop));
    }

    fn select(&self, w: u32, mask: EventMask) {
        send(self.c.change_window_attributes(w, &ChangeWindowAttributesAux::new().event_mask(mask)));
    }

    fn move_win(&self, w: u32, x: i64, y: i64) {
        send(self.c.configure_window(w, &ConfigureWindowAux::new().x(x as i32).y(y as i32)));
    }

    fn move_resize(&self, w: u32, x: i64, y: i64, width: i64, height: i64) {
        let aux = ConfigureWindowAux::new().x(x as i32).y(y as i32).width(width as u32).height(height as u32);
        send(self.c.configure_window(w, &aux));
    }

    fn sync(&self) {
        if let Err(ReplyError::ConnectionError(_)) = self.c.sync() {
            gone()
        }
    }

    /// (pointer y on the whole desktop, button 1 down)
    fn pointer(&self) -> (i32, bool) {
        let r = self.c.query_pointer(self.root).map_err(ReplyError::from).and_then(|c| c.reply());
        match ok(r) {
            Some(r) => (r.root_y as i32, u16::from(r.mask) & u16::from(KeyButMask::BUTTON1) != 0),
            None => (0, false),
        }
    }

    fn set_opacity(&self, win: u32, f: f64) {
        if f >= 1.0 {
            self.delete(win, self.a.opacity); // fully opaque = no property
        } else {
            self.set32(win, self.a.opacity, self.a.cardinal, &[(f.max(0.0) * 4294967295.0) as u32]);
        }
        self.flush();
    }

    /// Ask the window manager to un-maximize w.
    fn unmaximize(&self, w: u32) {
        let a = &self.a;
        let e = ClientMessageEvent::new(32, w, a.wm_state, [0, a.max_v, a.max_h, 2, 0]);
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        send(self.c.send_event(false, self.root, mask, e));
        self.sync();
    }

    /// (height, screen) when w is a screen-wide top bar, else None.
    fn is_top_bar(&self, w: u32) -> Option<(i32, Mon)> {
        if self.instance(w)? != b"xfce4-panel" {
            return None;
        }
        let a = self.attr(w)?;
        if !(16..=60).contains(&a.height) {
            return None; // not the 3px trigger strip or the dock
        }
        if !a.viewable {
            // hidden panel (its screen is off or mirrored): following it would drop and
            // re-find it every second, refitting all windows
            return None;
        }
        let (x, y) = self.abs_xy(w);
        // as wide as its screen and at the screen's top (shown) or tucked above it (hidden)
        self.mons.iter().find(|m| a.width == m.2 && x == m.0 && y <= m.1 + 4).map(|&m| (a.height, m))
    }

    /// [(panel window, its frame, height, screen)] for every screen's top bar.
    fn find_bars(&self) -> Vec<(u32, u32, i32, Mon)> {
        let mut out = vec![];
        for t in self.children(self.root).0 {
            if let Some((h, m)) = self.is_top_bar(t) {
                out.push((t, self.root, h, m));
                continue;
            }
            for c in self.children(t).0 {
                if let Some((h, m)) = self.is_top_bar(c) {
                    out.push((c, t, h, m));
                }
            }
        }
        out
    }

    /// Invisible window that holds one bar's reserved strip. It must sit on the bar's own
    /// screen: the window manager applies a strip only to the screen its window is on.
    fn new_helper(&self, mon: Mon) -> u32 {
        let Ok(helper) = self.c.generate_id() else { gone() };
        let aux = CreateWindowAux::new().background_pixel(0).border_pixel(0);
        send(self.c.create_window(0, helper, self.root, mon.0 as i16, mon.1 as i16, 1, 1, 0,
                                  WindowClass::INPUT_OUTPUT, 0, &aux));
        send(self.c.change_property8(PropMode::REPLACE, helper, AtomEnum::WM_NAME, AtomEnum::STRING, b"topbar-push"));
        // no visible pixels, and never takes clicks
        for kind in [shape::SK::BOUNDING, shape::SK::INPUT] {
            send(self.c.shape_rectangles(shape::SO::SET, kind, ClipOrdering::UNSORTED, helper, 0, 0, &[]));
        }
        let a = &self.a;
        self.set32(helper, a.win_type, AtomEnum::ATOM.into(), &[a.type_dock]);
        self.set32(helper, a.wm_state, AtomEnum::ATOM.into(), &[a.skip_taskbar, a.skip_pager, a.below]);
        helper
    }

    fn new_bar(&self, win: u32, h: i32, mon: Mon) -> Bar {
        let mut b = Bar { win, h, mon, helper: self.new_helper(mon), current: None, shown: false, hold: false, hold_since: None };
        self.set_strut(&mut b, 0);
        send(self.c.map_window(b.helper));
        self.flush();
        b
    }

    fn set_strut(&self, b: &mut Bar, top: i32) {
        if b.current == Some(top) {
            return;
        }
        b.current = Some(top);
        let (mx, my, mw, _) = b.mon;
        let t = if top != 0 { (my + top) as u32 } else { 0 };
        let (x0, x1) = if top != 0 { (mx as u32, (mx + mw - 1) as u32) } else { (0, 0) };
        self.set32(b.helper, self.a.strut, self.a.cardinal, &[0, 0, t, 0]);
        self.set32(b.helper, self.a.strut_p, self.a.cardinal, &[0, 0, t, 0, 0, 0, 0, 0, x0, x1, 0, 0]);
        self.flush();
    }

    /// Is window w (mostly) on this bar's screen?
    fn owns(&self, b: &Bar, w: u32) -> bool {
        let Some(a) = self.attr(w) else { return false };
        let (x, y) = self.abs_xy(w);
        self.mon_at(x as i64 + (a.width / 2) as i64, y.max(0) as i64 + 1) == b.mon
    }

    fn drop_bar(&self, b: &Bar) {
        self.set_opacity(b.win, 1.0);
        send(self.c.destroy_window(b.helper));
        self.flush();
    }

    /// Never leave the bar invisible or the top strip reserved when we exit.
    fn restore(&self, bars: &[(u32, Bar)]) {
        for (_, b) in bars {
            self.drop_bar(b);
        }
        let _ = self.c.flush();
    }

    fn current_desktop(&self) -> u32 {
        self.prop_list(self.root, self.a.cur_desk).first().copied().unwrap_or(0)
    }

    fn on_desktop(&self, w: u32, cur: u32) -> bool {
        let d = self.prop_list(w, self.a.wm_desk).first().copied().unwrap_or(cur);
        d == cur || d == ALL_DESKTOPS
    }

    /// [(window, toolbar height)] for immersive windows on this workspace and bar's screen.
    fn immersive_windows(&self, b: &Bar) -> Vec<(u32, i64)> {
        let cur = self.current_desktop();
        let mut out = vec![];
        for w in self.prop_list(self.root, self.a.client_list) {
            let v = self.prop_list(w, self.a.immersive);
            if v.is_empty() {
                continue;
            }
            let st = self.prop_list(w, self.a.wm_state);
            if st.contains(&self.a.fullscreen) {
                // real full screen (e.g. F11): no longer immersive
                self.delete(w, self.a.immersive);
                continue;
            }
            if st.contains(&self.a.max_v) || st.contains(&self.a.hidden) {
                continue; // maximized by the window manager: watch_immersive() handles it
            }
            if self.on_desktop(w, cur) && self.owns(b, w) {
                out.push((w, v[0] as i64));
            }
        }
        out
    }

    /// Maximized windows on bar's screen and the current workspace.
    fn maximized_on(&self, b: &Bar) -> Vec<u32> {
        let cur = self.current_desktop();
        let mut out = vec![];
        for w in self.prop_list(self.root, self.a.client_list) {
            let st = self.prop_list(w, self.a.wm_state);
            if st.contains(&self.a.max_v) && !st.contains(&self.a.hidden)
                && self.prop_list(w, self.a.immersive).is_empty()
                && self.on_desktop(w, cur) && self.owns(b, w)
            {
                out.push(w);
            }
        }
        out
    }
}

/// The instance names of remembered immersive apps (~/.config/immersive-apps).
fn remembered() -> HashSet<String> {
    let home = std::env::var("HOME").unwrap_or_default();
    match std::fs::read(format!("{home}/.config/immersive-apps")) {
        Ok(b) => String::from_utf8_lossy(&b).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect(),
        Err(_) => HashSet::new(),
    }
}

struct App {
    x: X,
    bars: Vec<(u32, Bar)>,
}

impl App {
    fn nap(&mut self, secs: f64) {
        self.x.nap(&mut self.bars, secs);
    }

    /// Change bar i's reserved strip and wait (at most `limit` s) until the maximized windows
    /// on its screen have moved. Heavy apps (browsers, Electron) shrink first, move later.
    fn strut_and_settle(&mut self, i: usize, top: i32, limit: f64) {
        let max = self.x.maximized_on(&self.bars[i].1);
        let mut y0: Vec<(u32, i32)> = max.into_iter().map(|w| (w, self.x.abs_y(w))).collect();
        self.x.set_strut(&mut self.bars[i].1, top);
        let t0 = Instant::now();
        while !y0.is_empty() && t0.elapsed().as_secs_f64() < limit {
            self.nap(0.005);
            y0.retain(|&(w, y)| self.x.abs_y(w) == y);
        }
    }

    /// Maximized apps step once (via the reserved strip); immersive windows SLIDE (moving a
    /// window is cheap, it isn't redrawn); the bar fades. A maximized app only jumps while
    /// the bar is fully visible, so the strip it leaves is always covered: showing
    /// (strut_last), the bar fades in first and then apps step down under it; hiding, apps
    /// step up under the bar first and then it fades out.
    #[allow(clippy::too_many_arguments)]
    fn animate(&mut self, i: usize, win: Option<u32>, op_from: f64, op_to: f64, st_to: i32, ms: f64,
               moves: Vec<(u32, i64)>, strut_last: bool) {
        let (mx, my) = (self.bars[i].1.mon.0, self.bars[i].1.mon.1);
        if !strut_last {
            self.strut_and_settle(i, st_to, 0.1);
        }
        let moves: Vec<(u32, f64, f64)> =
            moves.into_iter().map(|(w, y1)| (w, self.x.abs_y(w) as f64, (my as i64 + y1) as f64)).collect();
        let t0 = Instant::now();
        loop {
            let t = (t0.elapsed().as_secs_f64() * 1000.0 / ms).min(1.0);
            let e = 1.0 - (1.0 - t).powi(3); // ease-out
            if let Some(win) = win {
                self.x.set_opacity(win, op_from + (op_to - op_from) * e);
            }
            for &(w, y0, y1) in &moves {
                self.x.move_win(w, mx as i64, (y0 + (y1 - y0) * e).round_ties_even() as i64);
            }
            self.x.flush();
            if t >= 1.0 {
                break;
            }
            self.nap(1.0 / 60.0); // one step per screen refresh
        }
        if strut_last {
            self.x.set_strut(&mut self.bars[i].1, st_to);
        }
    }

    /// Follow bar i: false when it is gone or changed (look again).
    fn step(&mut self, i: usize) -> bool {
        let x = &self.x;
        let b = &self.bars[i].1;
        match x.attr(b.win) {
            Some(a) if a.viewable && a.width == b.mon.2 => {}
            _ => return false, // panel restarted, unmapped or resized: look again
        }
        let y = x.abs_y(b.win);
        let top = b.mon.1;
        let (win, h) = (b.win, b.h);
        if !b.shown && y >= top {
            // bar just popped in: fade it in, maximized apps step down, immersive ones slide down
            let moves = x.immersive_windows(b).into_iter().map(|(w, _)| (w, h as i64)).collect();
            let b = &mut self.bars[i].1;
            b.shown = true;
            b.hold = false;
            self.animate(i, Some(win), 0.0, 1.0, h, SHOW_MS, moves, true);
        } else if b.shown && y < top {
            // bar started hiding: keep an immersive toolbar down if the pointer is on it
            let imm = x.immersive_windows(b);
            let py = (x.pointer().0 - top) as i64;
            let keep: Vec<(u32, i64)> = imm.iter().copied().filter(|&(_, t)| py < t + h as i64).collect();
            let mut moves: Vec<(u32, i64)> = keep.iter().map(|&(w, _)| (w, 0)).collect();
            moves.extend(imm.iter().filter(|p| !keep.contains(p)).map(|&(w, t)| (w, -t)));
            let b = &mut self.bars[i].1;
            b.shown = false;
            b.hold = !keep.is_empty();
            b.hold_since = None;
            self.animate(i, Some(win), 1.0, 0.0, 0, HIDE_MS, moves, false);
        } else if b.hold && !b.shown {
            // toolbar is down without the bar: tuck it away once the pointer leaves it
            let imm = x.immersive_windows(b);
            let py = (x.pointer().0 - top) as i64;
            let b = &mut self.bars[i].1;
            if imm.is_empty() {
                b.hold = false;
            } else if imm.iter().all(|&(_, t)| py > t + 10) {
                let since = *b.hold_since.get_or_insert_with(Instant::now);
                if since.elapsed().as_secs_f64() > 0.35 {
                    b.hold = false;
                    let moves = imm.iter().map(|&(w, t)| (w, -t)).collect();
                    self.animate(i, None, 0.0, 0.0, 0, HIDE_MS, moves, false);
                }
            } else {
                b.hold_since = None;
            }
        }
        true
    }

    /// Immersive windows that the window manager maximized (xfwm4 'tile on move' maximizes
    /// a window dragged to the top edge; Alt+F10 does too). Put them straight back into
    /// immersive mode once the mouse button is released. Leaving immersive mode is
    /// Super+Ctrl+F only.
    fn watch_immersive(&mut self) {
        let a_imm = self.x.a.immersive;
        for w in self.x.prop_list(self.x.root, self.x.a.client_list) {
            if self.x.prop_list(w, a_imm).is_empty() {
                continue;
            }
            self.x.select(w, EventMask::PROPERTY_CHANGE); // wake up when its state changes
            let st = self.x.prop_list(w, self.x.a.wm_state);
            let a = &self.x.a;
            if !st.contains(&a.max_v) || st.contains(&a.fullscreen) || st.contains(&a.hidden) || self.x.pointer().1 {
                continue;
            }
            let t = self.x.prop_list(w, a_imm).first().copied().unwrap_or(0) as i64;
            self.x.unmaximize(w); // remove maximized
            self.nap(0.15); // let the window manager un-maximize first
            let x = &self.x;
            let b = self.bars.iter().map(|(_, b)| b).find(|b| x.owns(b, w));
            let a = x.attr(w).unwrap_or_default();
            let (wx, wy) = x.abs_xy(w);
            let (mx, my, mw, mh) = x.mon_at(wx as i64 + (a.width / 2) as i64, wy.max(0) as i64 + 1);
            let y = my as i64 + match b {
                Some(b) if b.shown => b.h as i64,
                Some(b) if b.hold => 0,
                _ => -t,
            };
            x.move_resize(w, mx as i64, y, mw as i64, mh as i64 + t);
            x.flush();
        }
    }

    /// New windows of remembered immersive apps open immersive. True when the window was
    /// handled (made immersive or not eligible).
    fn try_auto_immersive(&mut self, w: u32) -> bool {
        let x = &self.x;
        let a = &x.a;
        if !x.prop_list(w, a.immersive).is_empty() {
            return true;
        }
        let inst: String = match x.instance(w) {
            Some(b) => String::from_utf8_lossy(&b).chars().filter(|&c| c != '\u{FFFD}').collect(),
            None => String::new(),
        };
        if inst.is_empty() || !remembered().contains(&inst) {
            return true;
        }
        let types = x.prop_list(w, a.win_type);
        if !types.is_empty() && !types.contains(&a.type_normal) {
            return true;
        }
        let st = x.prop_list(w, a.wm_state);
        if st.contains(&a.fullscreen) || st.contains(&a.hidden) {
            return false;
        }
        let Some(at) = x.attr(w).filter(|at| at.viewable) else { return false };
        let (wx, wy) = x.abs_xy(w);
        let (mx, my, mw, mh) = x.mon_at(wx as i64 + (at.width / 2) as i64, wy.max(0) as i64 + (at.height / 2) as i64);
        let big = st.contains(&a.max_v)
            || (at.width as f64 >= mw as f64 * 0.9 && at.height as f64 >= mh as f64 * 0.8);
        if !big {
            return false; // small pop-up (or not sized yet): leave it
        }
        let low = inst.to_lowercase();
        let t = TOOLBAR.iter().find(|(k, _)| low.contains(k)).map(|&(_, v)| v).unwrap_or(115);
        let (cardinal, immersive) = (a.cardinal, a.immersive);
        x.unmaximize(w);
        self.nap(0.15);
        let x = &self.x;
        x.move_resize(w, mx as i64, my as i64 - t, mw as i64, mh as i64 + t);
        x.set32(w, immersive, cardinal, &[t as u32]);
        x.flush();
        self.nap(0.3);
        let x = &self.x;
        x.move_resize(w, mx as i64, my as i64 - t, mw as i64, mh as i64 + t);
        x.flush();
        true
    }

    /// Sleep until something that matters happens, or the timeout passes. Root and
    /// immersive-window property changes come often (titles, user time, stacking...); only
    /// the few properties we use wake the main loop.
    fn wait_for_change(&mut self, timeout: f64) {
        let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
        loop {
            self.x.flush();
            let mut relevant = false;
            loop {
                let ev = match self.x.c.poll_for_event() {
                    Ok(Some(ev)) => ev,
                    Ok(None) => break,
                    Err(_) => gone(),
                };
                match ev {
                    Event::RandrScreenChangeNotify(_) => {
                        self.x.rescan = true; // screens plugged, unplugged or rearranged
                        // panels show or hide a moment after the screens change: look again then
                        let now = Instant::now();
                        self.x.late_scans = vec![now + Duration::from_secs(2), now + Duration::from_secs(5)];
                        relevant = true;
                    }
                    Event::PropertyNotify(p) => relevant |= self.x.watched.contains(&p.atom),
                    Event::Error(_) => {}
                    _ => relevant = true, // bar/frame moved or (un)mapped
                }
            }
            if relevant {
                return;
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !self.x.wait_fds(&mut self.bars, true, left.as_secs_f64()) {
                return;
            }
        }
    }

    fn run(&mut self) -> ! {
        let mut known_clients: HashSet<u32> = HashSet::new();
        let mut pending: Vec<(u32, Instant)> = vec![]; // new window, first seen
        loop {
            // new windows of remembered immersive apps (checked for a few seconds while they settle)
            let list = self.x.prop_list(self.x.root, self.x.a.client_list);
            let clients: HashSet<u32> = list.iter().copied().collect();
            for &w in &list {
                if !known_clients.contains(&w) && !pending.iter().any(|p| p.0 == w) {
                    pending.push((w, Instant::now()));
                }
            }
            known_clients = clients.clone();
            while self.x.late_scans.first().is_some_and(|&t| Instant::now() >= t) {
                self.x.late_scans.remove(0);
                self.x.rescan = true;
            }
            if self.x.rescan || self.bars.is_empty() {
                self.x.rescan = false;
                self.x.mons = self.x.monitors();
                let found = self.x.find_bars();
                let mut k = 0;
                while k < self.bars.len() {
                    let (w, ref b) = self.bars[k];
                    if !found.iter().any(|f| f.0 == w && f.3 == b.mon) {
                        let (_, b) = self.bars.remove(k);
                        self.x.drop_bar(&b);
                    } else {
                        k += 1;
                    }
                }
                for (win, frame, h, mon) in found {
                    if self.bars.iter().any(|(w, _)| *w == win) {
                        continue;
                    }
                    let mut b = self.x.new_bar(win, h, mon);
                    self.x.select(win, EventMask::STRUCTURE_NOTIFY);
                    if frame != self.x.root {
                        self.x.select(frame, EventMask::STRUCTURE_NOTIFY);
                    }
                    b.shown = self.x.abs_y(win) >= mon.1;
                    self.x.set_opacity(win, if b.shown { 1.0 } else { 0.0 }); // invisible while tucked away
                    let top = if b.shown { h } else { 0 };
                    self.x.set_strut(&mut b, top);
                    self.bars.push((win, b));
                }
            }
            let mut k = 0;
            while k < pending.len() {
                let (w, since) = pending[k];
                if !clients.contains(&w) || since.elapsed().as_secs_f64() > 6.0 || self.try_auto_immersive(w) {
                    pending.remove(k);
                } else {
                    k += 1;
                }
            }
            if self.bars.is_empty() {
                self.nap(2.0);
                continue;
            }
            let mut i = 0;
            while i < self.bars.len() {
                if self.step(i) {
                    i += 1;
                } else {
                    let (_, b) = self.bars.remove(i);
                    self.x.drop_bar(&b);
                    self.x.rescan = true;
                }
            }
            if self.x.rescan {
                self.nap(1.0); // panel restarting: give it a moment
                continue;
            }
            self.watch_immersive();
            // sleep until a bar moves (poll the pointer quickly only while a toolbar is held down)
            let mut wait: f64 = if self.bars.iter().any(|(_, b)| b.hold) { 0.05 } else if !pending.is_empty() { 0.3 } else { 3.0 };
            if let Some(&t) = self.x.late_scans.first() {
                let left = t.saturating_duration_since(Instant::now()).as_secs_f64();
                wait = wait.min(left).max(0.05);
            }
            self.wait_for_change(wait);
        }
    }
}

fn main() {
    // SIGTERM, SIGINT and SIGHUP put the bar and the screen's top strip back, then exit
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
        eprintln!("topbar-push: no display");
        std::process::exit(1)
    };
    let scr = &c.setup().roots[n];
    let (root, full) = (scr.root, (0, 0, scr.width_in_pixels as i32, scr.height_in_pixels as i32));
    let names = [
        "CARDINAL", "_NET_WM_STRUT", "_NET_WM_STRUT_PARTIAL", "_NET_WM_WINDOW_OPACITY", "_NET_CLIENT_LIST",
        "_NET_WM_STATE", "_NET_CURRENT_DESKTOP", "_NET_WM_DESKTOP", "_NET_WM_STATE_MAXIMIZED_VERT",
        "_NET_WM_STATE_MAXIMIZED_HORZ", "_NET_WM_STATE_HIDDEN", "_NET_WM_STATE_FULLSCREEN", "_TOPBAR_IMMERSIVE",
        "_NET_WM_WINDOW_TYPE", "_NET_WM_WINDOW_TYPE_NORMAL", "_NET_WM_WINDOW_TYPE_DOCK",
        "_NET_WM_STATE_SKIP_TASKBAR", "_NET_WM_STATE_SKIP_PAGER", "_NET_WM_STATE_BELOW",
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
        cardinal: v[0], strut: v[1], strut_p: v[2], opacity: v[3], client_list: v[4], wm_state: v[5],
        cur_desk: v[6], wm_desk: v[7], max_v: v[8], max_h: v[9], hidden: v[10], fullscreen: v[11],
        immersive: v[12], win_type: v[13], type_normal: v[14], type_dock: v[15], skip_taskbar: v[16],
        skip_pager: v[17], below: v[18],
    };
    let watched = [a.client_list, a.cur_desk, a.wm_state, a.immersive];
    let x = X { c, root, a, mons: vec![full], full, sigfd, rescan: true, late_scans: vec![], watched };
    if x.c.extension_information(randr::X11_EXTENSION_NAME).ok().flatten().is_some() {
        send(x.c.randr_select_input(root, randr::NotifyMask::SCREEN_CHANGE));
    }
    let _ = x.c.extension_information(shape::X11_EXTENSION_NAME);
    x.select(root, EventMask::PROPERTY_CHANGE); // notice new windows
    x.flush();
    App { x, bars: vec![] }.run()
}
