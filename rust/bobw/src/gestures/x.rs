//! Direct X calls (own connection, used on the GTK thread only): window frames, window
//! properties and whether Alt is held. X errors (a window closing meanwhile) come back as
//! results here and are ignored; they never reach GDK.

use std::cell::RefCell;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt};
use x11rb::rust_connection::RustConnection;

thread_local! {
    static X: RefCell<Option<(RustConnection, u32)>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&RustConnection, u32) -> Option<T>) -> Option<T> {
    X.with(|x| {
        let mut x = x.borrow_mut();
        if x.is_none() {
            let (conn, n) = x11rb::connect(None).ok()?;
            let root = conn.setup().roots[n].root;
            *x = Some((conn, root));
        }
        let (conn, root) = x.as_ref()?;
        f(conn, *root)
    })
}

/// The window manager frame around a window (so title bars are included).
pub fn frame_of(xid: u32) -> Option<u32> {
    with(|c, _| {
        let mut xid = xid;
        loop {
            let tree = c.query_tree(xid).ok()?.reply().ok()?;
            if tree.parent == 0 || tree.parent == tree.root {
                return Some(xid);
            }
            xid = tree.parent;
        }
    })
}

/// A window's size as the X server has it.
pub fn size_of(xid: u32) -> Option<(i32, i32)> {
    with(|c, _| {
        let g = c.get_geometry(xid).ok()?.reply().ok()?;
        Some((g.width as i32, g.height as i32))
    })
}

/// Is Alt (Mod1) held down right now?
pub fn alt_held() -> bool {
    with(|c, root| {
        let p = c.query_pointer(root).ok()?.reply().ok()?;
        Some(u16::from(p.mask) & 8 != 0)
    })
    .unwrap_or(false)
}

fn atom(c: &RustConnection, name: &str) -> Option<u32> {
    let a = c.intern_atom(true, name.as_bytes()).ok()?.reply().ok()?.atom;
    (a != 0).then_some(a)
}

/// A window's list of numbers for one property (empty if not set).
pub fn prop(xid: u64, name: &str) -> Vec<i64> {
    with(|c, _| {
        let a = atom(c, name)?;
        let r = c.get_property(false, xid as u32, a, AtomEnum::ANY, 0, 64).ok()?.reply().ok()?;
        Some(r.value32().map(|v| v.map(|n| n as i32 as i64).collect()).unwrap_or_default())
    })
    .unwrap_or_default()
}

pub fn remove_prop(xid: u64, name: &str) {
    with(|c, _| {
        let a = atom(c, name)?;
        let _ = c.delete_property(xid as u32, a).ok()?.check();
        Some(())
    });
}
