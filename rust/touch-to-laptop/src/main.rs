//! touch-to-laptop: keeps the laptop's touchscreen on the laptop's own screen, and handles
//! the lid and mirrored screens when a monitor is attached.
//!
//! - With a second monitor attached, X spreads the touchscreen over all screens, so a touch
//!   lands on the wrong one. This maps it to the built-in screen (eDP/LVDS/DSI).
//! - Lid closed: the touchscreen is switched off (a closed lid presses on it and makes phantom
//!   touches). With a monitor attached the built-in screen is switched off too, and the
//!   monitor takes over. Opening the lid puts the screens back as they were. The login screen
//!   switches the touchscreen off for a closed lid too, on this same X server, so it is also
//!   switched on when this starts with the lid open.
//! - Mirrored screens: each screen has its own top bar and dock, and mirrored they sit on top
//!   of each other (doubled icons). The extra copies are hidden while mirrored by pointing
//!   them at a screen name that doesn't exist ("HDMI-1~mirrored"), which makes xfce4-panel
//!   hide them; the real name is put back once the screens are apart.
//! - Laptop screen off (lid closed): the laptop's own top bar and dock move to the monitor and
//!   the monitor's copies are hidden. Only the laptop's top bar has the system tray (Wi-Fi,
//!   Bluetooth, clipboard...: Xfce allows one tray), so otherwise those icons were missing on
//!   the monitor. They move back when the laptop screen comes on again; which bars were moved
//!   is kept in ~/.config/touch-to-laptop-panels.json, also across a reboot.
//! - xfce4-panel hides and shows a bar when its screen goes away or comes back, but leaves the
//!   hidden bar's invisible hover strip at the screen edge, on top of the strip of the bar
//!   that is still there, and the bar stops sliding in. So when the set of bars that should
//!   be showing changes, the panel is restarted once (about a second). The panel can also
//!   leave such a strip behind later on its own (seen after a restart with the laptop screen
//!   off). So whenever a panel window appears, and a few seconds after each restart, the
//!   panel's hover strips are compared: two with exactly the same place and size mean one
//!   is a hidden bar's, covering the real one, and the panel is restarted once more (at most
//!   once a minute, and not again if that did not help).
//! - The lock screen runs on a separate X server that knows nothing of this layout. So the
//!   layout is written to /var/lib/bobw-greeter/screens.json each time it changes, and the
//!   lock screen sets its screens the same way. `touch-to-laptop --save-layout` writes it once
//!   and exits (mac-lock runs that just before locking).
//!
//! Runs at start and whenever screens change or the lid moves; sleeps in between. The same
//! program as the Python `touch-to-laptop` it replaces: it runs the same commands (xrandr,
//! xinput, xfconf-query, xfce4-panel) and keeps the same files, written as Python's json did.

#[path = "../../bobw/src/pyjson.rs"]
#[allow(dead_code)]
mod pyjson;

use std::collections::{BTreeMap, HashSet};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use x11rb::connection::Connection;
use x11rb::protocol::randr::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

const BUILTIN: [&str; 3] = ["eDP", "LVDS", "DSI"];
/// suffix on a panel's output-name while hidden
const HIDDEN: &str = "~mirrored";
const GREETER_LAYOUT: &str = "/var/lib/bobw-greeter/screens.json";

fn builtin(name: &str) -> bool {
    BUILTIN.iter().any(|b| name.starts_with(b))
}

/// Programs we start get the signals we keep for ourselves (see main) unblocked again.
fn unblock_signals() -> std::io::Result<()> {
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::pthread_sigmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
    }
    Ok(())
}

/// Run a command and return what it printed ("" when it can't run or takes over 5 s).
fn run(args: &[&str]) -> String {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(args[0]);
    c.args(&args[1..]).stdout(Stdio::piped()).stderr(Stdio::null());
    unsafe { c.pre_exec(unblock_signals) };
    let child = c.spawn();
    let Ok(mut child) = child else { return String::new() };
    let mut out = child.stdout.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut b = vec![];
        let _ = out.read_to_end(&mut b);
        b
    });
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(5)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return String::new();
            }
        }
    }
    String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned()
}

/// Start a program on its own (its own session, output thrown away), reaped when it ends.
fn start(args: &[&str]) {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(args[0]);
    c.args(&args[1..]).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            unblock_signals()
        });
    }
    if let Ok(mut child) = c.spawn() {
        std::thread::spawn(move || child.wait());
    }
}

fn lid_files() -> Vec<String> {
    let mut out = vec![];
    if let Ok(d) = std::fs::read_dir("/proc/acpi/button/lid") {
        for e in d.flatten() {
            let p = e.path().join("state");
            if p.exists() {
                out.push(p.to_string_lossy().into_owned());
            }
        }
    }
    out.sort();
    out
}

fn lid_closed(lids: &[String]) -> bool {
    lids.iter().any(|p| std::fs::read_to_string(p).is_ok_and(|t| t.contains("closed")))
}

/// One screen as `xrandr --query` shows it: None when connected but off.
type Screens = Vec<(String, Option<Map<String, Value>>)>;

fn get<'a>(scr: &'a Screens, name: &str) -> Option<&'a Option<Map<String, Value>>> {
    scr.iter().find(|(n, _)| n == name).map(|(_, s)| s)
}

/// Digits at the start of s (with an optional minus when `neg`): (number text, rest).
fn number(s: &str, neg: bool) -> Option<(&str, &str)> {
    let start = usize::from(neg && s.starts_with('-'));
    let n = s[start..].bytes().take_while(|b| b.is_ascii_digit()).count();
    (n > 0).then(|| s.split_at(start + n))
}

/// The head line of a connected output, as the Python regex read it:
/// `^(\S+) connected( primary)?(?: (\d+)x(\d+)\+(-?\d+)\+(-?\d+))?(?: (left|right|inverted))?`
fn head(line: &str) -> Option<(String, Option<Map<String, Value>>)> {
    let name_len = line.find(char::is_whitespace).unwrap_or(line.len());
    if name_len == 0 {
        return None;
    }
    let (name, rest) = line.split_at(name_len);
    let mut rest = rest.strip_prefix(" connected")?;
    let primary = match rest.strip_prefix(" primary") {
        Some(r) => {
            rest = r;
            true
        }
        None => false,
    };
    let geom = (|| {
        let r = rest.strip_prefix(' ')?;
        let (w, r) = number(r, false)?;
        let (h, r) = number(r.strip_prefix('x')?, false)?;
        let (x, r) = number(r.strip_prefix('+')?, true)?;
        let (y, r) = number(r.strip_prefix('+')?, true)?;
        Some(((w.parse::<i64>().ok()?, h.parse::<i64>().ok()?, x.parse::<i64>().ok()?, y.parse::<i64>().ok()?), r))
    })();
    let Some(((w, h, x, y), r)) = geom else { return Some((name.into(), None)) };
    let rotate = ["left", "right", "inverted"]
        .iter()
        .find(|t| r.strip_prefix(' ').is_some_and(|r| r.starts_with(*t)))
        .copied()
        .unwrap_or("normal");
    let mut m = Map::new();
    m.insert("mode".into(), Value::Null);
    m.insert("w".into(), json!(w));
    m.insert("h".into(), json!(h));
    m.insert("x".into(), json!(x));
    m.insert("y".into(), json!(y));
    m.insert("rotate".into(), json!(rotate));
    m.insert("primary".into(), json!(primary));
    Some((name.into(), Some(m)))
}

/// [(name, None (connected, off) or {mode, w, h, x, y, rotate, primary})], in xrandr's order.
fn screens() -> Screens {
    let mut out: Screens = vec![];
    let mut cur: Option<String> = None;
    for l in run(&["xrandr", "--query"]).lines() {
        if !l.starts_with(' ') {
            cur = None;
            if let Some((name, s)) = head(l) {
                cur = Some(name.clone());
                match out.iter_mut().find(|(n, _)| *n == name) {
                    Some(e) => e.1 = s,
                    None => out.push((name, s)),
                }
            }
        } else if let Some(c) = &cur {
            if let Some((_, Some(s))) = out.iter_mut().find(|(n, _)| n == c) {
                if l.contains('*') && s.get("mode").is_some_and(|m| !truthy(m)) {
                    if let Some(first) = l.split_whitespace().next() {
                        s.insert("mode".into(), json!(first));
                    }
                }
            }
        }
    }
    out
}

/// Python's truthiness of a JSON value.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn int(v: Option<&Value>) -> i64 {
    v.and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))).unwrap_or(0)
}

fn text<'a>(v: Option<&'a Value>) -> &'a str {
    v.and_then(Value::as_str).unwrap_or("")
}

// ---- what we switched off, so opening the lid can put it back (kept across a restart of
// this program, forgotten on reboot)

struct Files {
    state: String,
    moved: String,
}

fn load_obj(path: &str) -> Option<Map<String, Value>> {
    let t = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str::<Value>(&t).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

impl Files {
    fn load(&self) -> Map<String, Value> {
        load_obj(&self.state).unwrap_or_default()
    }

    fn save(&self, st: &Map<String, Value>) {
        if st.is_empty() {
            let _ = std::fs::remove_file(&self.state);
            return;
        }
        let _ = std::fs::write(&self.state, pyjson::dumps_flat(&Value::Object(st.clone())));
    }

    /// {panel id: its own screen} for laptop bars moved to a monitor.
    fn load_moved(&self) -> Map<String, Value> {
        load_obj(&self.moved).unwrap_or_default()
    }

    fn save_moved(&self, m: &Map<String, Value>) {
        if !m.is_empty() {
            let _ = std::fs::write(&self.moved, pyjson::dumps_flat(&Value::Object(m.clone())));
        } else if std::path::Path::new(&self.moved).exists() {
            let _ = std::fs::remove_file(&self.moved);
        }
    }
}

fn touchscreens() -> Vec<String> {
    run(&["xinput", "list", "--name-only"])
        .lines()
        .filter(|n| n.to_lowercase().contains("touchscreen"))
        .map(|n| device_name(n).to_string())
        .collect()
}

/// The name as xinput takes it: a switched-off device is listed with a leading "∼"
/// (floating), and xinput finds no device by that name.
fn device_name(listed: &str) -> &str {
    listed.trim().trim_start_matches(['\u{223c}', '~']).trim()
}

/// Switch the built-in screen off and let the monitor(s) take over.
fn builtin_off(scr: &Screens, st: &mut Map<String, Value>) {
    let layout: Map<String, Value> =
        scr.iter().filter_map(|(n, s)| s.as_ref().map(|s| (n.clone(), Value::Object(s.clone())))).collect();
    st.insert("layout".into(), Value::Object(layout));
    let ext: Vec<&(String, Option<Map<String, Value>>)> = scr.iter().filter(|(n, _)| !builtin(n)).collect();
    let on: Vec<(&String, &Map<String, Value>)> = ext.iter().filter_map(|(n, s)| s.as_ref().map(|s| (n, s))).collect();
    let mut cmd: Vec<String> = vec!["xrandr".into()];
    if on.is_empty() {
        // monitor plugged in but off: switch it on
        cmd.extend(["--output", &ext[0].0, "--auto", "--pos", "0x0", "--primary"].map(String::from));
    } else {
        // close the gap the laptop screen leaves (monitor to the right or below it)
        let mx = on.iter().map(|(_, s)| int(s.get("x"))).min().unwrap_or(0);
        let my = on.iter().map(|(_, s)| int(s.get("y"))).min().unwrap_or(0);
        let prim = on.iter().find(|(_, s)| s.get("primary").is_some_and(truthy)).unwrap_or(&on[0]).0;
        for (n, s) in &on {
            cmd.extend(["--output".into(), (*n).clone(), "--pos".into(),
                        format!("{}x{}", int(s.get("x")) - mx, int(s.get("y")) - my)]);
            if *n == prim {
                cmd.push("--primary".into());
            }
        }
    }
    for (n, s) in scr {
        if builtin(n) && s.is_some() {
            cmd.extend(["--output".into(), n.clone(), "--off".into()]);
        }
    }
    run(&cmd.iter().map(String::as_str).collect::<Vec<_>>());
}

/// Put the screens back as they were before the lid closed.
fn restore(scr: &Screens, st: &Map<String, Value>) {
    let empty = Map::new();
    let layout = st.get("layout").and_then(Value::as_object).unwrap_or(&empty);
    let mut cmd: Vec<String> = vec!["xrandr".into()];
    for (n, sv) in layout {
        if get(scr, n).is_none() {
            continue; // unplugged meanwhile
        }
        let s = sv.as_object().unwrap_or(&empty);
        cmd.extend(["--output".into(), n.clone(), "--pos".into(),
                    format!("{}x{}", int(s.get("x")), int(s.get("y"))), "--rotate".into(), text(s.get("rotate")).into()]);
        match s.get("mode").filter(|m| truthy(m)) {
            Some(m) => cmd.extend(["--mode".into(), text(Some(m)).into()]),
            None => cmd.push("--auto".into()),
        }
        if s.get("primary").is_some_and(truthy) {
            cmd.push("--primary".into());
        }
    }
    if !layout.keys().any(|n| get(scr, n).is_some() && builtin(n)) {
        for (n, _) in scr.iter().filter(|(n, _)| builtin(n)) {
            cmd.extend(["--output".into(), n.clone(), "--auto".into()]);
        }
    }
    if cmd.len() > 1 {
        run(&cmd.iter().map(String::as_str).collect::<Vec<_>>());
    }
}

/// [(panel id, output-name)] for every panel.
fn panels() -> Vec<(String, String)> {
    let ids: Vec<String> = run(&["xfconf-query", "-c", "xfce4-panel", "-p", "/panels"])
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_numeric()))
        .map(String::from)
        .collect();
    let mut out: Vec<(String, String)> = vec![];
    for i in ids {
        let o = run(&["xfconf-query", "-c", "xfce4-panel", "-p", &format!("/panels/panel-{i}/output-name")]);
        let o = o.trim().to_string();
        match out.iter_mut().find(|(k, _)| *k == i) {
            Some(e) => e.1 = o,
            None => out.push((i, o)),
        }
    }
    out
}

fn set_panel_output(i: &str, name: &str) {
    run(&["xfconf-query", "-c", "xfce4-panel", "-p", &format!("/panels/panel-{i}/output-name"), "-s", name]);
}

fn strip_hidden(out: &str) -> String {
    out.strip_suffix(HIDDEN).unwrap_or(out).to_string()
}

/// Mirrored screens: hide the copies of the bars (the laptop's stay).
/// Laptop screen off: its bars move to the main monitor, whose own bars are hidden.
fn arrange_panels(f: &Files, scr: &Screens) {
    let mut sorted: Vec<&(String, Option<Map<String, Value>>)> = scr.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut groups: BTreeMap<(i64, i64, i64, i64), Vec<&str>> = BTreeMap::new();
    for (n, s) in &sorted {
        if let Some(s) = s {
            let k = (int(s.get("x")), int(s.get("y")), int(s.get("w")), int(s.get("h")));
            groups.entry(k).or_default().push(n);
        }
    }
    let mut hide: HashSet<&str> = HashSet::new();
    for names in groups.values() {
        if names.len() > 1 {
            let keep = names.iter().copied().find(|n| builtin(n)).unwrap_or(names[0]);
            hide.extend(names.iter().copied().filter(|n| *n != keep));
        }
    }
    let active: Vec<&str> = sorted.iter().filter(|(_, s)| s.is_some()).map(|(n, _)| n.as_str()).collect();
    // monitor that gets the laptop's bars
    let mut host: Option<&str> = None;
    if !active.is_empty() && !active.iter().any(|n| builtin(n)) {
        let primary = |n: &&str| get(scr, n).and_then(|s| s.as_ref()).is_some_and(|s| s.get("primary").is_some_and(truthy));
        host = Some(active.iter().copied().find(primary).unwrap_or(active[0]));
    }
    let mut moved = f.load_moved();
    let cur = panels();
    let home: Vec<(String, String)> = cur
        .iter()
        .map(|(i, out)| {
            let h = moved.get(i).filter(|v| truthy(v)).and_then(Value::as_str).map(String::from);
            (i.clone(), h.unwrap_or_else(|| strip_hidden(out)))
        })
        .collect();
    if host.is_some() && !home.iter().any(|(_, h)| builtin(h)) {
        host = None; // no laptop bars to move
    }
    for ((i, out), (_, h)) in cur.iter().zip(&home) {
        let want = match host {
            Some(host) if builtin(h) => {
                moved.insert(i.clone(), json!(h));
                host.to_string()
            }
            _ => {
                moved.remove(i);
                if hide.contains(h.as_str()) || Some(h.as_str()) == host { format!("{h}{HIDDEN}") } else { h.clone() }
            }
        };
        if *out != want {
            set_panel_output(i, &want);
        }
    }
    f.save_moved(&moved);
}

fn show_all_panels(f: &Files) {
    let moved = f.load_moved();
    for (i, out) in panels() {
        if let Some(m) = moved.get(&i) {
            set_panel_output(&i, text(Some(m)));
        } else if out.ends_with(HIDDEN) {
            set_panel_output(&i, &strip_hidden(&out));
        }
    }
    f.save_moved(&Map::new());
}

/// Panels whose screen is on (and not hidden as a mirror copy).
fn visible_panels(scr: &Screens) -> HashSet<String> {
    let active: HashSet<&str> = scr.iter().filter(|(_, s)| s.is_some()).map(|(n, _)| n.as_str()).collect();
    panels().into_iter().filter(|(_, out)| active.contains(out.as_str())).map(|(i, _)| i).collect()
}

/// Running xfce4-panel processes (not leftover zombies).
fn panel_pids() -> HashSet<u32> {
    let mut out = HashSet::new();
    let Ok(d) = std::fs::read_dir("/proc") else { return out };
    for e in d.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|p| p.parse::<u32>().ok()) else { continue };
        let Ok(st) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
        let (Some(a), Some(b)) = (st.find('('), st.rfind(')')) else { continue };
        if &st[a + 1..b] == "xfce4-panel" && st[b + 2..].chars().next() != Some('Z') {
            out.insert(pid);
        }
    }
    out
}

fn restart_panel() {
    std::thread::sleep(Duration::from_secs(1)); // let the panel take in the new screens first
    let old = panel_pids();
    start(&["xfce4-panel", "-r"]);
    // The session manager starts it again; if it doesn't (the panel lost its link to the
    // session), start it ourselves so the top bar and dock never just disappear.
    for _ in 0..16 {
        std::thread::sleep(Duration::from_millis(500));
        let now = panel_pids();
        if now.difference(&old).next().is_some() {
            return; // a new panel is up
        }
        if !now.is_empty() {
            continue; // old one still shutting down
        }
    }
    if panel_pids().is_empty() {
        start(&["xfce4-panel"]);
    }
}

/// Tell the lock screen which screens are on, where, and which one is the main one.
fn save_greeter_layout(scr: &Screens, lids: &[String]) {
    let dir = std::ffi::CString::new("/var/lib/bobw-greeter").unwrap();
    if unsafe { libc::access(dir.as_ptr(), libc::W_OK) } != 0 || !scr.iter().any(|(_, s)| s.is_some()) {
        return;
    }
    let mut names: Vec<&str> = scr.iter().map(|(n, _)| n.as_str()).collect();
    names.sort();
    let on: Map<String, Value> =
        scr.iter().filter_map(|(n, s)| s.as_ref().map(|s| (n.clone(), Value::Object(s.clone())))).collect();
    let data = json!({"lid_closed": lid_closed(lids), "connected": names, "on": on});
    if std::fs::read_to_string(GREETER_LAYOUT).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) == Some(data.clone()) {
        return;
    }
    let tmp = format!("{GREETER_LAYOUT}.tmp");
    if std::fs::write(&tmp, pyjson::dumps_flat(&data)).is_ok() {
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644));
        let _ = std::fs::rename(&tmp, GREETER_LAYOUT);
    }
}

/// Two of the panel's hover strips (the thin windows an auto-hiding bar leaves at the screen
/// edge) in exactly the same place: one belongs to a bar that is hidden and covers the other.
fn stray_strip(c: &RustConnection, root: u32) -> bool {
    let Ok(tree) = c.query_tree(root).map_err(|_| ()).and_then(|ck| ck.reply().map_err(|_| ())) else { return false };
    let class: Vec<_> = tree.children.iter()
        .map(|&w| c.get_property(false, w, xproto::AtomEnum::WM_CLASS, xproto::AtomEnum::STRING, 0, 64).ok())
        .collect();
    let attrs: Vec<_> = tree.children.iter().map(|&w| c.get_window_attributes(w).ok()).collect();
    let geoms: Vec<_> = tree.children.iter().map(|&w| c.get_geometry(w).ok()).collect();
    let mut seen: HashSet<(i16, i16, u16, u16)> = HashSet::new();
    for ((ck, a), g) in class.into_iter().zip(attrs).zip(geoms) {
        let (Some(Ok(cl)), Some(Ok(a)), Some(Ok(g))) =
            (ck.map(|k| k.reply()), a.map(|k| k.reply()), g.map(|k| k.reply())) else { continue };
        if !cl.value.starts_with(b"xfce4-panel\0") || a.map_state != xproto::MapState::VIEWABLE {
            continue;
        }
        let thin = g.height <= 3 || g.width <= 3;
        if thin && !seen.insert((g.x, g.y, g.width, g.height)) {
            return true;
        }
    }
    false
}

/// Restarts of the panel for a stray strip: at most once a minute, and not again while one
/// did not help (until the strips are fine again).
struct StripFix {
    last: Option<Instant>,
    gave_up: bool,
}

impl StripFix {
    /// true when it restarted the panel
    fn check(&mut self, c: &RustConnection, root: u32) -> bool {
        if !stray_strip(c, root) {
            self.gave_up = false;
            return false;
        }
        if self.gave_up {
            return false;
        }
        if self.last.is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            eprintln!("touch-to-laptop: a stray hover strip is still there after restarting the panel");
            self.gave_up = true;
            return false;
        }
        eprintln!("touch-to-laptop: a hidden bar's hover strip covers a visible one: restarting the panel");
        self.last = Some(Instant::now());
        restart_panel();
        true
    }
}

struct App {
    files: Files,
    lids: Vec<String>,
    /// visible_panels() after the last apply()
    shown: Option<HashSet<String>>,
}

impl App {
    fn apply(&mut self) {
        let mut st = self.files.load();
        let closed = lid_closed(&self.lids);
        let scr = screens();
        let others = scr.iter().any(|(n, _)| !builtin(n));
        let builtin_on = scr.iter().any(|(n, s)| builtin(n) && s.is_some());

        // touchscreen: off while the lid is closed. At start the login screen may have left it
        // off, with nothing about it in our state
        let starting = self.shown.is_none();
        if closed && !st.contains_key("touch_off") {
            let t = touchscreens();
            for name in &t {
                run(&["xinput", "disable", name]);
            }
            st.insert("touch_off".into(), json!(t));
        } else if !closed && (st.remove("touch_off").is_some() || starting) {
            for name in touchscreens() {
                run(&["xinput", "enable", &name]);
            }
        }

        // built-in screen: off while the lid is closed and a monitor is attached
        if closed && others && builtin_on && !st.contains_key("layout") {
            builtin_off(&scr, &mut st);
        } else if st.contains_key("layout") && (!closed || !others) {
            restore(&scr, &st);
            st.remove("layout");
        }
        self.files.save(&st);

        let scr = screens();
        save_greeter_layout(&scr, &self.lids);
        arrange_panels(&self.files, &scr);
        let now = visible_panels(&scr);
        if self.shown.as_ref().is_some_and(|s| *s != now) {
            restart_panel();
        }
        self.shown = Some(now);
        if let Some((b, _)) = scr.iter().find(|(n, s)| s.is_some() && builtin(n)) {
            for t in touchscreens() {
                run(&["xinput", "map-to-output", &t, b]);
            }
        }
    }
}

fn main() {
    let lids = lid_files();
    if std::env::args().skip(1).any(|a| a == "--save-layout") {
        save_greeter_layout(&screens(), &lids);
        std::process::exit(0);
    }
    let rt = std::env::var("XDG_RUNTIME_DIR").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/tmp".into());
    let home = std::env::var("HOME").unwrap_or_default();
    let uid = unsafe { libc::getuid() };
    let files = Files {
        state: format!("{rt}/touch-to-laptop-{uid}.json"),
        moved: format!("{home}/.config/touch-to-laptop-panels.json"),
    };

    // SIGTERM, SIGINT and SIGHUP put every bar back on its own screen, then end the program
    // (whatever it was doing, as the Python one did)
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for sg in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut set, sg);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        let (state, moved) = (files.state.clone(), files.moved.clone());
        std::thread::spawn(move || {
            let mut sig = 0;
            libc::sigwait(&set, &mut sig);
            show_all_panels(&Files { state, moved }); // never leave panels hidden behind us
            libc::_exit(0);
        });
    }

    let Ok((c, n)) = RustConnection::connect(None) else {
        eprintln!("touch-to-laptop: no display");
        std::process::exit(1)
    };
    let root = c.setup().roots[n].root;
    match c.randr_select_input(root, randr::NotifyMask::SCREEN_CHANGE) {
        Ok(ck) => ck.ignore_error(),
        Err(_) => std::process::exit(1),
    }
    // windows appearing: a panel window may bring a stray hover strip
    let aux = xproto::ChangeWindowAttributesAux::new().event_mask(xproto::EventMask::SUBSTRUCTURE_NOTIFY);
    if let Ok(ck) = c.change_window_attributes(root, &aux) {
        ck.ignore_error();
    }
    let _ = c.flush();
    let fd = c.stream().as_raw_fd();
    // (screens changed, a window appeared)
    let drain = || {
        let (mut screens, mut mapped) = (false, false);
        loop {
            match c.poll_for_event() {
                Ok(Some(Event::MapNotify(_))) => mapped = true,
                Ok(Some(Event::RandrScreenChangeNotify(_))) => screens = true,
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(_) => {
                    eprintln!("touch-to-laptop: lost the connection to the X server");
                    std::process::exit(1)
                }
            }
        }
        (screens, mapped)
    };

    let mut app = App { files, lids, shown: None };
    let mut fix = StripFix { last: None, gave_up: false };
    app.apply();
    let mut lid = lid_closed(&app.lids);
    // when to compare the hover strips (a few seconds after start, a restart or a new window)
    let mut check_at = Some(Instant::now() + Duration::from_secs(4));
    loop {
        // the lid has no X event: peek each second
        let mut timeout: i32 = if app.lids.is_empty() { -1 } else { 1000 };
        if let Some(t) = check_at {
            let left = t.saturating_duration_since(Instant::now()).as_millis().min(60_000) as i32;
            timeout = if timeout < 0 { left } else { timeout.min(left) };
        }
        let mut p = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
        let r = unsafe { libc::poll(&mut p, 1, timeout) };
        let (screens, mapped) = if r > 0 { drain() } else { (false, false) };
        if mapped {
            check_at = Some(Instant::now() + Duration::from_millis(1500));
        }
        if screens || lid_closed(&app.lids) != lid {
            std::thread::sleep(Duration::from_millis(700)); // let a burst of screen changes settle
            drain();
            app.apply();
            lid = lid_closed(&app.lids);
            drain(); // our own xrandr changes: already handled
            check_at = Some(Instant::now() + Duration::from_secs(4));
            continue;
        }
        if check_at.is_some_and(|t| Instant::now() >= t) {
            check_at = None;
            if fix.check(&c, root) {
                drain();
                check_at = Some(Instant::now() + Duration::from_secs(4));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::device_name;

    #[test]
    fn a_switched_off_device_keeps_its_plain_name() {
        assert_eq!(device_name("\u{223c} ELAN Touchscreen"), "ELAN Touchscreen");
        assert_eq!(device_name("~ ELAN Touchscreen"), "ELAN Touchscreen");
        assert_eq!(device_name("ELAN Touchscreen"), "ELAN Touchscreen");
    }
}
