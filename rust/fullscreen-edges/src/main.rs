//! fullscreen-edges: the top bar and dock work over full-screen apps too (macOS style), in
//! every app.
//!
//! The window manager keeps the focused full-screen window above the top bar and dock, so the
//! pointer never reaches their hidden edge strips and they can't slide in. While a full-screen
//! window is in front, this watches the pointer: resting on the top or bottom edge of that
//! screen moves the focus to the desktop for a moment, which drops the full-screen window under
//! the bars, so they appear. Moving back into the app gives it the focus again (unless you
//! clicked something else meanwhile). Leaves alone apps that hold the pointer (games) and open
//! menus. Sleeps when nothing is full screen; checks the pointer 10 times a second while
//! something is.
//!
//! The same program as the Python `fullscreen-edges` it replaces, on plain X11 (x11rb).

use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::ReplyError;
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::{CURRENT_TIME, NONE};

type Mon = (i32, i32, i32, i32);

/// pixels from the screen edge that count as "at the edge"
const EDGE: i32 = 2;
/// seconds the pointer rests there first (passing by does nothing)
const DWELL: f64 = 0.15;
/// top bar (30) plus a little: below this the pointer is back in the app
const TOP_ZONE: i32 = 45;
/// dock (64) plus its gap
const BOTTOM_ZONE: i32 = 95;
const TICK: Duration = Duration::from_millis(100);

fn gone() -> ! {
    eprintln!("fullscreen-edges: lost the connection to the X server");
    std::process::exit(1)
}

/// A reply, or None for an X error (a window that closes between two calls must not kill us).
fn ok<T>(r: Result<T, ReplyError>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(ReplyError::X11Error(_)) => None,
        Err(ReplyError::ConnectionError(_)) => gone(),
    }
}

struct Atoms {
    active: u32,
    clients: u32,
    state: u32,
    fullscreen: u32,
    hidden: u32,
    wtype: u32,
    desktop: u32,
}

struct X {
    c: RustConnection,
    root: u32,
    full: Mon,
    a: Atoms,
}

impl X {
    fn flush(&self) {
        if self.c.flush().is_err() {
            gone()
        }
    }

    fn prop(&self, w: u32, atom: u32) -> Vec<u32> {
        let r = self.c.get_property(false, w, atom, AtomEnum::ANY, 0, 1024);
        match ok(r.map_err(ReplyError::from).and_then(|c| c.reply())) {
            Some(r) if r.type_ != 0 => match r.format {
                32 => r.value32().map(|v| v.collect()).unwrap_or_default(),
                16 => r.value16().map(|v| v.map(u32::from).collect()).unwrap_or_default(),
                _ => r.value.iter().map(|&b| b as u32).collect(),
            },
            _ => vec![],
        }
    }

    fn active(&self) -> u32 {
        self.prop(self.root, self.a.active).first().copied().unwrap_or(0)
    }

    fn is_fullscreen(&self, w: u32) -> bool {
        let st = if w != 0 { self.prop(w, self.a.state) } else { vec![] };
        st.contains(&self.a.fullscreen) && !st.contains(&self.a.hidden)
    }

    /// Teams' main window and its call pop-ups (the incoming-call toast, a share view).
    fn is_teams(&self, w: u32) -> bool {
        if w == 0 {
            return false;
        }
        let r = self.c.get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256);
        let Some(r) = ok(r.map_err(ReplyError::from).and_then(|c| c.reply())) else { return false };
        let text = r.value.to_ascii_lowercase();
        text.windows(15).any(|s| s == b"teams_for_linux")
    }

    /// The full-screen window the bars are hidden behind. When a Teams pop-up has the focus,
    /// that is the full-screen Teams window beside it (the call or share view), not the pop-up.
    fn fullscreen_window(&self, w: u32) -> u32 {
        if self.is_fullscreen(w) {
            return w;
        }
        if self.is_teams(w) {
            let clients = self.prop(self.root, self.a.clients);
            return clients.into_iter().find(|&t| self.is_teams(t) && self.is_fullscreen(t)).unwrap_or(0);
        }
        0
    }

    /// (x, y, mouse buttons held) — buttons only, not Num Lock and the like.
    fn pointer(&self) -> (i32, i32, u16) {
        let r = self.c.query_pointer(self.root).map_err(ReplyError::from).and_then(|c| c.reply());
        match ok(r) {
            Some(r) => (r.root_x as i32, r.root_y as i32, u16::from(r.mask) & 0x1F00),
            None => (0, 0, 0),
        }
    }

    /// The pointer as above, and the screen it is on: both asked at once (one wait, not two).
    fn pointer_and_screen(&self) -> ((i32, i32, u16), Mon) {
        let (Ok(pc), Ok(mc)) = (self.c.query_pointer(self.root), self.c.randr_get_monitors(self.root, true)) else { gone() };
        let (x, y, buttons) = match ok(pc.reply()) {
            Some(r) => (r.root_x as i32, r.root_y as i32, u16::from(r.mask) & 0x1F00),
            None => (0, 0, 0),
        };
        let mut mons: Vec<Mon> = ok(mc.reply())
            .map(|r| r.monitors.iter().map(|m| (m.x as i32, m.y as i32, m.width as i32, m.height as i32)).collect())
            .unwrap_or_default();
        if mons.is_empty() {
            mons.push(self.full);
        }
        let m = mons.iter().copied().find(|m| m.0 <= x && x < m.0 + m.2 && m.1 <= y && y < m.1 + m.3).unwrap_or(mons[0]);
        ((x, y, buttons), m)
    }

    /// True when some app holds the pointer (a game, an open menu, a drag).
    fn pointer_held(&self) -> bool {
        let r = self.c.grab_pointer(false, self.root, EventMask::NO_EVENT, GrabMode::ASYNC, GrabMode::ASYNC,
                                    NONE, NONE, CURRENT_TIME);
        match ok(r.map_err(ReplyError::from).and_then(|c| c.reply())) {
            Some(g) if g.status == GrabStatus::SUCCESS => {}
            _ => return true,
        }
        match self.c.ungrab_pointer(CURRENT_TIME) {
            Ok(c) => c.ignore_error(),
            Err(_) => gone(),
        }
        self.flush();
        false
    }

    fn activate(&self, w: u32) {
        // source: pager, so the window manager always obeys
        let e = ClientMessageEvent::new(32, w, self.a.active, [2, 0, 0, 0, 0]);
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        match self.c.send_event(false, self.root, mask, e) {
            Ok(c) => c.ignore_error(),
            Err(_) => gone(),
        }
        self.flush();
    }

    fn desktop_window(&self) -> u32 {
        let clients = self.prop(self.root, self.a.clients);
        clients.into_iter().find(|&w| self.prop(w, self.a.wtype).contains(&self.a.desktop)).unwrap_or(0)
    }

    fn select(&self, w: u32) {
        let aux = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        match self.c.change_window_attributes(w, &aux) {
            Ok(c) => c.ignore_error(),
            Err(_) => gone(),
        }
    }

    /// Throw away what has come in (only the waking up matters). True if anything had.
    fn drain(&self) -> bool {
        let mut any = false;
        loop {
            match self.c.poll_for_event() {
                Ok(Some(_)) => any = true,
                Ok(None) => return any,
                Err(_) => gone(),
            }
        }
    }

    /// Sleep until the X server sends something.
    fn wait(&self) {
        self.flush();
        if self.drain() {
            return; // it came in while we were asking for something else
        }
        let mut fd = libc::pollfd { fd: self.c.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        unsafe { libc::poll(&mut fd, 1, -1) };
    }
}

fn main() {
    let Ok((c, n)) = RustConnection::connect(None) else {
        eprintln!("fullscreen-edges: no display");
        std::process::exit(1)
    };
    let s = &c.setup().roots[n];
    let (root, full) = (s.root, (0, 0, s.width_in_pixels as i32, s.height_in_pixels as i32));
    let names = [
        "_NET_ACTIVE_WINDOW", "_NET_CLIENT_LIST", "_NET_WM_STATE", "_NET_WM_STATE_FULLSCREEN",
        "_NET_WM_STATE_HIDDEN", "_NET_WM_WINDOW_TYPE", "_NET_WM_WINDOW_TYPE_DESKTOP",
    ];
    let cookies: Vec<_> = names.iter().map(|n| c.intern_atom(false, n.as_bytes())).collect();
    let mut v = vec![];
    for ck in cookies {
        match ck.map_err(ReplyError::from).and_then(|ck| ck.reply()) {
            Ok(r) => v.push(r.atom),
            Err(_) => gone(),
        }
    }
    let a = Atoms { active: v[0], clients: v[1], state: v[2], fullscreen: v[3], hidden: v[4], wtype: v[5], desktop: v[6] };
    let _ = c.extension_information(randr::X11_EXTENSION_NAME);
    let x = X { c, root, full, a };
    x.select(root);

    // (full-screen window we moved the focus away from, its screen, what got the focus)
    let mut parked: Option<(u32, Mon, u32)> = None;
    let mut since: Option<Instant> = None; // when the pointer arrived at the edge
    let mut watched = 0;
    loop {
        x.drain();
        let w = x.active();
        if w != 0 && w != watched {
            x.select(w); // wake up when it enters or leaves full screen
            watched = w;
        }

        if let Some((fs, (mx, my, mw, mh), desk)) = parked {
            let (px, py, buttons) = x.pointer();
            if (w != desk && w != 0) || !x.is_fullscreen(fs) {
                parked = None; // something else was clicked, or full screen ended
            } else if mx <= px && px < mx + mw && my + TOP_ZONE < py && py < my + mh - BOTTOM_ZONE
                && buttons == 0 && !x.pointer_held()
            {
                x.activate(fs); // back in the app: give it the focus again
                parked = None;
            }
            x.flush();
            std::thread::sleep(TICK);
            continue;
        }

        let fs = x.fullscreen_window(w);
        if fs != 0 {
            let ((px, py, buttons), (mx, my, mw, mh)) = x.pointer_and_screen();
            let at_edge = mx <= px && px < mx + mw && (py < my + EDGE || py >= my + mh - EDGE);
            if at_edge && buttons == 0 {
                let t = *since.get_or_insert_with(Instant::now);
                if t.elapsed().as_secs_f64() >= DWELL && !x.pointer_held() {
                    let desk = x.desktop_window();
                    if desk != 0 {
                        x.activate(desk);
                        parked = Some((fs, (mx, my, mw, mh), desk));
                    }
                    since = None;
                }
            } else {
                since = None;
            }
            x.flush();
            std::thread::sleep(TICK);
            continue;
        }

        since = None;
        x.wait(); // nothing full screen: sleep until focus/state changes
    }
}
