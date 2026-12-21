//! auto-rotate: turns the laptop screen with the device, as Windows does on a 2-in-1: fold it
//! into a tablet or tent and hold it any way up. Reads the accelerometer through
//! iio-sensor-proxy.
//!
//! Rotation Lock (Control Center tile, or `auto-rotate --toggle-lock`) keeps the screen the way
//! it is now. The screen only turns while the lid is open and the laptop screen is the only one
//! on (with a monitor attached the screens would no longer line up). touch-to-laptop maps the
//! touchscreen to the turned screen again by itself.
//!
//! App windows keep their place: the window manager squeezes windows into a portrait screen, so
//! where each one was is remembered for each screen shape and put back when the screen turns
//! back to that shape (a window you moved in between is moved back too).
//!
//!   auto-rotate                 run (autostarted at login)
//!   auto-rotate --toggle-lock   lock / unlock; prints "locked" or "unlocked"
//!   auto-rotate --status        prints "locked" or "unlocked"
//!
//! The same program as the Python `auto-rotate` it replaces. The window places were kept
//! through libwnck there; here they are read and set the way libwnck does it, straight over X,
//! so no toolkit is loaded.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gio::prelude::*;
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

const BUILTIN: [&str; 3] = ["eDP", "LVDS", "DSI"];
/// seconds between checks that the screen still matches the sensor
const CHECK: u32 = 3;
/// ms after a turn before windows are put back (the WM moves them first)
const SETTLE: u64 = 1200;

fn turn(orientation: &str) -> Option<&'static str> {
    match orientation {
        "normal" => Some("normal"),
        "bottom-up" => Some("inverted"),
        "left-up" => Some("left"),
        "right-up" => Some("right"),
        _ => None,
    }
}

fn lock_path() -> PathBuf {
    let cfg = std::env::var("XDG_CONFIG_HOME").ok().filter(|s| !s.is_empty()).map(PathBuf::from);
    let cfg = cfg.unwrap_or_else(|| home().join(".config"));
    cfg.join("bobw").join("rotation-locked")
}

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

fn log(msg: &str) {
    let path = home().join(".cache/auto-rotate.log");
    let big = std::fs::metadata(&path).is_ok_and(|m| m.len() > 100_000);
    let f = std::fs::OpenOptions::new().write(true).create(true).append(!big).truncate(big).open(&path);
    if let Ok(mut f) = f {
        let _ = writeln!(f, "{} {msg}", clock());
    }
}

/// The local time as HH:MM:SS.
fn clock() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

fn locked() -> bool {
    lock_path().exists()
}

fn set_locked(on: bool) {
    let p = lock_path();
    if on {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let _ = std::fs::write(&p, "");
    } else if p.exists() {
        let _ = std::fs::remove_file(&p);
    }
}

fn lid_closed() -> bool {
    let Ok(d) = std::fs::read_dir("/proc/acpi/button/lid") else { return false };
    let mut lids: Vec<PathBuf> = d.flatten().map(|e| e.path().join("state")).filter(|p| p.exists()).collect();
    lids.sort();
    lids.iter().any(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("closed")))
}

/// Run a command: (exit code, stdout, stderr), or Err with why it couldn't run / took too long.
fn run(args: &[&str], timeout: u64) -> Result<(i32, String, String), String> {
    let mut child = Command::new(args[0])
        .args(&args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{e}"))?;
    let read = |mut r: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut b = vec![];
            let _ = r.read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let out = read(Box::new(child.stdout.take().unwrap()));
    let err = read(Box::new(child.stderr.take().unwrap()));
    let end = Instant::now() + Duration::from_secs(timeout);
    let code = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st.code().unwrap_or(-1),
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("TimeoutExpired({:?}, {timeout})", args));
            }
        }
    };
    Ok((code, out.join().unwrap_or_default(), err.join().unwrap_or_default()))
}

/// The screen's size from `xrandr --current` (`current W x H`), as it is or turned.
fn shape(out: &str, turned: bool) -> Option<String> {
    let mut rest = out;
    while let Some(i) = rest.find("current ") {
        rest = &rest[i + 8..];
        let w = rest.bytes().take_while(u8::is_ascii_digit).count();
        if w == 0 {
            continue;
        }
        let Some(r) = rest[w..].strip_prefix(" x ") else { continue };
        let h = r.bytes().take_while(u8::is_ascii_digit).count();
        if h == 0 {
            continue;
        }
        let (w, h): (u64, u64) = (rest[..w].parse().ok()?, r[..h].parse().ok()?);
        return Some(if turned { format!("{h}x{w}") } else { format!("{w}x{h}") });
    }
    None
}

/// Screens that are on, as the Python regex read them:
/// `^(\S+) connected(?: primary)? \d+x\d+\+-?\d+\+-?\d+ ?(left|right|inverted)?`
fn screens_on(out: &str) -> Vec<(String, &'static str)> {
    fn digits(s: &str, neg: bool) -> Option<&str> {
        let s = if neg { s.strip_prefix('-').unwrap_or(s) } else { s };
        let n = s.bytes().take_while(u8::is_ascii_digit).count();
        (n > 0).then(|| &s[n..])
    }
    let mut on = vec![];
    for l in out.lines() {
        let n = l.find(char::is_whitespace).unwrap_or(l.len());
        if n == 0 {
            continue;
        }
        let Some(r) = l[n..].strip_prefix(" connected") else { continue };
        let r = r.strip_prefix(" primary").unwrap_or(r);
        let geom = (|| {
            let r = digits(r.strip_prefix(' ')?, false)?;
            let r = digits(r.strip_prefix('x')?, false)?;
            let r = digits(r.strip_prefix('+')?, true)?;
            digits(r.strip_prefix('+')?, true)
        })();
        let Some(r) = geom else { continue };
        let r = r.strip_prefix(' ').unwrap_or(r);
        let rot = ["left", "right", "inverted"].into_iter().find(|t| r.starts_with(t)).unwrap_or("normal");
        on.push((l[..n].to_string(), rot));
    }
    on
}

// ---- window places, read and set as libwnck does it

type Geometry = (i32, i32, i32, i32);

struct Windows {
    c: RustConnection,
    root: u32,
    a: HashMap<&'static str, u32>,
    saved: HashMap<String, HashMap<u32, Geometry>>,
}

const ATOMS: [&str; 15] = [
    "_NET_CLIENT_LIST", "_NET_WM_WINDOW_TYPE", "_NET_WM_STATE", "_NET_WM_STATE_MAXIMIZED_HORZ",
    "_NET_WM_STATE_MAXIMIZED_VERT", "_NET_WM_STATE_FULLSCREEN", "_NET_FRAME_EXTENTS",
    "_GTK_FRAME_EXTENTS", "_NET_MOVERESIZE_WINDOW", "_NET_WM_WINDOW_TYPE_NORMAL",
    "_NET_WM_WINDOW_TYPE_DIALOG", "_NET_WM_WINDOW_TYPE_UTILITY", "_NET_WM_WINDOW_TYPE_DESKTOP",
    "_NET_WM_WINDOW_TYPE_DOCK", "_NET_WM_WINDOW_TYPE_TOOLBAR",
];
/// The other window types libwnck knows (a window's first known type is its type).
const OTHER_TYPES: [&str; 9] = [
    "_NET_WM_WINDOW_TYPE_MENU", "_NET_WM_WINDOW_TYPE_SPLASH", "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
    "_NET_WM_WINDOW_TYPE_POPUP_MENU", "_NET_WM_WINDOW_TYPE_TOOLTIP", "_NET_WM_WINDOW_TYPE_NOTIFICATION",
    "_NET_WM_WINDOW_TYPE_COMBO", "_NET_WM_WINDOW_TYPE_DND", "_NET_WM_WINDOW_TYPE_SPLASHSCREEN",
];

impl Windows {
    fn new() -> Result<Windows, String> {
        let (c, n) = RustConnection::connect(None).map_err(|e| format!("{e}"))?;
        let root = c.setup().roots[n].root;
        let mut a = HashMap::new();
        let names: Vec<&'static str> = ATOMS.iter().chain(OTHER_TYPES.iter()).copied().collect();
        let cookies: Vec<_> = names.iter().map(|n| c.intern_atom(false, n.as_bytes())).collect::<Result<_, _>>().map_err(|e| format!("{e}"))?;
        for (n, ck) in names.iter().zip(cookies) {
            a.insert(*n, ck.reply().map_err(|e| format!("{e}"))?.atom);
        }
        Ok(Windows { c, root, a, saved: HashMap::new() })
    }

    fn prop32(&self, w: u32, prop: &str, ty: impl Into<u32>) -> Result<Option<Vec<u32>>, String> {
        let ck = self.c.get_property(false, w, self.a[prop], ty, 0, 1024).map_err(|e| format!("{e}"))?;
        match ck.reply() {
            Ok(r) if r.format == 32 => Ok(Some(r.value32().map(|v| v.collect()).unwrap_or_default())),
            Ok(_) => Ok(None),
            Err(x11rb::errors::ReplyError::X11Error(_)) => Ok(None),
            Err(e) => Err(format!("{e}")),
        }
    }

    /// The window's frame: left, right, top, bottom (CSD shadows count as negative).
    fn frame(&self, w: u32) -> Result<[i32; 4], String> {
        if let Some(v) = self.prop32(w, "_NET_FRAME_EXTENTS", AtomEnum::CARDINAL)? {
            if v.len() == 4 {
                return Ok([v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32]);
            }
        }
        if let Some(v) = self.prop32(w, "_GTK_FRAME_EXTENTS", AtomEnum::CARDINAL)? {
            if v.len() == 4 {
                return Ok([-(v[0] as i32), -(v[1] as i32), -(v[2] as i32), -(v[3] as i32)]);
            }
        }
        Ok([0; 4])
    }

    /// The window's client area on the screen (None when the window is gone).
    fn client(&self, w: u32) -> Result<Option<Geometry>, String> {
        let g = self.c.get_geometry(w).map_err(|e| format!("{e}"))?;
        let t = self.c.translate_coordinates(w, self.root, 0, 0).map_err(|e| format!("{e}"))?;
        let (Ok(g), Ok(t)) = (g.reply(), t.reply()) else { return Ok(None) };
        Ok(Some((t.dst_x.into(), t.dst_y.into(), g.width.into(), g.height.into())))
    }

    /// Windows of the kinds the window manager squeezes: (id, frame, geometry with the frame).
    fn movable(&self) -> Result<Vec<(u32, [i32; 4], Geometry)>, String> {
        let list = self.prop32(self.root, "_NET_CLIENT_LIST", AtomEnum::WINDOW)?.unwrap_or_default();
        let known: Vec<u32> = ATOMS[9..].iter().chain(OTHER_TYPES.iter()).map(|n| self.a[n]).collect();
        let ok_types = [self.a["_NET_WM_WINDOW_TYPE_NORMAL"], self.a["_NET_WM_WINDOW_TYPE_DIALOG"], self.a["_NET_WM_WINDOW_TYPE_UTILITY"]];
        let big = [self.a["_NET_WM_STATE_MAXIMIZED_HORZ"], self.a["_NET_WM_STATE_MAXIMIZED_VERT"], self.a["_NET_WM_STATE_FULLSCREEN"]];
        let mut out = vec![];
        for w in list {
            let types = self.prop32(w, "_NET_WM_WINDOW_TYPE", AtomEnum::ATOM)?.unwrap_or_default();
            let ty = match types.iter().find(|t| known.contains(t)) {
                Some(t) => *t,
                None => {
                    // no known type: a dialog if it belongs to another window, else normal
                    let tr = self.c.get_property(false, w, AtomEnum::WM_TRANSIENT_FOR, AtomEnum::WINDOW, 0, 1).map_err(|e| format!("{e}"))?;
                    let transient = tr.reply().ok().and_then(|r| r.value32().and_then(|mut v| v.next())).is_some_and(|v| v != 0);
                    if transient { self.a["_NET_WM_WINDOW_TYPE_DIALOG"] } else { self.a["_NET_WM_WINDOW_TYPE_NORMAL"] }
                }
            };
            if !ok_types.contains(&ty) {
                continue; // desktop, dock, widgets: they place themselves
            }
            let state = self.prop32(w, "_NET_WM_STATE", AtomEnum::ATOM)?.unwrap_or_default();
            if state.iter().any(|s| big.contains(s)) {
                continue; // the window manager sizes those to the screen
            }
            let f = self.frame(w)?;
            let Some((x, y, cw, ch)) = self.client(w)? else { continue };
            out.push((w, f, (x - f[0], y - f[2], cw + f[0] + f[1], ch + f[2] + f[3])));
        }
        Ok(out)
    }

    fn remember(&mut self, shape: &str) -> Result<(), String> {
        let m = self.movable()?.into_iter().map(|(w, _, g)| (w, g)).collect();
        self.saved.insert(shape.to_string(), m);
        Ok(())
    }

    fn restore(&self, shape: &str) -> Result<(), String> {
        let empty = HashMap::new();
        let saved = self.saved.get(shape).unwrap_or(&empty);
        let mut n = 0;
        for (w, f, g) in self.movable()? {
            let Some(&s) = saved.get(&w) else { continue };
            if g == s {
                continue;
            }
            // _NET_MOVERESIZE_WINDOW: north-west gravity, x/y/width/height given, sent as an
            // application, for the client area (the frame taken off again)
            let flags = 1 | (0xF << 8) | (1 << 12);
            let data = [flags, (s.0 + f[0]) as u32, (s.1 + f[2]) as u32, (s.2 - f[0] - f[1]) as u32, (s.3 - f[2] - f[3]) as u32];
            let ev = xproto::ClientMessageEvent::new(32, w, self.a["_NET_MOVERESIZE_WINDOW"], data);
            let mask = xproto::EventMask::SUBSTRUCTURE_NOTIFY | xproto::EventMask::SUBSTRUCTURE_REDIRECT;
            self.c.send_event(false, self.root, mask, ev).map_err(|e| format!("{e}"))?;
            n += 1;
        }
        self.c.flush().map_err(|e| format!("{e}"))?;
        if n > 0 {
            log(&format!("put {n} window(s) back for {shape}"));
        }
        Ok(())
    }
}

// ---- the turning

struct State {
    windows: Option<Windows>,
    sensor: Option<gio::DBusProxy>,
    pending: Option<glib::SourceId>,
}

thread_local! {
    static STATE: RefCell<State> = const { RefCell::new(State { windows: None, sensor: None, pending: None }) };
}

fn orientation() -> Option<String> {
    STATE.with_borrow(|st| st.sensor.as_ref()?.cached_property("AccelerometerOrientation")?.get::<String>())
}

fn rotate(orientation: Option<String>) {
    let Some(want) = orientation.as_deref().and_then(turn) else { return };
    if locked() || lid_closed() {
        return;
    }
    // --current: no probing of the video ports, which can take seconds
    let out = match run(&["xrandr", "--current"], 5) {
        Ok((_, out, _)) => out,
        Err(e) => return log(&format!("could not read the screens: {e}")),
    };
    let on = screens_on(&out);
    let builtin: Vec<&(String, &str)> = on.iter().filter(|(n, _)| BUILTIN.iter().any(|b| n.starts_with(b))).collect();
    if on.len() != 1 || builtin.is_empty() || builtin[0].1 == want {
        return;
    }
    let (name, from) = (&builtin[0].0, builtin[0].1);
    log(&format!("{}: turning {name} from {from} to {want}", orientation.as_deref().unwrap_or("")));
    let upright = |r: &str| r == "normal" || r == "inverted";
    let before = shape(&out, false);
    let after = shape(&out, upright(from) != upright(want));
    STATE.with_borrow_mut(|st| {
        if let (Some(w), Some(b)) = (st.windows.as_mut(), &before) {
            if let Err(e) = w.remember(b) {
                log(&format!("could not note the windows: {e}")); // never let this stop the screen turning
            }
        }
    });
    match run(&["xrandr", "--output", name, "--rotate", want], 10) {
        Ok((0, _, _)) => {}
        Ok((_, _, err)) => return log(&format!("xrandr failed: {}", err.trim())),
        Err(e) => return log(&format!("xrandr failed: {e}")),
    }
    let has_windows = STATE.with_borrow(|st| st.windows.is_some());
    if let Some(after) = after.filter(|a| has_windows && Some(a) != before.as_ref()) {
        glib::timeout_add_local_once(Duration::from_millis(SETTLE), move || {
            STATE.with_borrow(|st| {
                if let Err(e) = st.windows.as_ref().unwrap().restore(&after) {
                    log(&format!("could not put the windows back: {e}"));
                }
            })
        });
    }
}

/// Turn once the reading has settled.
fn soon() {
    let old = STATE.with_borrow_mut(|st| st.pending.take());
    if let Some(id) = old {
        id.remove();
    }
    let id = glib::timeout_add_local_once(Duration::from_millis(350), || {
        STATE.with_borrow_mut(|st| st.pending = None);
        rotate(orientation());
    });
    STATE.with_borrow_mut(|st| st.pending = Some(id));
}

fn appeared(conn: &gio::DBusConnection, name: &str) {
    let p = match gio::DBusProxy::new_sync(conn, gio::DBusProxyFlags::NONE, None, Some(name),
                                           "/net/hadess/SensorProxy", "net.hadess.SensorProxy", gio::Cancellable::NONE) {
        Ok(p) => p,
        Err(e) => return eprintln!("auto-rotate: {}", e.message()),
    };
    let has = p.cached_property("HasAccelerometer").and_then(|v| v.get::<bool>());
    if has != Some(true) {
        return;
    }
    if let Err(e) = p.call_sync("ClaimAccelerometer", None, gio::DBusCallFlags::NONE, 3000, gio::Cancellable::NONE) {
        return eprintln!("auto-rotate: {}", e.message());
    }
    p.connect_local("g-properties-changed", false, |_| {
        soon();
        None
    });
    STATE.with_borrow_mut(|st| st.sensor = Some(p));
    soon();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |a: &str| args.iter().any(|x| x == a);
    if has("--toggle-lock") {
        set_locked(!locked());
    }
    if has("--toggle-lock") || has("--status") {
        println!("{}", if locked() { "locked" } else { "unlocked" });
        return;
    }
    match Windows::new() {
        Ok(w) => STATE.with_borrow_mut(|st| st.windows = Some(w)),
        Err(e) => log(&format!("windows will not be put back: {e}")),
    }

    let _watch = gio::bus_watch_name(
        gio::BusType::System,
        "net.hadess.SensorProxy",
        gio::BusNameWatcherFlags::NONE,
        |conn, name, _owner| appeared(&conn, name),
        |_, _| STATE.with_borrow_mut(|st| st.sensor = None),
    );

    // unlocking turns the screen to the way the device is held now
    let lock = lock_path();
    let _ = std::fs::create_dir_all(lock.parent().unwrap_or(Path::new("/")));
    let mon = gio::File::for_path(&lock).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE);
    if let Ok(m) = &mon {
        m.connect_changed(|_, _, _, _| {
            if !locked() {
                soon();
            }
        });
    }

    // A missed or failed turn must not leave the screen stuck (upside down in laptop mode,
    // say): every few seconds make sure the screen matches the sensor.
    glib::timeout_add_seconds_local(CHECK, || {
        if STATE.with_borrow(|st| st.sensor.is_some() && st.pending.is_none()) {
            rotate(orientation());
        }
        glib::ControlFlow::Continue
    });
    let main = Rc::new(glib::MainLoop::new(None, false));
    let m = main.clone();
    glib::unix_signal_add_local(libc::SIGINT, move || {
        m.quit(); // Ctrl+C ends it quietly, as in the Python one
        glib::ControlFlow::Break
    });
    log("started");
    main.run();
}
