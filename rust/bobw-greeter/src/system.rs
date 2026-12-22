//! Screens, lid, touchscreen and accelerometer: the parts that ask other programs or /sys.

use crate::py;
use gtk::prelude::*;
use gtk::{gdk, glib};
use serde_json::Value;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const BUILTIN: [&str; 3] = ["eDP", "LVDS", "DSI"]; // the laptop's own screen

pub fn builtin(name: &str) -> bool {
    BUILTIN.iter().any(|b| name.starts_with(b))
}

pub struct Out {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

/// subprocess.run(args, capture_output=True, text=True, timeout=…): None when it could not
/// start or ran out of time (then it is killed)
pub fn run(args: &[&str], timeout: Duration) -> Option<Out> {
    let mut child = Command::new(args[0]).args(&args[1..]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    let mut so = child.stdout.take()?;
    let mut se = child.stderr.take()?;
    let t1 = std::thread::spawn(move || { let mut b = Vec::new(); let _ = so.read_to_end(&mut b); b });
    let t2 = std::thread::spawn(move || { let mut b = Vec::new(); let _ = se.read_to_end(&mut b); b });
    let end = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let out = t1.join().unwrap_or_default();
    let err = t2.join().unwrap_or_default();
    Some(Out {
        code: status.code(),
        stdout: universal(&String::from_utf8_lossy(&out)),
        stderr: universal(&String::from_utf8_lossy(&err)),
    })
}

/// text mode's newline handling
fn universal(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

pub fn lid_closed() -> bool {
    let Ok(rd) = std::fs::read_dir("/proc/acpi/button/lid") else { return false };
    rd.flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .any(|e| std::fs::read(e.path().join("state")).is_ok_and(|b| String::from_utf8_lossy(&b).contains("closed")))
}

// The desktop (touch-to-laptop, mac-lock) writes its screen layout here: which screens are
// on, where, turned which way, and which one is the main one.
const SESSION_LAYOUT: &str = "/var/lib/bobw-greeter/screens.json";

pub fn connected_outputs() -> Vec<String> {
    let r = run(&["xrandr", "--query"], Duration::from_secs(5));
    let text = r.map(|r| r.stdout).unwrap_or_default();
    let mut v: Vec<String> = py::splitlines(&text)
        .into_iter()
        .filter(|l| !l.starts_with(' ') && l.contains(" connected"))
        .map(|l| py::split(l)[0].to_string())
        .collect();
    v.sort();
    v
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.is_f64() => "float",
        Value::Number(_) => "int",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// int(value) as Python does it; Err(None) for the errors apply_session_layout caught,
/// Err(Some(line)) for one it did not (it ended the greeter)
fn py_int(v: &Value) -> Result<i128, Option<String>> {
    match v {
        Value::Bool(b) => Ok(*b as i128),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(i as i128)
            } else if let Some(u) = n.as_u64() {
                Ok(u as i128)
            } else {
                let f = n.as_f64().unwrap_or(f64::NAN);
                if f.is_nan() {
                    Err(None)
                } else if f.is_infinite() {
                    Err(Some("OverflowError: cannot convert float infinity to integer".into()))
                } else {
                    Ok(f.trunc() as i128)
                }
            }
        }
        Value::String(s) => py::int(s).ok_or(None),
        _ => Err(None),
    }
}

/// What `w * h` gave in Python for JSON values: a number, a repeated string or list, or
/// None for a TypeError
#[derive(Clone)]
enum Product {
    Num(f64),
    Str(String),
    List(Vec<Value>),
}

fn count(v: &Value) -> Option<i64> {
    match v {
        Value::Bool(b) => Some(*b as i64),
        Value::Number(n) => n.as_i64(),
        _ => None,
    }
}

fn product(a: &Value, b: &Value) -> Option<Product> {
    let numeric = |v: &Value| match v {
        Value::Bool(b) => Some(*b as u8 as f64),
        Value::Number(n) => n.as_f64(),
        _ => None,
    };
    if let (Some(x), Some(y)) = (numeric(a), numeric(b)) {
        return Some(Product::Num(x * y));
    }
    let (seq, n) = match (a, b) {
        (Value::String(_) | Value::Array(_), n) => (a, count(n)?),
        (n, Value::String(_) | Value::Array(_)) => (b, count(n)?),
        _ => return None,
    };
    let n = n.clamp(0, 1 << 20) as usize;
    Some(match seq {
        Value::String(s) => Product::Str(s.repeat(n)),
        Value::Array(l) => Product::List(l.iter().cloned().cycle().take(l.len() * n).collect()),
        _ => return None,
    })
}

/// a > b as Python compares them; None for a TypeError
fn greater(a: &Product, b: &Product) -> Option<bool> {
    fn cmp_values(a: &[Value], b: &[Value]) -> Option<std::cmp::Ordering> {
        let num = |v: &Value| match v {
            Value::Bool(b) => Some(*b as u8 as f64),
            Value::Number(n) => n.as_f64(),
            _ => None,
        };
        for (x, y) in a.iter().zip(b) {
            let o = match (x, y) {
                (Value::String(x), Value::String(y)) => x.cmp(y),
                _ if x == y => continue,
                _ => num(x)?.partial_cmp(&num(y)?)?,
            };
            if o != std::cmp::Ordering::Equal {
                return Some(o);
            }
        }
        Some(a.len().cmp(&b.len()))
    }
    match (a, b) {
        (Product::Num(x), Product::Num(y)) => Some(x > y),
        (Product::Str(x), Product::Str(y)) => Some(x > y),
        (Product::List(x), Product::List(y)) => Some(cmp_values(x, y)? == std::cmp::Ordering::Greater),
        _ => None,
    }
}

/// A command-line argument from the layout file: a string, or the TypeError / ValueError
/// subprocess raised (which ended the Python greeter)
fn arg(v: &Value) -> String {
    match v {
        Value::String(s) if s.contains('\0') => py::crash("ValueError: embedded null byte"),
        Value::String(s) => s.clone(),
        other => py::crash(&format!("TypeError: expected str, bytes or os.PathLike object, not {}", type_name(other))),
    }
}

/// The xrandr command for the saved layout (its arguments still as they were in the file),
/// the main screen's name and how many screens are on
fn layout_command() -> Option<(Vec<Value>, String, usize)> {
    let text = std::fs::read(SESSION_LAYOUT).ok()?;
    let text = String::from_utf8(text).ok()?;
    let data: Value = serde_json::from_str(&text).ok()?;
    let obj = data.as_object()?;
    let on = obj.get("on")?;
    let connected = obj.get("connected")?;
    let now = connected_outputs();
    let same = connected.as_array().is_some_and(|a| a.len() == now.len() && a.iter().zip(&now).all(|(x, y)| x.as_str() == Some(y.as_str())));
    if !same || truthy(obj.get("lid_closed")?) != lid_closed() || !truthy(on) {
        return None;
    }
    let on = on.as_object()?; // anything else failed in `.items()`
    let s = |t: &str| Value::String(t.to_string());
    let mut cmd: Vec<Value> = vec![s("xrandr")];
    for n in &now {
        if !on.contains_key(n) {
            cmd.extend([s("--output"), s(n), s("--off")]);
        }
    }
    for (n, sc) in on {
        let sc = sc.as_object()?;
        cmd.extend([s("--output"), s(n)]);
        match sc.get("mode") {
            Some(m) if truthy(m) => cmd.extend([s("--mode"), m.clone()]),
            _ => cmd.push(s("--auto")),
        }
        let int = |v: Option<&Value>| match py_int(v?) {
            Ok(i) => Some(i),
            Err(Some(line)) => py::crash(&line), // not among the errors it caught
            Err(None) => None,
        };
        let x = int(sc.get("x"))?;
        let y = int(sc.get("y"))?;
        let rot = sc.get("rotate").filter(|r| truthy(r)).cloned().unwrap_or_else(|| s("normal"));
        cmd.extend([s("--pos"), s(&format!("{x}x{y}")), s("--rotate"), rot]);
    }
    let primary = on.iter().find(|(_, sc)| sc.get("primary").is_some_and(truthy)).map(|(n, _)| n.clone());
    let main = match primary.filter(|n| !n.is_empty()) {
        Some(n) => n,
        None => {
            // max(on, key=lambda n: on[n]['w'] * on[n]['h']): the first of the largest
            let mut best: Option<(&String, Product)> = None;
            for (n, sc) in on {
                let sc = sc.as_object()?;
                let a = product(sc.get("w")?, sc.get("h")?)?;
                let bigger = match &best {
                    None => true,
                    Some((_, b)) => greater(&a, b)?,
                };
                if bigger {
                    best = Some((n, a));
                }
            }
            best?.0.clone()
        }
    };
    cmd.extend([s("--output"), s(&main), s("--primary")]);
    Some((cmd, main, on.len()))
}

/// Set the screens up as the desktop had them when it was locked, so the password box is
/// where the user is looking: this X server starts with every screen on, side by side, the
/// laptop screen first (lit even behind a folded or closed lid). Used only when the same
/// screens are plugged in and the lid is as it was. Returns the main screen's name, or None
/// when the layout was not used.
pub fn apply_session_layout() -> Option<String> {
    let (cmd, main, n_on) = layout_command()?;
    let cmd: Vec<String> = cmd.iter().map(arg).collect();
    let args: Vec<&str> = cmd.iter().map(|s| s.as_str()).collect();
    match run(&args, Duration::from_secs(5)) {
        Some(r) if r.code == Some(0) => {}
        r => {
            eprintln!("screen layout not applied: {}", r.map(|r| r.stderr).unwrap_or_else(|| "None".into()));
            return None;
        }
    }
    // wait until GDK has seen the change
    let display = gdk::Display::default()?;
    let end = Instant::now() + Duration::from_secs(3);
    while Instant::now() < end {
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        let p = display.primary_monitor();
        if display.n_monitors() as usize == n_on && p.is_some_and(|p| p.model().as_deref() == Some(main.as_str())) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Some(main)
}

/// X spreads the touchscreen over all screens; keep it on the laptop's own.
pub fn map_touch_to_builtin() {
    let r = run(&["xrandr", "--listactivemonitors"], Duration::from_secs(5));
    let text = r.map(|r| r.stdout).unwrap_or_default();
    let names: Vec<String> = py::splitlines(&text)
        .into_iter()
        .skip(1)
        .filter_map(|l| py::split(l).last().map(|s| s.to_string()))
        .collect();
    if let Some(b) = names.iter().find(|n| builtin(n)) {
        for t in touchscreens() {
            run(&["xinput", "map-to-output", &t, b], Duration::from_secs(5));
        }
    }
}

/// The screen that gets the clock, picture and password box: the one named `want` (the
/// desktop's main screen), else the primary one, unless the lid is closed and a monitor is
/// attached. The login/lock screen runs on a fresh X server where the laptop screen is
/// still on (and usually primary) behind the lid.
pub fn main_monitor(display: &gdk::Display, mons: &[gdk::Monitor], want: Option<&str>) -> gdk::Monitor {
    if let Some(w) = want {
        if let Some(m) = mons.iter().find(|m| m.model().as_deref() == Some(w)) {
            return m.clone();
        }
    }
    let primary = match display.primary_monitor().or_else(|| mons.first().cloned()) {
        Some(p) => p,
        None => py::crash("IndexError: list index out of range"),
    };
    if lid_closed() {
        let model = |m: &gdk::Monitor| m.model().map(|s| s.to_string()).unwrap_or_default();
        let ext: Vec<&gdk::Monitor> = mons.iter().filter(|m| !builtin(&model(m))).collect();
        if !ext.is_empty() && builtin(&model(&primary)) {
            let area = |m: &gdk::Monitor| { let g = m.geometry(); g.width() as i64 * g.height() as i64 };
            let mut best = ext[0];
            for m in &ext[1..] {
                if area(m) > area(best) {
                    best = m;
                }
            }
            return best.clone();
        }
    }
    primary
}

pub fn touchscreens() -> Vec<String> {
    let Some(r) = run(&["xinput", "list", "--name-only"], Duration::from_secs(3)) else { return vec![] };
    // a switched-off device is listed with a leading "~" (floating)
    py::splitlines(&r.stdout)
        .into_iter()
        .filter(|n| n.to_lowercase().contains("touchscreen"))
        .map(|n| py::strip(py::strip(n).trim_start_matches(['\u{223c}', '~'])).to_string())
        .collect()
}

/// Touchscreen on/off on this screen's own X server. The lock screen runs on a separate
/// one, so the desktop's touch-to-laptop switching it off doesn't reach here; a closed lid
/// presses on the touchscreen and makes phantom touches.
pub fn set_touch(on: bool) {
    for t in touchscreens() {
        run(&["xinput", if on { "enable" } else { "disable" }, &t], Duration::from_secs(3));
    }
}

const TILT_IN: f64 = 55.0; // as touch-gestures: screen leaning back this far = tablet
const TILT_OUT: f64 = 45.0;
const SIDEWAYS: f64 = 0.6; // share of gravity across the screen: held sideways

/// Laptop or tablet/tent, from the accelerometer in the screen (this Yoga's firmware never
/// says when it is folded back). Same rule as the desktop's touch-gestures.
pub struct Posture {
    dev: Option<std::path::PathBuf>,
    pub tablet: bool,
    seen: bool,
    count: u32,
}

impl Posture {
    pub fn new() -> Posture {
        let mut ds: Vec<std::path::PathBuf> = std::fs::read_dir("/sys/bus/iio/devices")
            .map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("iio:device")).map(|e| e.path()).collect())
            .unwrap_or_default();
        ds.sort();
        let dev = ds.into_iter().find(|d| {
            std::fs::read(d.join("name")).is_ok_and(|b| String::from_utf8_lossy(&b).contains("accel")) && d.join("in_accel_z_raw").exists()
        });
        Posture { dev, tablet: false, seen: false, count: 0 }
    }

    fn judge(&self, was: bool) -> bool {
        let Some(d) = &self.dev else { return was };
        let read = |a: &str| std::fs::read(d.join(format!("in_accel_{a}_raw"))).ok().and_then(|b| py::int(&String::from_utf8_lossy(&b)));
        let (Some(x), Some(y), Some(z)) = (read("x"), read("y"), read("z")) else { return was };
        let (x, y, z) = (x as f64, y as f64, z as f64);
        let g = (x * x + y * y + z * z).sqrt();
        if g < 1.0 {
            return was;
        }
        if x.abs() > SIDEWAYS * g || y > SIDEWAYS * g {
            return true; // sideways, or upside down
        }
        let tilt = (-z).atan2(-y).to_degrees(); // 0: upright, 90: flat, face up
        if tilt > TILT_IN {
            return true;
        }
        if tilt < TILT_OUT {
            return false;
        }
        was
    }

    pub fn judge_now(&mut self) {
        let t = self.dev.is_some() && self.judge(false);
        self.tablet = t;
        self.seen = t;
    }

    /// Called each second; true when the posture has just changed (seen twice running).
    pub fn poll(&mut self) -> bool {
        if self.dev.is_none() {
            return false;
        }
        let seen = self.judge(self.tablet);
        if seen != self.seen {
            self.seen = seen;
            self.count = 1;
        } else if seen != self.tablet {
            self.count += 1;
            if self.count >= 2 {
                self.tablet = seen;
                return true;
            }
        }
        false
    }
}

fn last_user_path() -> std::path::PathBuf {
    glib::user_cache_dir().join("bobw-greeter").join("last-user")
}

pub fn read_last_user() -> Option<String> {
    // (a name that is not UTF-8 stopped the Python greeter; it is now read as no name)
    let b = std::fs::read(last_user_path()).ok()?;
    let s = String::from_utf8(b).ok()?;
    let s = py::strip(&s);
    (!s.is_empty()).then(|| s.to_string())
}

pub fn save_last_user(name: Option<&str>) {
    let Some(name) = name.filter(|n| !n.is_empty()) else { return };
    let p = last_user_path();
    if let Some(d) = p.parent() {
        if std::fs::create_dir_all(d).is_err() {
            return;
        }
    }
    let _ = std::fs::write(p, name);
}
