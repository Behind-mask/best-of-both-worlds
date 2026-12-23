//! Direct X calls (own connection): which window was in use, giving it the focus back, and
//! the paste key press. Errors (a window closing meanwhile) just mean nothing is pasted.

use std::cell::RefCell;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt, EventMask, KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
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

fn atom(c: &RustConnection, name: &str) -> Option<u32> {
    Some(c.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
}

/// The window being used, if any.
pub fn active_window() -> Option<u32> {
    with(|c, root| {
        let a = atom(c, "_NET_ACTIVE_WINDOW")?;
        let r = c.get_property(false, root, a, AtomEnum::ANY, 0, 1).ok()?.reply().ok()?;
        let w = r.value32()?.next()?;
        (w != 0).then_some(w)
    })
}

/// Ask the window manager to give a window the focus (as a taskbar would, so it is not
/// refused as focus stealing).
pub fn activate(xid: u32) {
    with(|c, root| {
        let a = atom(c, "_NET_ACTIVE_WINDOW")?;
        let ev = ClientMessageEvent::new(32, xid, a, [2, x11rb::CURRENT_TIME, 0, 0, 0]);
        let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
        c.send_event(false, root, mask, ev).ok()?;
        c.flush().ok()
    });
}

/// The window that owns the clipboard now (0: nobody).
pub fn clipboard_owner() -> u32 {
    with(|c, _| {
        let a = atom(c, "CLIPBOARD")?;
        Some(c.get_selection_owner(a).ok()?.reply().ok()?.owner)
    })
    .unwrap_or(0)
}

/// Shift, Ctrl, Alt or Super is held down: a paste key press now would mean something else.
pub fn modifier_held() -> bool {
    with(|c, root| {
        let p = c.query_pointer(root).ok()?.reply().ok()?;
        Some(u16::from(p.mask) & (1 | 4 | 8 | 64) != 0)
    })
    .unwrap_or(false)
}

/// Terminals paste with Ctrl+Shift+V; Ctrl+V means something else in them.
pub fn is_terminal(xid: u32) -> bool {
    with(|c, _| {
        let r = c.get_property(false, xid, AtomEnum::WM_CLASS, AtomEnum::ANY, 0, 64).ok()?.reply().ok()?;
        Some(terminal_class(&String::from_utf8_lossy(&r.value).to_lowercase()))
    })
    .unwrap_or(false)
}

fn terminal_class(class: &str) -> bool {
    ["terminal", "terminator", "tilix", "kitty", "alacritty", "konsole", "ghostty", "wezterm"]
        .iter()
        .any(|t| class.contains(t))
}

/// Press Ctrl+V (or Ctrl+Shift+V).
pub fn press_paste(shift: bool) {
    with(|c, root| {
        let (min, max) = (c.setup().min_keycode, c.setup().max_keycode);
        let map = c.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
        let code = |sym: u32| {
            map.keysyms
                .chunks(map.keysyms_per_keycode as usize)
                .position(|k| k.contains(&sym))
                .map(|i| min + i as u8)
        };
        let mut keys = vec![code(0xffe3)?]; // Control_L
        if shift {
            keys.push(code(0xffe1)?); // Shift_L
        }
        keys.push(code(0x76)?); // v
        for k in &keys {
            c.xtest_fake_input(KEY_PRESS_EVENT, *k, 0, root, 0, 0, 0).ok()?;
        }
        for k in keys.iter().rev() {
            c.xtest_fake_input(KEY_RELEASE_EVENT, *k, 0, root, 0, 0, 0).ok()?;
        }
        c.flush().ok()
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn terminals() {
        assert!(super::terminal_class("lite-terminal\0lite-terminal\0"));
        assert!(!super::terminal_class("brave-browser\0brave-browser\0"));
    }
}
