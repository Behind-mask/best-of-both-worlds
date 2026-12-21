//! macOS-style desktop widgets (System and Calendar). See bobw::widgets. cc-tray hosts the
//! same code; this one hands its arguments to it when it does.

fn main() {
    std::process::exit(bobw::widgets::run_standalone());
}
