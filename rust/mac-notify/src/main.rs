//! macOS-style notification banners for Xfce (see bobw::notify). Runs as the
//! xfce4-notifyd.service of the user (systemd override); cc-tray hosts it when it can.
//! Undo: ~/.local/bin/mac-notify-undo

fn main() {
    std::process::exit(bobw::notify::run_standalone());
}
