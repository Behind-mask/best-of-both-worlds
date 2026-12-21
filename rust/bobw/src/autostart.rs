//! Is a helper switched on at login?

use crate::paths;

/// True when ~/.config/autostart/NAME.desktop exists and has no `Hidden=true` line
/// (spaces and case ignored, as cc-tray's Python `autostarted()` did).
pub fn enabled(name: &str) -> bool {
    let path = paths::home().join(format!(".config/autostart/{name}.desktop"));
    match std::fs::read_to_string(path) {
        Ok(text) => !text.lines().any(|l| {
            let l: String = l.trim().to_lowercase().chars().filter(|c| *c != ' ').collect();
            l == "hidden=true"
        }),
        Err(_) => false,
    }
}
