//! Shared pieces of the Best of Both Worlds helpers (see rust/PLAN.md).
//!
//! Everything here runs on the GLib main loop of the program that uses it, like the
//! Python scripts did, so hosted helpers can live side by side in one process (cc-tray).

pub mod a11y_guard;
pub mod autostart;
pub mod blueman_blocker;
pub mod control_center;
pub mod dl;
pub mod fifo;
pub mod gestures;
pub mod pill;
pub mod notify;
pub mod paths;
pub mod pyjson;
pub mod status_icon;
pub mod theme;
pub mod variant;
pub mod touch;
pub mod volume_hud;
pub mod widgets;

/// Print a message on stderr with the program's name first, like the Python scripts did.
#[macro_export]
macro_rules! warn {
    ($($arg:tt)*) => {
        eprintln!("{}: {}", $crate::paths::prog_name(), format_args!($($arg)*))
    };
}
