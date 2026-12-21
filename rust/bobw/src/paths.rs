//! Where things are: the same places the Python scripts used.

use std::path::PathBuf;

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// ~/.local/bin, where every helper is installed.
pub fn bin() -> PathBuf {
    home().join(".local/bin")
}

/// One helper in ~/.local/bin.
pub fn helper(name: &str) -> PathBuf {
    bin().join(name)
}

/// $XDG_RUNTIME_DIR (or /tmp), where the key pipes live.
pub fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => PathBuf::from("/tmp"),
    }
}

/// ~/.local/share/bobw, the installer's own folder (removed by uninstall).
pub fn state() -> PathBuf {
    home().join(".local/share/bobw")
}

/// The name this program was started as, for messages.
pub fn prog_name() -> String {
    std::env::args_os()
        .next()
        .and_then(|a| PathBuf::from(a).file_name().map(|n| n.to_string_lossy().into_owned()))
        .unwrap_or_else(|| "bobw".into())
}
