//! The touchpad, read through libinput on its own thread (opened at run time, as the
//! Python version's ctypes did). Swipes are turned into actions on the screen thread.

use std::ffi::CString;
use std::os::raw::{c_char, c_double, c_int, c_void};
use std::time::Duration;

use super::{log, on_screen, Msg, WATCH};
use std::sync::atomic::Ordering;

const SWIPE_MIN: f64 = 180.0; // travel before a swipe counts (libinput units, ~5 mm)
const SIDE_MIN: f64 = 90.0; // sideways is measured much shorter on this pad: while moving
const SIDE_END: f64 = 45.0; // ...and for a short flick, judged when the fingers lift
const SIDE_CANCELLED: f64 = 70.0; // ...or when the pad gives up on the gesture halfway
const SWITCH_STEP: f64 = 130.0; // extra travel for each further app in the switcher

const DEVICE_REMOVED: c_int = 2;
const SWIPE_BEGIN: c_int = 800;
const SWIPE_UPDATE: c_int = 801;
const SWIPE_END: c_int = 802;

type P = *mut c_void;

#[repr(C)]
pub struct Interface {
    open_restricted: extern "C" fn(*const c_char, c_int, P) -> c_int,
    close_restricted: extern "C" fn(c_int, P),
}

extern "C" fn open_restricted(path: *const c_char, _flags: c_int, _data: P) -> c_int {
    let fd = unsafe { libc::open(path, libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        -std::io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
    } else {
        fd
    }
}

extern "C" fn close_restricted(fd: c_int, _data: P) {
    unsafe { libc::close(fd) };
}

static IFACE: Interface = Interface { open_restricted, close_restricted };

crate::dl_table!(Lib, "libinput.so.10", {
    libinput_path_create_context: fn(*const Interface, P) -> P;
    libinput_path_add_device: fn(P, *const c_char) -> P;
    libinput_unref: fn(P) -> P;
    libinput_get_fd: fn(P) -> c_int;
    libinput_dispatch: fn(P) -> c_int;
    libinput_get_event: fn(P) -> P;
    libinput_event_destroy: fn(P) -> ();
    libinput_event_get_type: fn(P) -> c_int;
    libinput_event_get_gesture_event: fn(P) -> P;
    libinput_event_gesture_get_finger_count: fn(P) -> c_int;
    libinput_event_gesture_get_cancelled: fn(P) -> c_int;
    libinput_event_gesture_get_dx_unaccelerated: fn(P) -> c_double;
    libinput_event_gesture_get_dy_unaccelerated: fn(P) -> c_double;
});

/// Touchpad device nodes (/dev/input/event*), as udev tags them.
fn touchpads() -> Vec<String> {
    let mut out = Vec::new();
    let Ok(dir) = std::fs::read_dir("/sys/class/input") else { return out };
    let mut names: Vec<String> =
        dir.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with("event")).collect();
    names.sort_by_key(|n| n[5..].parse::<u32>().unwrap_or(u32::MAX));
    for name in names {
        let node = format!("/dev/input/{name}");
        // udev's own record of the device (what `udevadm info -q property` prints)
        let dev = std::fs::read_to_string(format!("/sys/class/input/{name}/dev")).unwrap_or_default();
        let props = match std::fs::read_to_string(format!("/run/udev/data/c{}", dev.trim())) {
            Ok(data) => data.lines().filter_map(|l| l.strip_prefix("E:")).map(String::from).collect::<Vec<_>>(),
            Err(_) => std::process::Command::new("udevadm")
                .args(["info", "-q", "property", &node])
                .output()
                .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(String::from).collect())
                .unwrap_or_default(),
        };
        if props.iter().any(|p| p == "ID_INPUT_TOUCHPAD=1") {
            out.push(node);
        }
    }
    out
}

struct Gesture {
    x: f64,
    y: f64,
    fired: Option<&'static str>,
    mark: f64,
}

impl Gesture {
    fn new() -> Gesture {
        Gesture { x: 0.0, y: 0.0, fired: None, mark: 0.0 }
    }

    fn reset(&mut self) {
        *self = Gesture::new();
    }

    fn fire(&mut self, direction: &'static str, fingers: i32) {
        self.fired = Some(direction);
        self.mark = self.x;
        on_screen(Msg::Act(direction, fingers));
    }

    fn sideways(&self) -> bool {
        matches!(self.fired, Some("left" | "right"))
    }

    fn handle(&mut self, li: &Lib, kind: c_int, g: P) {
        let n = unsafe { (li.libinput_event_gesture_get_finger_count)(g) };
        if kind == SWIPE_BEGIN {
            self.reset();
            return;
        }
        if kind == SWIPE_UPDATE {
            self.x += unsafe { (li.libinput_event_gesture_get_dx_unaccelerated)(g) };
            self.y += unsafe { (li.libinput_event_gesture_get_dy_unaccelerated)(g) };
            if n < 3 {
                return; // two fingers belong to scrolling
            }
            if self.fired.is_none() {
                if self.x.abs() >= SIDE_MIN && self.x.abs() > 2.0 * self.y.abs() {
                    self.fire(if self.x < 0.0 { "left" } else { "right" }, n);
                } else if self.y.abs() >= SWIPE_MIN && self.y.abs() > self.x.abs() {
                    self.fire(if self.y < 0.0 { "up" } else { "down" }, n);
                }
            } else if n == 3 && self.sideways() {
                while (self.x - self.mark).abs() >= SWITCH_STEP {
                    let way = if self.x > self.mark { 1 } else { -1 };
                    self.mark += way as f64 * SWITCH_STEP;
                    on_screen(Msg::Step(way));
                }
            }
            return;
        }
        if kind == SWIPE_END {
            let cancelled = unsafe { (li.libinput_event_gesture_get_cancelled)(g) } != 0;
            let enough = if cancelled { SIDE_CANCELLED } else { SIDE_END };
            if n >= 3 && self.fired.is_none() && self.x.abs() >= enough && self.x.abs() > 1.5 * self.y.abs() {
                self.fire(if self.x < 0.0 { "left" } else { "right" }, n);
            }
            if n == 3 && self.sideways() {
                on_screen(Msg::Done);
            }
            log(&format!(
                "swipe fingers={n} x={:.0} y={:.0} -> {}{}",
                self.x,
                self.y,
                self.fired.unwrap_or("nothing"),
                if cancelled { " (cancelled)" } else { "" }
            ));
        }
    }
}

/// Read one touchpad until it goes away (true), or false when it cannot be opened.
fn listen(li: &Lib, node: &str) -> bool {
    let ctx = unsafe { (li.libinput_path_create_context)(&IFACE, std::ptr::null_mut()) };
    if ctx.is_null() {
        return false;
    }
    let path = CString::new(node).unwrap();
    let gone = (|| {
        if unsafe { (li.libinput_path_add_device)(ctx, path.as_ptr()) }.is_null() {
            return false;
        }
        log(&format!("listening on {node}"));
        let mut state = Gesture::new();
        let fd = unsafe { (li.libinput_get_fd)(ctx) };
        loop {
            unsafe { (li.libinput_dispatch)(ctx) };
            loop {
                let ev = unsafe { (li.libinput_get_event)(ctx) };
                if ev.is_null() {
                    break;
                }
                let kind = unsafe { (li.libinput_event_get_type)(ev) };
                if (SWIPE_BEGIN..=SWIPE_END).contains(&kind) {
                    let g = unsafe { (li.libinput_event_get_gesture_event)(ev) };
                    state.handle(li, kind, g);
                }
                unsafe { (li.libinput_event_destroy)(ev) };
                if kind == DEVICE_REMOVED {
                    return true;
                }
            }
            let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut pfd, 1, -1) };
            if !std::path::Path::new(node).exists() {
                return true;
            }
        }
    })();
    unsafe { (li.libinput_unref)(ctx) };
    gone
}

fn readable(node: &str) -> bool {
    let c = CString::new(node).unwrap();
    unsafe { libc::access(c.as_ptr(), libc::R_OK) == 0 }
}

/// Runs for the life of the program (its own thread): finds the touchpad and reads it,
/// waiting (and checking every 5 s) while it cannot be read.
pub fn wait_for_touchpad() {
    let Some(li) = Lib::load() else {
        log("libinput.so.10 is missing: no touchpad gestures");
        return;
    };
    let mut waiting = false;
    loop {
        let node = touchpads().into_iter().find(|n| readable(n));
        if node.as_deref().is_some_and(|n| listen(&li, n)) {
            waiting = false;
        } else if !waiting {
            log("waiting for permission to read the touchpad");
            waiting = true;
            if WATCH.load(Ordering::Relaxed) {
                return;
            }
        }
        std::thread::sleep(Duration::from_secs(5));
    }
}
