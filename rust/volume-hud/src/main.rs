//! macOS-style volume popup. Usage: volume-hud up | down | mute
//! Normally hosted by cc-tray; on its own it is one single-instance app, so quick key
//! presses update the same box (see bobw::volume_hud).

fn main() {
    std::process::exit(bobw::volume_hud::run_standalone());
}
