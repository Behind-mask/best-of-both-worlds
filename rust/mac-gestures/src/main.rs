//! Windows-style touchpad gestures, Task View, the app switcher and Win+arrow snapping.
//! See bobw::gestures. cc-tray hosts the same code; this one steps aside when it does.

fn main() {
    bobw::gestures::run_standalone();
}
