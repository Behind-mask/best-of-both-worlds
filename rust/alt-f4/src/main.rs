//! alt-f4: Alt+F4, as on Windows: closes the active window, and on the desktop (no window
//! active) opens the shut down dialog. Xfce's own Alt+F4 opened Xfce's log out dialog there; this
//! opens the macOS-style one from mac-power instead.
//! Plain X11 with no toolkit, so closing a window is as quick as it can be.
//!
//! The same program as the Python `alt-f4` it replaces.

use std::os::unix::process::CommandExt;
use std::process::{exit, Command};

use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Opens the shut down dialog in place of this program.
fn power() -> ! {
    let home = std::env::var("HOME").unwrap_or_default();
    let err = Command::new(format!("{home}/.local/bin/mac-power")).arg("power").exec();
    eprintln!("alt-f4: mac-power: {err}");
    exit(1)
}

/// The 32-bit values of a property (the first 32 of them), as Xlib hands them over.
/// An X error ends the program, as Xlib's default error handler did.
fn values(c: &RustConnection, win: Window, prop: Atom) -> Vec<u32> {
    let reply = c
        .get_property(false, win, prop, AtomEnum::ANY, 0, 32)
        .map_err(ReplyError::from)
        .and_then(|ck| ck.reply());
    match reply {
        Ok(r) => r.value32().map(|v| v.collect()).unwrap_or_default(),
        Err(e) => {
            eprintln!("alt-f4: {e:?}");
            exit(1)
        }
    }
}

fn main() {
    let Ok((c, n)) = RustConnection::connect(None) else { exit(1) };
    let root = c.setup().roots[n].root;
    // ask for all three atoms at once: one round trip
    let names = ["_NET_ACTIVE_WINDOW", "_NET_WM_WINDOW_TYPE", "_NET_WM_WINDOW_TYPE_DESKTOP", "_NET_CLOSE_WINDOW"];
    let cookies: Vec<_> = names.iter().map(|n| c.intern_atom(false, n.as_bytes())).collect();
    let mut atoms = [0; 4];
    for (a, ck) in atoms.iter_mut().zip(cookies) {
        match ck.map_err(ReplyError::from).and_then(|ck| ck.reply()) {
            Ok(r) => *a = r.atom,
            Err(_) => exit(1),
        }
    }
    let [active_win, wm_type, type_desktop, close_window] = atoms;

    let active = values(&c, root, active_win).first().copied().unwrap_or(0);
    if active == 0 || values(&c, active, wm_type).contains(&type_desktop) {
        drop(c);
        power();
    }

    // Ask the window manager to close it, exactly like the title-bar close button.
    // data: CurrentTime, and "from a pager/tool", which is always honoured
    let ev = ClientMessageEvent::new(32, active, close_window, [0, 2, 0, 0, 0]);
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    if let Ok(ck) = c.send_event(false, root, mask, ev) {
        ck.ignore_error();
    }
    // like XCloseDisplay: make sure the request has reached the server
    let _ = c.sync();
}
