//! teams-fix: makes Teams (the teams-for-linux Flatpak) windows behave as on Windows and Mac.
//!
//! - At every login, before Teams is opened: Teams opens maximized, not in full screen (it
//!   remembers full screen, for example after a full-screen screen share), and its small "you
//!   are sharing" preview window is turned off. The preview shows your screen, so in full
//!   screen it shows itself over and over and the screen looks broken.
//! - Then it keeps running. Full screen is yours to choose, as on Windows and Mac: F11 (or
//!   Teams' own Full screen) puts the main window in full screen and F11 or Esc takes it out;
//!   the top bar and dock still slide in at the screen edges (fullscreen-edges). Only Teams'
//!   pop-ups (the call pop-up and the small on-top call window) are put back at once when they
//!   go full screen, since they have no way out of it.
//! - The incoming-call pop-up ("IncomingCallToast") comes without a window frame, so it has no
//!   title bar and no close button. The window manager only reads that when a window is mapped,
//!   so it is given a frame by mapping it again once with decorations on.
//! - The small call window ("Meeting compact view") stays on top of everything. Maximized (a
//!   double-click on its title bar does it) it covers the whole screen, and maximized windows
//!   lose their title bar here, so it can no longer be closed or moved. Whenever an on-top
//!   Teams window is maximized, it is put back to its small size at once.
//! - The main window can end up neither maximized nor full screen yet still without its title
//!   bar (Xfwm keeps the frame it gives maximized windows here), so it has no close, minimize or
//!   maximize button anywhere: the top bar only shows those for maximized windows. When that
//!   lasts over a second, the window is maximized and put back once, which makes Xfwm draw the
//!   title bar again (at most once every 10 seconds per window, so it can never loop).
//!
//! It sleeps until X reports a change, so it uses no CPU while Teams is quiet. The same program
//! as the Python `teams-fix` it replaces, on plain X11 (x11rb); the settings files are written
//! as Python's `json.dump(indent=2)` wrote them.

#[path = "../../bobw/src/pyjson.rs"]
#[allow(dead_code)]
mod pyjson;

use std::collections::{HashMap, HashSet};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use x11rb::connection::Connection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;

const CALL_POPUP: &[u8] = b"IncomingCallToast";
/// in the WM_CLASS of the main window and of the call pop-up
const TEAMS: &[u8] = b"teams_for_linux";
const STUCK_WAIT: f64 = 1.0;
const RETRY_GAP: f64 = 10.0;

// ---- the settings Teams reads when it starts

/// Python's truthiness of a JSON value.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Change a JSON settings file, writing it only when the change changed something.
fn update(dir: &Path, name: &str, change: impl Fn(&mut Map<String, Value>)) {
    let path = dir.join(name);
    let mut data = match std::fs::read_to_string(&path) {
        Ok(t) => match serde_json::from_str::<Value>(&t) {
            Ok(Value::Object(m)) => m,
            _ => return, // unreadable, or not a dictionary: leave it alone
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(_) => return,
    };
    let before = data.clone();
    change(&mut data);
    if data == before {
        return;
    }
    let mut tmp = path.clone().into_os_string();
    tmp.push(".tmp");
    let text = pyjson::dumps(&Value::Object(data), 2) + "\n";
    if std::fs::write(&tmp, text).is_ok() {
        let _ = std::fs::rename(&tmp, &path);
    }
}

fn no_preview(c: &mut Map<String, Value>) {
    let sharing = c.entry("screenSharing").or_insert_with(|| Value::Object(Map::new()));
    // (a screenSharing that is not a dictionary is left alone; the Python one stopped there)
    if let Value::Object(s) = sharing {
        let mut thumb = Map::new();
        thumb.insert("enabled".into(), Value::Bool(false));
        thumb.insert("alwaysOnTop".into(), Value::Bool(false));
        s.insert("thumbnail".into(), Value::Object(thumb));
    }
}

fn not_fullscreen(w: &mut Map<String, Value>) {
    if w.get("isFullScreen").is_some_and(truthy) {
        w.insert("isFullScreen".into(), Value::Bool(false));
        w.insert("isMaximized".into(), Value::Bool(true));
    }
}

fn fix_settings() {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let dir = home.join(".var/app/com.github.IsmaelMartinez.teams_for_linux/config/teams-for-linux");
    if dir.is_dir() {
        // only when Teams is installed and has been opened once
        update(&dir, "config.json", no_preview);
        if dir.join("window-state.json").exists() {
            update(&dir, "window-state.json", not_fullscreen);
        }
    }
}

// ---- keeping Teams windows out of full screen during the session

fn gone() -> ! {
    eprintln!("teams-fix: lost the connection to the X server");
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
    clients: u32,
    state: u32,
    fullscreen: u32,
    above: u32,
    max_h: u32,
    max_v: u32,
    motif: u32,
    extents: u32,
    hidden: u32,
}

struct App {
    c: RustConnection,
    root: u32,
    a: Atoms,
    t0: Instant,
    /// each pop-up is framed once: mapping it again must not loop
    framed: HashSet<u32>,
    /// window without a title bar: when to put it right
    stuck_due: HashMap<u32, f64>,
    /// window: when it was last maximized and put back
    refreshed: HashMap<u32, f64>,
}

impl App {
    fn now(&self) -> f64 {
        self.t0.elapsed().as_secs_f64()
    }

    fn flush(&self) {
        if self.c.flush().is_err() {
            gone()
        }
    }

    fn get(&self, w: u32, atom: impl Into<u32>, ty: impl Into<u32>, len: u32) -> Option<GetPropertyReply> {
        let r = self.c.get_property(false, w, atom.into(), ty.into(), 0, len);
        ok(r.map_err(ReplyError::from).and_then(|c| c.reply())).filter(|r| r.type_ != 0)
    }

    fn atoms(&self, w: u32, atom: u32) -> Vec<u32> {
        match self.get(w, atom, AtomEnum::ANY, 1024) {
            Some(r) => match r.format {
                32 => r.value32().map(|v| v.collect()).unwrap_or_default(),
                16 => r.value16().map(|v| v.map(u32::from).collect()).unwrap_or_default(),
                _ => r.value.iter().map(|&b| b as u32).collect(),
            },
            None => vec![],
        }
    }

    fn is_teams(&self, w: u32) -> bool {
        self.get(w, AtomEnum::WM_CLASS, AtomEnum::STRING, 256)
            .is_some_and(|r| r.value.to_ascii_lowercase().windows(TEAMS.len()).any(|s| s == TEAMS))
    }

    fn name(&self, w: u32) -> Vec<u8> {
        self.get(w, AtomEnum::WM_NAME, AtomEnum::ANY, 256).map(|r| r.value).unwrap_or_default()
    }

    /// Ask the window manager, as a pager does: _NET_WM_STATE, remove (0) or add (1), one or two states.
    fn change_state(&self, w: u32, action: u32, a: u32, b: u32) {
        let e = ClientMessageEvent::new(32, w, self.a.state, [action, a, b, 0, 0]);
        let mask = EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT;
        match self.c.send_event(false, self.root, mask, e) {
            Ok(c) => c.ignore_error(),
            Err(_) => gone(),
        }
    }

    fn remove_state(&self, w: u32, a: u32, b: u32) {
        self.change_state(w, 0, a, b);
    }

    fn select(&self, w: u32) {
        let aux = ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        match self.c.change_window_attributes(w, &aux) {
            Ok(c) => c.ignore_error(),
            Err(_) => gone(),
        }
    }

    /// No frame (decorations 0 in the Motif hints) means no title bar; give it one and show it again.
    fn frame_call_popup(&mut self, w: u32) {
        let h = self.atoms(w, self.a.motif);
        if self.framed.contains(&w) || h.len() < 3 || h[0] & 2 == 0 || h[2] != 0 {
            return;
        }
        self.framed.insert(w);
        let at = |i: usize| h.get(i).copied().unwrap_or(0);
        let data = [at(0), at(1), 1, at(3), at(4)];
        let sends = [
            self.c.change_property32(PropMode::REPLACE, w, self.a.motif, self.a.motif, &data).map(|c| c.ignore_error()),
            self.c.unmap_window(w).map(|c| c.ignore_error()),
            self.c.map_window(w).map(|c| c.ignore_error()),
        ];
        if sends.iter().any(|s| s.is_err()) {
            gone()
        }
    }

    /// The app did not ask for no frame.
    fn wants_frame(&self, w: u32) -> bool {
        let h = self.atoms(w, self.a.motif);
        !(h.len() >= 3 && h[0] & 2 != 0 && h[2] == 0)
    }

    fn no_title_bar(&self, w: u32, state: &[u32]) -> bool {
        let a = &self.a;
        if [a.fullscreen, a.max_h, a.max_v, a.hidden].iter().any(|s| state.contains(s)) {
            return false; // maximized and full-screen windows have none here on purpose
        }
        let ext = self.atoms(w, a.extents);
        ext.len() == 4 && ext[2] == 0 && self.wants_frame(w)
    }

    fn refresh_frame(&mut self, w: u32) {
        self.refreshed.insert(w, self.now());
        self.change_state(w, 1, self.a.max_h, self.a.max_v);
        self.flush();
        std::thread::sleep(Duration::from_millis(300)); // let Xfwm maximize it before putting it back
        self.remove_state(w, self.a.max_h, self.a.max_v);
        self.flush();
    }

    fn check(&mut self) {
        let clients = self.atoms(self.root, self.a.clients);
        for &w in &clients {
            if !self.is_teams(w) {
                continue;
            }
            self.select(w); // hear about its state changes (full screen on or off)
            let state = self.atoms(w, self.a.state);
            let a = &self.a;
            let (fullscreen, above, max_h, max_v) = (a.fullscreen, a.above, a.max_h, a.max_v);
            let is_popup_name = self.name(w) == CALL_POPUP;
            let popup = state.contains(&above) || is_popup_name;
            if state.contains(&fullscreen) && popup {
                self.remove_state(w, fullscreen, 0);
            }
            if state.contains(&above) && (state.contains(&max_h) || state.contains(&max_v)) {
                self.remove_state(w, max_h, max_v); // the on-top call window back to its own size
            }
            if self.name(w) == CALL_POPUP {
                self.frame_call_popup(w);
            } else if !popup && self.no_title_bar(w, &state) {
                let now = self.now();
                let last = self.refreshed.get(&w).copied().unwrap_or(-RETRY_GAP);
                let due = *self.stuck_due.entry(w).or_insert((now + STUCK_WAIT).max(last + RETRY_GAP));
                if now >= due {
                    self.stuck_due.remove(&w);
                    self.refresh_frame(w);
                }
            } else {
                self.stuck_due.remove(&w);
            }
        }
        self.stuck_due.retain(|w, _| clients.contains(w)); // closed windows
        self.flush();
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

    fn run(&mut self) -> ! {
        self.select(self.root); // new windows and focus changes
        self.check();
        loop {
            // A window seen without a title bar is looked at again when it is due.
            let wait = self.stuck_due.values().copied().reduce(f64::min).map(|d| (d - self.now()).max(0.05));
            self.flush();
            if !self.drain() {
                // nothing came in while we were asking the X server things: sleep
                let ms = wait.map_or(-1, |s| (s * 1000.0).ceil() as i32);
                let mut fd = libc::pollfd { fd: self.c.stream().as_raw_fd(), events: libc::POLLIN, revents: 0 };
                unsafe { libc::poll(&mut fd, 1, ms) };
                self.drain();
            }
            self.check();
        }
    }
}

fn main() {
    fix_settings();
    // no display (run outside the desktop): the settings above are all we do
    let Ok((c, n)) = RustConnection::connect(None) else { std::process::exit(0) };
    let root = c.setup().roots[n].root;
    let names = [
        "_NET_CLIENT_LIST", "_NET_WM_STATE", "_NET_WM_STATE_FULLSCREEN", "_NET_WM_STATE_ABOVE",
        "_NET_WM_STATE_MAXIMIZED_HORZ", "_NET_WM_STATE_MAXIMIZED_VERT", "_MOTIF_WM_HINTS",
        "_NET_FRAME_EXTENTS", "_NET_WM_STATE_HIDDEN",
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
        clients: v[0], state: v[1], fullscreen: v[2], above: v[3], max_h: v[4], max_v: v[5], motif: v[6],
        extents: v[7], hidden: v[8],
    };
    App {
        c, root, a, t0: Instant::now(), framed: HashSet::new(), stuck_due: HashMap::new(), refreshed: HashMap::new(),
    }
    .run()
}
