//! System state for the controls: NetworkManager, BlueZ, PulseAudio, the backlight, Xfconf.
//! The functions here block (D-Bus calls, nmcli, pactl): the window runs them through `bg`.

use std::process::{Command, Stdio};
use std::time::Duration;

use glib::{ToVariant, Variant, VariantTy};

use crate::island::lookup_value as lookup;

/// Run `work` on a worker thread, then `done` with its result on the main loop.
pub fn bg<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    glib::MainContext::default().spawn_local(async move {
        match gio::spawn_blocking(work).await {
            Ok(r) => done(r),
            Err(_) => eprintln!("control-center: a background task failed"),
        }
    });
}

/// (exit status, stdout, stderr); 1 and the error when it could not run or took too long.
pub fn run(cmd: &[&str], timeout: u64) -> (i32, String, String) {
    let child = Command::new(cmd[0])
        .args(&cmd[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return (1, String::new(), e.to_string()),
    };
    // read the pipes on their own threads so a chatty command cannot block on a full pipe
    let out = child.stdout.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = std::io::Read::read_to_end(&mut s, &mut v);
            v
        })
    });
    let err = child.stderr.take().map(|mut s| {
        std::thread::spawn(move || {
            let mut v = Vec::new();
            let _ = std::io::Read::read_to_end(&mut s, &mut v);
            v
        })
    });
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let text = |h: Option<std::thread::JoinHandle<Vec<u8>>>| {
        h.and_then(|h| h.join().ok()).map(|v| String::from_utf8_lossy(&v).into_owned()).unwrap_or_default()
    };
    let (o, e) = (text(out), text(err));
    match status {
        Some(s) => (s.code().unwrap_or(1), o, e),
        None => (1, String::new(), format!("timed out after {timeout} seconds")),
    }
}

/// Start a program and forget it (like subprocess.Popen).
pub fn spawn(cmd: &[&str]) {
    if let Err(e) = Command::new(cmd[0]).args(&cmd[1..]).spawn() {
        eprintln!("control-center: could not start {}: {e}", cmd[0]);
    }
}

fn bus(kind: gio::BusType) -> Option<gio::DBusConnection> {
    gio::bus_get_sync(kind, gio::Cancellable::NONE).ok()
}

pub fn system_bus() -> Option<gio::DBusConnection> {
    bus(gio::BusType::System)
}

/// One D-Bus property (None if unavailable): much cheaper than starting nmcli etc.
fn dbus_get(conn: &gio::DBusConnection, name: &str, path: &str, iface: &str, prop: &str) -> Option<Variant> {
    conn.call_sync(Some(name), path, "org.freedesktop.DBus.Properties", "Get",
        Some(&(iface, prop).to_variant()), Some(VariantTy::new("(v)").unwrap()),
        gio::DBusCallFlags::NONE, 1500, gio::Cancellable::NONE)
        .ok()
        .and_then(|v| v.child_value(0).as_variant())
}

fn truthy(v: &Option<Variant>) -> bool {
    v.as_ref().is_some_and(|v| v.get::<bool>().unwrap_or(false))
}

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";

/// (Wi-Fi radio on, name of the connected Wi-Fi network or ""), from NetworkManager over D-Bus.
pub fn wifi_state() -> (bool, String) {
    let Some(sys) = system_bus() else { return (false, String::new()) };
    let on = truthy(&dbus_get(&sys, NM, NM_PATH, NM, "WirelessEnabled"));
    let mut ssid = String::new();
    let active = dbus_get(&sys, NM, NM_PATH, NM, "ActiveConnections");
    let iface = "org.freedesktop.NetworkManager.Connection.Active";
    for ac in active.iter().flat_map(|a| a.iter()).filter_map(|p| p.str().map(String::from)) {
        let t = dbus_get(&sys, NM, &ac, iface, "Type").and_then(|v| v.str().map(String::from));
        let s = dbus_get(&sys, NM, &ac, iface, "State").and_then(|v| v.get::<u32>());
        if t.as_deref() == Some("802-11-wireless") && s == Some(2) {
            // 2 = activated
            ssid = dbus_get(&sys, NM, &ac, iface, "Id").and_then(|v| v.str().map(String::from)).unwrap_or_default();
        }
    }
    (on, ssid)
}

#[derive(Clone, Debug)]
pub struct Network {
    pub ssid: String,
    pub signal: i32,
    pub secure: bool,
    pub active: bool,
    pub known: bool,
}

/// nmcli's terse output: fields split on colons that are not escaped with a backslash.
fn split_terse(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut prev = '\0';
    for ch in line.chars() {
        if ch == ':' && prev != '\\' {
            out.push(String::new());
        } else {
            out.last_mut().unwrap().push(ch);
        }
        prev = ch;
    }
    out
}

/// (known networks, other networks), the connected one first, then by signal.
pub fn wifi_networks(rescan: bool) -> (Vec<Network>, Vec<Network>) {
    let (_, saved, _) = run(&["nmcli", "-t", "-f", "NAME,TYPE", "con", "show"], 15);
    let known: Vec<String> = saved
        .lines()
        .filter(|l| l.ends_with(":802-11-wireless"))
        .map(|l| l.rsplit_once(':').unwrap().0.replace("\\:", ":"))
        .collect();
    let (_, out, _) = run(&["nmcli", "-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "dev", "wifi", "list",
        "--rescan", if rescan { "yes" } else { "no" }], 25);
    let mut nets: Vec<Network> = Vec::new();
    for l in out.lines() {
        let p = split_terse(l);
        if p.len() < 4 {
            continue;
        }
        let inuse = p[0] == "*";
        let ssid = p[1].replace("\\:", ":");
        let sig: i32 = if p[2].is_empty() { 0 } else { p[2].parse().unwrap_or(0) };
        let sec = &p[3];
        if ssid.is_empty() {
            continue;
        }
        let new = |was_active: bool| Network {
            ssid: ssid.clone(),
            signal: sig,
            secure: !sec.is_empty() && sec != "--",
            active: inuse || was_active,
            known: known.contains(&ssid),
        };
        match nets.iter_mut().find(|n| n.ssid == ssid) {
            None => nets.push(new(false)),
            Some(cur) if sig > cur.signal || inuse => *cur = new(cur.active),
            Some(_) => {}
        }
    }
    nets.sort_by_key(|n| (!n.active, -n.signal)); // stable, like Python's sorted
    let (k, o): (Vec<Network>, Vec<Network>) = nets.into_iter().partition(|n| n.known);
    (k, o)
}

#[derive(Clone, Debug)]
pub struct Device {
    pub path: String,
    pub mac: String,
    pub name: String,
    pub named: bool,
    pub paired: bool,
    pub connected: bool,
    pub icon: String,
    pub rssi: Option<i16>,
}

const BLUEZ: &str = "org.bluez";

/// (adapter path, powered, devices) straight from BlueZ over D-Bus.
pub fn bt_adapter_and_devices() -> Result<(Option<String>, bool, Vec<Device>), glib::Error> {
    let sys = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)?;
    let r = sys.call_sync(Some(BLUEZ), "/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects",
        None, None, gio::DBusCallFlags::NONE, 5000, gio::Cancellable::NONE)?;
    let objs = r.child_value(0);
    let mut entries: Vec<(String, Variant)> = objs
        .iter()
        .map(|e| (e.child_value(0).str().unwrap_or_default().to_string(), e.child_value(1)))
        .collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let (mut adapter, mut powered, mut devs) = (None, false, Vec::new());
    for (path, ifs) in entries {
        if let Some(a) = lookup(&ifs, "org.bluez.Adapter1") {
            if adapter.is_none() {
                adapter = Some(path.clone());
                powered = lookup(&a, "Powered").and_then(|v| v.get::<bool>()).unwrap_or(false);
            }
        }
        if let Some(d) = lookup(&ifs, "org.bluez.Device1") {
            let s = |k: &str| lookup(&d, k).and_then(|v| v.str().map(String::from));
            let b = |k: &str| lookup(&d, k).and_then(|v| v.get::<bool>()).unwrap_or(false);
            let mac = s("Address").unwrap_or_default();
            devs.push(Device {
                path,
                name: s("Alias").filter(|a| !a.is_empty()).unwrap_or_else(|| mac.clone()),
                mac,
                named: lookup(&d, "Name").is_some(),
                paired: b("Paired"),
                connected: b("Connected"),
                icon: s("Icon").unwrap_or_default(),
                rssi: lookup(&d, "RSSI").and_then(|v| v.get::<i16>()),
            });
        }
    }
    Ok((adapter, powered, devs))
}

/// (powered, paired devices)
pub fn bt_state() -> (bool, Vec<Device>) {
    match bt_adapter_and_devices() {
        Ok((_, on, devs)) => (on, devs.into_iter().filter(|d| d.paired).collect()),
        Err(_) => (false, vec![]),
    }
}

pub fn bt_icon(d: &Device) -> String {
    let n = format!("{}-symbolic", d.icon);
    if !d.icon.is_empty() && gtk::IconTheme::default().is_some_and(|t| gtk::prelude::IconThemeExt::has_icon(&t, &n)) {
        return n;
    }
    "bluetooth-active-symbolic".into()
}

/// (volume %, muted)
pub fn volume() -> (i32, bool) {
    let (_, out, _) = run(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"], 15);
    let v = regex::Regex::new(r"(\d+)%").unwrap().captures(&out).and_then(|c| c[1].parse().ok());
    let (_, mute, _) = run(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"], 15);
    (v.unwrap_or(50), mute.contains("yes"))
}

const BL: &str = "/sys/class/backlight";

/// (device, current, max) of the first backlight.
pub fn backlight() -> (Option<String>, i64, i64) {
    let r = (|| -> Option<(String, i64, i64)> {
        let mut devs: Vec<String> = std::fs::read_dir(BL).ok()?.flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        devs.sort();
        let dev = devs.into_iter().next()?;
        let read = |f: &str| std::fs::read_to_string(format!("{BL}/{dev}/{f}")).ok()?.trim().parse::<i64>().ok();
        Some((dev.clone(), read("brightness")?, read("max_brightness")?))
    })();
    match r {
        Some((d, c, m)) => (Some(d), c, m),
        None => (None, 0, 1),
    }
}

/// Through logind, which lets the user of the active session set it without a password.
pub fn set_backlight(dev: &str, value: f64) {
    if let Some(sys) = system_bus() {
        let _ = sys.call_sync(Some("org.freedesktop.login1"), "/org/freedesktop/login1/session/auto",
            "org.freedesktop.login1.Session", "SetBrightness",
            Some(&("backlight", dev, value as u32).to_variant()), None,
            gio::DBusCallFlags::NONE, 25000, gio::Cancellable::NONE);
    }
}

pub fn dnd_state() -> bool {
    let Some(s) = bus(gio::BusType::Session) else { return false };
    s.call_sync(Some("org.xfce.Xfconf"), "/org/xfce/Xfconf", "org.xfce.Xfconf", "GetProperty",
        Some(&("xfce4-notifyd", "/do-not-disturb").to_variant()), Some(VariantTy::new("(v)").unwrap()),
        gio::DBusCallFlags::NONE, 1500, gio::Cancellable::NONE)
        .ok()
        .and_then(|v| v.child_value(0).as_variant())
        .and_then(|v| v.get::<bool>())
        .unwrap_or(false) // property not set yet = off
}

pub fn rotation_locked() -> bool {
    let config = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(d) if !d.is_empty() => std::path::PathBuf::from(d),
        _ => crate::paths::home().join(".config"),
    };
    config.join("bobw/rotation-locked").exists()
}

pub fn wifi_icon_name(sig: i32) -> String {
    let lvl = if sig >= 75 { "excellent" } else if sig >= 50 { "good" } else if sig >= 25 { "ok" } else { "weak" };
    format!("network-wireless-signal-{lvl}-symbolic")
}

/// UUID of the saved connection with this name ("" when there is none).
pub fn con_uuid(ssid: &str) -> String {
    let (_, out, _) = run(&["nmcli", "-t", "-f", "NAME,UUID", "con", "show"], 15);
    for l in out.lines() {
        let (name, uuid) = l.rsplit_once(':').unwrap_or(("", l));
        if name.replace("\\:", ":") == ssid {
            return uuid.to_string();
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terse() {
        assert_eq!(split_terse("*:My\\:Net:70:WPA2"), vec!["*", "My\\:Net", "70", "WPA2"]);
        assert_eq!(split_terse(" ::0:"), vec![" ", "", "0", ""]);
    }
}
