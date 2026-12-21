//! Keeps Blueman's own Bluetooth tray icon from appearing: we have our own icon (cc-tray).
//!
//! blueman-applet starts /usr/bin/blueman-tray at every login and ignores its plugin
//! setting for that. blueman-tray is a single-instance app ("org.blueman.Tray"), so
//! when this program holds that name, each new blueman-tray just hands over and quits.
//! Blueman's pairing/agent (blueman-applet) keeps working.

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::*;

pub const APP_ID: &str = "org.blueman.Tray";

/// The name, while we hold it.
pub struct Held {
    pub app: gio::Application,
    _hold: gio::ApplicationHoldGuard,
}

fn close_running_trays() {
    let me = std::process::id().to_string();
    let Ok(dir) = std::fs::read_dir("/proc") else { return };
    for entry in dir.flatten() {
        let pid = entry.file_name();
        let pid = pid.to_string_lossy();
        if !pid.bytes().all(|b| b.is_ascii_digit()) || pid == me {
            continue;
        }
        let Ok(cmdline) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
        // exactly "python3 /usr/bin/blueman-tray" (never this program)
        if cmdline.split(|b| *b == 0).nth(1) == Some(b"/usr/bin/blueman-tray".as_slice()) {
            if let Ok(pid) = pid.parse::<i32>() {
                unsafe { libc::kill(pid, libc::SIGTERM) };
            }
        }
    }
}

/// Close old trays and take the name. None: try again later.
pub fn try_once() -> Option<Held> {
    close_running_trays();
    let app = gio::Application::new(Some(APP_ID), gio::ApplicationFlags::FLAGS_NONE);
    app.connect_activate(|_| {}); // blueman-tray asked to show its icon: do nothing
    app.register(gio::Cancellable::NONE).ok()?;
    if app.is_remote() {
        return None; // an old tray still owns the name
    }
    let hold = app.hold();
    Some(Held { app, _hold: hold })
}

/// Inside a program that already runs a GLib main loop: hold the name, retrying every
/// 0.5 s (40 tries in all) without blocking. The returned cell gets the name once held.
pub fn start() -> Rc<RefCell<Option<Held>>> {
    let held: Rc<RefCell<Option<Held>>> = Rc::new(RefCell::new(None));
    let mut left = 40;
    let mut attempt = {
        let held = held.clone();
        move || -> bool {
            if let Some(h) = try_once() {
                *held.borrow_mut() = Some(h);
                return false;
            }
            left -= 1;
            left > 0
        }
    };
    if attempt() {
        glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            if attempt() {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }
    held
}
