//! Keep a stray accessibility bus address off the display.
//!
//! An admin tool opened with your password (pkexec) runs as root and starts its own
//! accessibility bus, writing that bus's address onto the display (AT_SPI_BUS). Apps started
//! after that read it, cannot connect, and the top bar's tray crashes on it, again and again
//! ("Status Tray Plugin unexpectedly left the panel"). Remove any address that is not ours:
//! apps then ask D-Bus for the right one. Checked now and every 2 seconds.

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
use x11rb::rust_connection::RustConnection;

fn check(conn: &RustConnection, root: u32, atom: u32, mine: &[u8]) -> Option<()> {
    let reply = conn
        .get_property(false, root, atom, AtomEnum::ANY, 0, 1024)
        .ok()?
        .reply()
        .ok()?;
    if reply.type_ == u32::from(AtomEnum::NONE) {
        return Some(()); // no address on the display
    }
    if !reply.value.windows(mine.len()).any(|w| w == mine) {
        conn.delete_property(root, atom).ok()?;
        conn.flush().ok()?;
    }
    Some(())
}

pub fn start() {
    let Ok((conn, screen)) = x11rb::connect(None) else { return };
    let root = conn.setup().roots[screen].root;
    let Some(atom) = conn
        .intern_atom(false, b"AT_SPI_BUS")
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.atom)
    else {
        return;
    };
    let mine = format!("/run/user/{}/", unsafe { libc::getuid() }).into_bytes();
    check(&conn, root, atom, &mine);
    glib::timeout_add_seconds_local(2, move || {
        check(&conn, root, atom, &mine);
        glib::ControlFlow::Continue
    });
}
