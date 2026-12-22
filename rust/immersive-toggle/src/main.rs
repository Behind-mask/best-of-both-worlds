//! immersive-toggle: macOS-style full screen for browsers (Super+Ctrl+F).
//! Turns the active window into an "immersive" window: it fills the screen with its
//! tabs/address bar/bookmarks tucked just above the top edge. Hovering the top of the
//! screen slides them down together with the top bar (done by ~/.local/bin/topbar-push).
//! Run again on the same window to go back to a normal maximized window.
//! The app is remembered in ~/.config/immersive-apps, so its big windows open
//! immersive automatically later (also after a restart).
//!
//! The same program as the Python `immersive-toggle` it replaces. Like Xlib's default error
//! handler, an X error (the window gone meanwhile) ends it with exit status 1.

use std::process::exit;
use std::thread::sleep;
use std::time::Duration;

use x11rb::connection::Connection;
use x11rb::cookie::Cookie;
use x11rb::errors::ReplyError;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConfigureWindowAux, ConnectionExt as _, EventMask,
    PropMode, Window,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::x11_utils::TryParse;

/// toolbar heights (tabs + address bar + bookmarks) per app, in pixels, tried in this order
const TOOLBAR: [(&str, u32); 7] = [
    ("brave", 115), ("chrom", 115), ("google-chrome", 115), ("vivaldi", 115),
    ("microsoft-edge", 115), ("opera", 115), ("firefox", 110),
];
const DEFAULT_TOOLBAR: u32 = 115;

fn xerror(e: impl std::fmt::Debug) -> ! {
    eprintln!("immersive-toggle: X error: {e:?}");
    exit(1)
}

fn reply<R: TryParse>(ck: Result<Cookie<'_, RustConnection, R>, x11rb::errors::ConnectionError>) -> R {
    match ck.map_err(ReplyError::from).and_then(|ck| ck.reply()) {
        Ok(r) => r,
        Err(e) => xerror(e),
    }
}

/// Waits until the server has handled everything sent so far; an error among it ends the
/// program, as XSync with Xlib's default error handler did.
fn sync(c: &RustConnection) {
    if let Err(e) = c.sync() {
        xerror(e)
    }
    while let Ok(Some(ev)) = c.poll_for_event() {
        if let Event::Error(e) = ev {
            xerror(e)
        }
    }
}

/// A property as XGetWindowProperty hands it to the Python one: (item count, bytes in Xlib's
/// layout: 32-bit items as sign-extended 8-byte longs, 16-bit ones as 2-byte shorts).
fn get_prop(c: &RustConnection, w: Window, atom: Atom) -> (u32, Vec<u8>) {
    let r = reply(c.get_property(false, w, atom, AtomEnum::ANY, 0, 1024));
    if r.format == 0 {
        return (0, Vec::new()); // no such property
    }
    let raw = match r.format {
        32 => r.value32().into_iter().flatten().flat_map(|v| (v as i32 as i64).to_le_bytes()).collect(),
        16 => r.value16().into_iter().flatten().flat_map(|v| v.to_le_bytes()).collect(),
        _ => r.value,
    };
    (r.value_len, raw)
}

/// Python's `bytes.decode('utf-8', 'ignore')`
fn decode_ignore(b: &[u8]) -> String {
    b.utf8_chunks().map(|ch| ch.valid()).collect()
}

/// Python's `str.strip()`
fn py_strip(s: &str) -> &str {
    s.trim_matches(|ch: char| ch.is_whitespace() || ('\x1c'..='\x1f').contains(&ch))
}

fn remember_path() -> String {
    format!("{}/.config/immersive-apps", std::env::var("HOME").unwrap_or_default())
}

fn remembered() -> Vec<String> {
    let Ok(bytes) = std::fs::read(remember_path()) else { return Vec::new() };
    // read as text in Python: not UTF-8 was an error that ended it
    let Ok(text) = String::from_utf8(bytes) else {
        eprintln!("immersive-toggle: {} is not UTF-8", remember_path());
        exit(1)
    };
    // universal newlines, as Python reads a file
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.split('\n').map(py_strip).filter(|l| !l.is_empty()).map(String::from).collect()
}

fn remember(instance: &str, on: bool) {
    let mut apps: Vec<String> = remembered().into_iter().filter(|a| a != instance).collect();
    if on {
        apps.push(instance.to_string());
    }
    let text: String = apps.iter().map(|a| format!("{a}\n")).collect();
    if let Err(e) = std::fs::write(remember_path(), text) {
        eprintln!("immersive-toggle: {}: {e}", remember_path());
        exit(1)
    }
}

fn main() {
    let Ok((c, n)) = RustConnection::connect(None) else { exit(1) };
    let root = c.setup().roots[n].root;
    let (sw, sh) = {
        let s = &c.setup().roots[0];
        (s.width_in_pixels as i32, s.height_in_pixels as i32)
    };
    let names = [
        "_TOPBAR_IMMERSIVE", "_NET_ACTIVE_WINDOW", "_NET_WM_STATE", "_NET_WM_STATE_MAXIMIZED_VERT",
        "_NET_WM_STATE_MAXIMIZED_HORZ", "_NET_WM_STATE_FULLSCREEN", "WM_CLASS",
    ];
    let cookies: Vec<_> = names.iter().map(|n| c.intern_atom(false, n.as_bytes())).collect();
    let atoms: Vec<Atom> = cookies.into_iter().map(|ck| reply(ck).atom).collect();
    let [immersive, active_atom, wm_state_atom, maxv, maxh, fullscreen, wm_class] = atoms[..] else {
        unreachable!()
    };

    let wm_state = |w: Window, add: bool, a: [Atom; 2]| {
        let ev = ClientMessageEvent::new(32, w, wm_state_atom, [add as u32, a[0], a[1], 2, 0]);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        if let Ok(ck) = c.send_event(false, root, mask, ev) {
            ck.ignore_error();
        }
        let _ = c.flush();
    };

    // the first item, read as a long from Xlib's buffer
    let (count, raw) = get_prop(&c, root, active_atom);
    let mut first = [0u8; 8];
    let k = raw.len().min(8);
    first[..k].copy_from_slice(&raw[..k]);
    let active = if count > 0 { u64::from_le_bytes(first) } else { 0 };
    if active != 0 {
        let w = active as u32; // a Window goes to the server as 32 bits
        if get_prop(&c, w, immersive).0 != 0 {
            // leave immersive mode: back to a normal maximized window
            if let Ok(ck) = c.delete_property(w, immersive) {
                ck.ignore_error();
            }
            wm_state(w, true, [maxv, maxh]);
            remember(&instance_name(&c, w, wm_class), false);
        } else {
            let t = toolbar_height(&c, w, wm_class);
            let (mx, my, mw, mh) = screen_of(&c, root, w, (0, 0, sw, sh)); // before un-maximizing moves it
            wm_state(w, false, [fullscreen, 0]);
            wm_state(w, false, [maxv, maxh]);
            sync(&c);
            sleep(Duration::from_millis(150)); // let the window manager un-maximize first
            let place = ConfigureWindowAux::new()
                .x(mx)
                .y(my - t as i32)
                .width(mw as u32)
                .height(mh as u32 + t);
            if let Ok(ck) = c.configure_window(w, &place) {
                ck.ignore_error();
            }
            if let Ok(ck) = c.change_property32(PropMode::REPLACE, w, immersive, AtomEnum::CARDINAL, &[t]) {
                ck.ignore_error();
            }
            let _ = c.flush();
            remember(&instance_name(&c, w, wm_class), true);
            sleep(Duration::from_millis(300)); // some apps restore their old size late: insist once
            if let Ok(ck) = c.configure_window(w, &place) {
                ck.ignore_error();
            }
        }
    }
    sync(&c);
}

fn instance_name(c: &RustConnection, w: Window, wm_class: Atom) -> String {
    let (_, raw) = get_prop(c, w, wm_class);
    let first = raw.split(|&b| b == 0).next().unwrap_or(&[]);
    decode_ignore(first)
}

fn toolbar_height(c: &RustConnection, w: Window, wm_class: Atom) -> u32 {
    let (_, raw) = get_prop(c, w, wm_class);
    let cls = decode_ignore(&raw).to_lowercase();
    TOOLBAR.iter().find(|(key, _)| cls.contains(key)).map_or(DEFAULT_TOOLBAR, |&(_, h)| h)
}

/// (x, y, width, height) of the screen holding the middle of window w.
fn screen_of(c: &RustConnection, root: Window, w: Window, whole: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let mons: Vec<(i32, i32, i32, i32)> = match c.randr_get_monitors(root, true).map_err(ReplyError::from).and_then(|ck| ck.reply()) {
        Ok(r) => r.monitors.iter().map(|m| (m.x as i32, m.y as i32, m.width as i32, m.height as i32)).collect(),
        Err(ReplyError::X11Error(e)) => xerror(e),
        Err(_) => Vec::new(), // no RandR
    };
    let g = reply(c.get_geometry(w));
    let p = reply(c.translate_coordinates(w, root, 0, 0));
    let cx = p.dst_x as i32 + g.width as i32 / 2;
    let cy = (p.dst_y as i32).max(0) + g.height as i32 / 2;
    for &m in &mons {
        if m.0 <= cx && cx < m.0 + m.2 && m.1 <= cy && cy < m.1 + m.3 {
            return m;
        }
    }
    mons.first().copied().unwrap_or(whole)
}
