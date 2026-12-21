//! macOS-style Control Center for Xfce (see bobw::control_center).
//!   control-center          open/close the Control Center
//!   control-center --wifi   open straight to the Wi-Fi list
//!   control-center --bt     open straight to the Bluetooth list

fn main() {
    std::process::exit(bobw::control_center::run_standalone());
}
