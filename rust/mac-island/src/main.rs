//! The top-bar island. Usage: mac-island [--timer MINUTES | --cancel-timer | --quit]
//! cc-tray runs it inside its own process; on its own it is a fallback that steps aside
//! when cc-tray already has it (see bobw::island). Undo: mac-island-undo

fn main() {
    std::process::exit(bobw::island::run_standalone());
}
