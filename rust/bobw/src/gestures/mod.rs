//! Windows-style touchpad gestures (mac-gestures). Reads the touchpad through libinput
//! (read-only, no grab) next to the synaptics X driver, which stays in charge of pointer,
//! scrolling, taps and palm detection.
//!
//!   3 fingers up        all windows (Task View); brings windows back from desktop
//!   3 fingers down      close Task View, otherwise show the desktop
//!   3 fingers sideways  switch apps (keep sliding to move, lift to choose)
//!   4 fingers up/down   same as 3 fingers
//!   4 fingers sideways  switch desktops
//! The same actions come from the touchscreen through touch-gestures, and Win+arrow window
//! snapping and Alt+Tab through win-key (see snap.rs).
//!
//!   mac-gestures            run (autostarted at login; cc-tray hosts it when it can)
//!   mac-gestures --watch    only print what the touchpad reports, do nothing

mod libinput;
pub mod overview;
pub mod snap;
pub(crate) mod wnck;
mod x;

use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::paths;
use overview::Overview;

static WATCH: AtomicBool = AtomicBool::new(false);

thread_local! {
    static UI: RefCell<Option<Rc<Overview>>> = const { RefCell::new(None) };
}

/// The Overview (screens), once set up.
pub(crate) fn ui() -> Option<Rc<Overview>> {
    UI.with(|u| u.borrow().clone())
}

pub(crate) fn log(msg: &str) {
    let time = glib::DateTime::now_local().ok().and_then(|t| t.format("%H:%M:%S").ok()).unwrap_or_default();
    let line = format!("{time} {msg}");
    if WATCH.load(Ordering::Relaxed) {
        println!("{line}");
        return;
    }
    let file = paths::home().join(".cache/mac-gestures.log");
    let big = std::fs::metadata(&file).map(|m| m.len() > 200_000).unwrap_or(false);
    let f = std::fs::OpenOptions::new().create(true).write(true).append(!big).truncate(big).open(&file);
    if let Ok(mut f) = f {
        let _ = writeln!(f, "{line}");
    }
}

// ---------------------------------------------------------------- actions

fn desktop(ui: &Overview, step: i32) {
    let screen = &ui.screen;
    screen.force_update();
    let spaces = screen.workspaces();
    let Some(cur) = screen.active_workspace() else { return };
    let new = cur.number() + step;
    if 0 <= new && (new as usize) < spaces.len() {
        ui.remember(None);
        spaces[new as usize].activate(ui.now());
    }
}

/// A swipe (or touchscreen gesture): "left", "right", "up" or "down" with that many fingers.
fn act(gesture: &str, fingers: i32) {
    let Some(ui) = ui() else { return };
    let mode = ui.mode();
    match gesture {
        "left" | "right" => {
            if fingers >= 4 {
                ui.close();
                // fingers move left -> the desktop on the right slides in
                desktop(&ui, if gesture == "left" { 1 } else { -1 });
            } else {
                ui.show("switch");
                ui.step(if gesture == "right" { 1 } else { -1 });
            }
        }
        "up" => {
            ui.screen.force_update();
            if ui.screen.showing_desktop() {
                ui.screen.toggle_showing_desktop(false);
            } else if mode != Some("windows") {
                ui.show("windows");
            }
        }
        "down" => {
            ui.screen.force_update();
            if mode.is_some() {
                ui.close();
            } else if !ui.screen.showing_desktop() {
                ui.remember(None);
                ui.screen.toggle_showing_desktop(true);
            }
        }
        _ => {}
    }
}

fn switch_step(n: i32) {
    if let Some(ui) = ui() {
        ui.step(n);
    }
}

fn switch_done() {
    if let Some(ui) = ui() {
        ui.choose(); // this pad often reports a normal lift as "cancelled"
    }
}

/// Gestures from the touchscreen (touch-gestures).
fn touch(words: &[&str]) {
    let num = |i: usize| words.get(i).and_then(|w| w.parse::<i32>().ok());
    match words.first().copied() {
        Some("step") => match num(1) {
            Some(n) => switch_step(n),
            None => eprintln!("snap failed: bad touch word {words:?}"),
        },
        Some("done") => switch_done(),
        Some("taskview") => {
            if let Some(ui) = ui() {
                if ui.mode() != Some("windows") {
                    ui.show("windows");
                }
            }
        }
        Some(g) => match num(1) {
            Some(n) => act(g, n),
            None => eprintln!("snap failed: bad touch word {words:?}"),
        },
        None => {}
    }
}

/// What the touchpad thread asks the screen thread to do.
pub(crate) enum Msg {
    Act(&'static str, i32),
    Step(i32),
    Done,
}

pub(crate) fn on_screen(msg: Msg) {
    if WATCH.load(Ordering::Relaxed) {
        return;
    }
    let mut msg = Some(msg);
    glib::idle_add(move || {
        match msg.take() {
            Some(Msg::Act(g, n)) => act(g, n),
            Some(Msg::Step(n)) => switch_step(n),
            Some(Msg::Done) => switch_done(),
            None => {}
        }
        glib::ControlFlow::Break
    });
}

// ---------------------------------------------------------------- starting

/// Held for as long as this process lives: only one copy runs the gestures.
fn take_lock() -> bool {
    let path = paths::runtime_dir().join("mac-gestures.lock");
    let Ok(f) = std::fs::File::create(path) else { return false };
    use std::os::fd::IntoRawFd;
    let fd = f.into_raw_fd();
    if unsafe { libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        unsafe { libc::close(fd) };
        return false;
    }
    true
}

/// Set everything up on the running GLib main loop. Err when another copy runs (or the
/// window list library is missing).
fn start() -> Result<(), &'static str> {
    if !wnck::available() {
        return Err("libwnck-3 is missing: no Task View or touchpad gestures");
    }
    if !take_lock() {
        return Err("mac-gestures is already running");
    }
    let Some(o) = Overview::new() else {
        return Err("no window list (libwnck): no Task View or touchpad gestures");
    };
    let o = Rc::new(o);
    UI.with(|u| *u.borrow_mut() = Some(o.clone()));
    glib::timeout_add_seconds_local_once(3, || {
        if let Some(ui) = ui() {
            ui.warm_up();
        }
    });
    // Windows-key + arrow window snapping; also passes on touchscreen gestures
    let snapper = snap::Snapper::new();
    *o.snapper.borrow_mut() = Some(snapper.clone());
    if let Err(e) = snapper.listen(touch) {
        crate::warn!("no win-snap.fifo: {e}");
    }
    std::thread::spawn(libinput::wait_for_touchpad);
    Ok(())
}

/// For cc-tray: run the gestures inside it. False when a separate mac-gestures already runs.
pub fn host() -> bool {
    match start() {
        Ok(()) => true,
        Err(e) => {
            if !e.contains("already running") {
                crate::warn!("{e}");
            }
            false
        }
    }
}

/// mac-gestures on its own (autostarted at login; it steps aside when cc-tray has them).
pub fn run_standalone() -> ! {
    if std::env::args().skip(1).any(|a| a == "--watch") {
        WATCH.store(true, Ordering::Relaxed);
        libinput::wait_for_touchpad();
        std::process::exit(0);
    }
    glib::set_prgname(Some("mac-gestures"));
    if gtk::init().is_err() {
        eprintln!("mac-gestures: cannot open the display");
        std::process::exit(1);
    }
    if let Err(e) = start() {
        eprintln!("{e}");
        std::process::exit(1);
    }
    gtk::main();
    std::process::exit(0);
}
