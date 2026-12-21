//! Keeps Blueman's own Bluetooth tray icon from appearing (see bobw::blueman_blocker).
//! Normally hosted by cc-tray; can still run on its own.

use gio::prelude::*;

fn main() {
    for _ in 0..40 {
        if let Some(held) = bobw::blueman_blocker::try_once() {
            std::process::exit(held.app.run_with_args::<&str>(&[]).into());
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}
