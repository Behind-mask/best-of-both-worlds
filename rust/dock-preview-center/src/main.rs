//! dock-preview-center: keeps the dock's window-preview popup centred over the hovered dock
//! icon. The dock add-on (docklike) left-aligns multi-window popups; this re-centres them.
//!
//! Sleeps until the X server reports a window being shown, resized or closed (no polling, so no
//! CPU use while idle). The same program as the Python `dock-preview-center` it replaces.

use std::collections::HashMap;
use std::process::{Command, Stdio};

use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{self, ConnectionExt as _, EventMask, MapState};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

fn gone() -> ! {
    eprintln!("dock-preview-center: lost the connection to the X server");
    std::process::exit(1)
}

/// A reply, None on an X error (a popup closing while we look at it), exit on a lost connection.
fn ok<T>(r: Result<T, ReplyError>) -> Option<T> {
    match r {
        Ok(v) => Some(v),
        Err(ReplyError::X11Error(_)) => None,
        Err(_) => gone(),
    }
}

/// [(x, width)] of each monitor, from `xrandr --listmonitors` (none when it can't run).
fn monitors() -> Vec<(i32, i32)> {
    let out = Command::new("xrandr").arg("--listmonitors").stderr(Stdio::null()).output();
    parse_monitors(&out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default())
}

/// Every match of `(\d+)/\d+x(\d+)/\d+\+(-?\d+)\+(-?\d+)` in the text, as (x, width).
fn parse_monitors(out: &str) -> Vec<(i32, i32)> {
    let b = out.as_bytes();
    // digits starting at i (a leading minus allowed when neg): (value, end)
    let num = |i: usize, neg: bool| -> Option<(i64, usize)> {
        let s = if neg && b.get(i) == Some(&b'-') { i + 1 } else { i };
        let n = b.get(s..)?.iter().take_while(|c| c.is_ascii_digit()).count();
        (n > 0).then(|| (out[i..s + n].parse().unwrap_or(0), s + n))
    };
    let lit = |i: usize, c: u8| (b.get(i) == Some(&c)).then_some(i + 1);
    let mut mons = vec![];
    let mut i = 0;
    while i < b.len() {
        let m = (|| {
            let (w, j) = num(i, false)?;
            let (_, j) = num(lit(j, b'/')?, false)?;
            let (_, j) = num(lit(j, b'x')?, false)?;
            let (_, j) = num(lit(j, b'/')?, false)?;
            let (x, j) = num(lit(j, b'+')?, true)?;
            let (_, j) = num(lit(j, b'+')?, true)?;
            Some(((x as i32, w as i32), j))
        })();
        match m {
            Some((mon, j)) => {
                mons.push(mon);
                i = j;
            }
            None => i += 1,
        }
    }
    mons
}

fn main() {
    let Ok((c, n)) = RustConnection::connect(None) else {
        eprintln!("dock-preview-center: no display");
        std::process::exit(1)
    };
    let root = c.setup().roots[n].root;
    let screen_w = i32::from(c.setup().roots[0].width_in_pixels);
    let aux = xproto::ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY);
    match c.change_window_attributes(root, &aux) {
        Ok(ck) => ck.ignore_error(),
        Err(_) => gone(),
    }
    let _ = c.flush();

    let mut mons: Vec<(i32, i32)> = vec![];
    let mut seen: HashMap<u32, (i32, i32)> = HashMap::new(); // popup -> (width, anchor x)

    let check = |w: u32, mons: &mut Vec<(i32, i32)>, seen: &mut HashMap<u32, (i32, i32)>| {
        let (Ok(a), Ok(g)) = (c.get_window_attributes(w), c.get_geometry(w)) else { gone() };
        let (Some(a), Some(g)) = (ok(a.reply()), ok(g.reply())) else { return };
        let (x, y, width, height) = (i32::from(g.x), i32::from(g.y), i32::from(g.width), i32::from(g.height));
        if !(a.override_redirect && a.map_state == MapState::VIEWABLE && width > 120 && height > 60) {
            return;
        }
        let Ok(ck) = c.get_property(false, w, xproto::AtomEnum::WM_CLASS, xproto::AtomEnum::STRING, 0, 2048) else { gone() };
        let Some(class) = ok(ck.reply()) else { return };
        if class.type_ == 0 || class.value.split(|&b| b == 0).next() != Some(b"wrapper-2.0") {
            return;
        }
        if y + height < 900 {
            return; // only popups just above the bottom dock
        }
        let prev = seen.get(&w).copied();
        let anchor = match prev {
            Some((_, anchor)) => anchor,
            None => {
                let Ok(ck) = c.query_pointer(root) else { gone() };
                ok(ck.reply()).map_or(0, |p| i32::from(p.root_x))
            }
        };
        if prev.is_none_or(|(pw, _)| pw != width) {
            // the monitor under the anchor; read them again when it falls outside all of them
            let span = |mons: &[(i32, i32)]| mons.iter().find(|(mx, mw)| *mx <= anchor && anchor < mx + mw).map(|(mx, mw)| (*mx, mx + mw));
            let (lo, hi) = span(mons).or_else(|| {
                *mons = monitors();
                span(mons)
            }).unwrap_or((0, screen_w));
            let nx = (lo + 4).max((hi - width - 4).min(anchor - width.div_euclid(2)));
            if (nx - x).abs() > 2 {
                if let Ok(ck) = c.configure_window(w, &xproto::ConfigureWindowAux::new().x(nx).y(y)) {
                    ck.ignore_error();
                }
                let _ = c.flush();
            }
        }
        seen.insert(w, (width, anchor));
    };

    loop {
        match c.wait_for_event() {
            Ok(Event::MapNotify(e)) => check(e.window, &mut mons, &mut seen),
            Ok(Event::ConfigureNotify(e)) => check(e.window, &mut mons, &mut seen),
            Ok(Event::UnmapNotify(e)) => {
                seen.remove(&e.window);
            }
            Ok(Event::DestroyNotify(e)) => {
                seen.remove(&e.window);
            }
            Ok(_) => {}
            Err(_) => gone(),
        }
    }
}
