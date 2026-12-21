//! System events announced as banners (or in the island): Bluetooth devices connecting,
//! the charger, low battery (laptop and wireless devices), Wi-Fi.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Duration;

use glib::{SourceId, ToVariant, Variant};

use super::{Manager, BLUE, GREEN, ORANGE, RED};
use crate::island::lookup_value as lookup;

const UPOWER: &str = "org.freedesktop.UPower";
const UPOWER_PATH: &str = "/org/freedesktop/UPower";
const NM: &str = "org.freedesktop.NetworkManager";

pub struct Events {
    m: Weak<Manager>,
    bus: gio::DBusConnection,
    pending: RefCell<HashMap<String, SourceId>>,
    bt: RefCell<HashMap<String, bool>>,
    display: String,
    on_battery: RefCell<Option<bool>>,
    warned: RefCell<HashSet<u32>>,
    low_devices: RefCell<HashSet<String>>,
    wifi: RefCell<Option<String>>,
    me: Weak<Events>,
    alive: Cell<bool>,
}

fn round_half_even(v: f64) -> i64 {
    v.round_ties_even() as i64
}

impl Events {
    pub fn new(m: &Rc<Manager>) -> Option<Rc<Events>> {
        let bus = match gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) {
            Ok(b) => b,
            Err(e) => {
                super::log(&format!("no system events: {e}"));
                return None;
            }
        };
        let ev = Rc::new_cyclic(|me| Events {
            m: Rc::downgrade(m),
            bus,
            pending: RefCell::default(),
            bt: RefCell::default(),
            display: format!("{UPOWER_PATH}/devices/DisplayDevice"),
            on_battery: RefCell::new(None),
            warned: RefCell::default(),
            low_devices: RefCell::default(),
            wifi: RefCell::new(None),
            me: me.clone(),
            alive: Cell::new(true),
        });
        let objs = ev.bt_objects();
        {
            let mut bt = ev.bt.borrow_mut();
            for entry in objs.iter() {
                let path = entry.child_value(0).str().unwrap_or_default().to_string();
                if let Some(dev) = lookup(&entry.child_value(1), "org.bluez.Device1") {
                    bt.insert(path, lookup(&dev, "Connected").and_then(|v| v.get::<bool>()).unwrap_or(false));
                }
            }
        }
        *ev.on_battery.borrow_mut() = ev.get(UPOWER, UPOWER_PATH, UPOWER, "OnBattery").and_then(|v| v.get::<bool>());
        *ev.wifi.borrow_mut() = ev.wifi_now();
        ev.subscribe("org.bluez", |e, path, params| e.bt_changed(path, params));
        ev.subscribe(UPOWER, |e, path, params| e.power_changed(path, params));
        ev.subscribe(NM, |e, path, params| e.net_changed(path, params));
        let w = ev.me.clone();
        glib::timeout_add_seconds_local_once(20, move || {
            if let Some(e) = w.upgrade() {
                e.check_battery();
            }
        });
        Some(ev)
    }

    fn subscribe(&self, name: &str, handler: fn(&Events, &str, &Variant)) {
        let w = self.me.clone();
        self.bus.signal_subscribe(Some(name), Some("org.freedesktop.DBus.Properties"), Some("PropertiesChanged"),
            None, None, gio::DBusSignalFlags::NONE, move |_, _, path, _, _, params| {
                if let Some(e) = w.upgrade() {
                    handler(&e, path, params);
                }
            });
    }

    fn manager(&self) -> Option<Rc<Manager>> {
        self.m.upgrade()
    }

    fn get(&self, name: &str, path: &str, iface: &str, prop: &str) -> Option<Variant> {
        self.bus
            .call_sync(Some(name), path, "org.freedesktop.DBus.Properties", "Get",
                Some(&(iface, prop).to_variant()), None, gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE)
            .ok()
            .and_then(|r| r.child_value(0).as_variant())
    }

    /// Run `f` `ms` after the last call with the same key.
    fn debounce(&self, key: &str, ms: u64, f: impl FnOnce(&Events) + 'static) {
        if let Some(id) = self.pending.borrow_mut().remove(key) {
            id.remove();
        }
        let (w, k) = (self.me.clone(), key.to_string());
        let id = glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if let Some(e) = w.upgrade() {
                e.pending.borrow_mut().remove(&k);
                if e.alive.get() {
                    f(&e);
                }
            }
        });
        self.pending.borrow_mut().insert(key.to_string(), id);
    }

    // Bluetooth
    fn bt_objects(&self) -> Variant {
        self.bus
            .call_sync(Some("org.bluez"), "/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects",
                None, None, gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE)
            .map(|r| r.child_value(0))
            .unwrap_or_else(|_| Variant::from_variant(&().to_variant()).child_value(0))
    }

    fn bt_changed(&self, path: &str, params: &Variant) {
        let iface = params.child_value(0);
        if iface.str() == Some("org.bluez.Device1") && lookup(&params.child_value(1), "Connected").is_some() {
            let p = path.to_string();
            self.debounce(path, 1800, move |e| e.bt_announce(&p));
        }
    }

    fn bt_announce(&self, path: &str) {
        let objs = self.bt_objects();
        let info = lookup(&objs, path);
        let Some(info) = info else { return };
        let Some(dev) = lookup(&info, "org.bluez.Device1") else { return };
        let now = lookup(&dev, "Connected").and_then(|v| v.get::<bool>()).unwrap_or(false);
        if now == self.bt.borrow().get(path).copied().unwrap_or(false) {
            return;
        }
        self.bt.borrow_mut().insert(path.to_string(), now);
        let kind = lookup(&dev, "Icon").and_then(|v| v.str().map(String::from)).unwrap_or_default();
        let icon = match kind.as_str() {
            "audio-headset" | "audio-headphones" => "audio-headphones-symbolic",
            "audio-card" => "audio-speakers-symbolic",
            "input-keyboard" => "input-keyboard-symbolic",
            "input-mouse" => "input-mouse-symbolic",
            "input-gaming" => "input-gaming-symbolic",
            "phone" => "phone-symbolic",
            _ => "bluetooth-active-symbolic",
        };
        let mut text = if now { "Connected" } else { "Disconnected" }.to_string();
        let battery = lookup(&info, "org.bluez.Battery1")
            .and_then(|b| lookup(&b, "Percentage"))
            .and_then(|v| v.get::<u8>());
        if let (true, Some(b)) = (now, battery) {
            text += &format!(" · Battery {b}%");
        }
        let alias = lookup(&dev, "Alias")
            .and_then(|v| v.str().map(String::from))
            .unwrap_or_else(|| "Bluetooth device".into());
        if let Some(m) = self.manager() {
            m.event(&format!("bt:{path}"), icon, if now { BLUE } else { "#8e8e93" }, &alias, &text, false);
        }
    }

    // Power
    fn percent(&self) -> Option<i64> {
        self.get(UPOWER, &self.display, "org.freedesktop.UPower.Device", "Percentage")
            .and_then(|v| v.get::<f64>())
            .map(round_half_even)
    }

    fn power_changed(&self, path: &str, params: &Variant) {
        let changed = params.child_value(1);
        if lookup(&changed, "OnBattery").is_some() {
            self.debounce("ac", 800, |e| e.ac_announce());
        }
        if lookup(&changed, "Percentage").is_some() {
            if path == self.display {
                self.debounce("level", 1500, |e| e.check_battery());
            } else if !path.contains("battery_BAT") {
                let p = path.to_string();
                self.debounce(path, 1500, move |e| e.check_device(&p));
            }
        }
    }

    fn ac_announce(&self) {
        let Some(now) = self.get(UPOWER, UPOWER_PATH, UPOWER, "OnBattery").and_then(|v| v.get::<bool>()) else { return };
        if Some(now) == *self.on_battery.borrow() {
            return;
        }
        *self.on_battery.borrow_mut() = Some(now);
        let level = self.percent();
        let suffix = level.map(|l| format!(" · {l}%")).unwrap_or_default();
        let Some(m) = self.manager() else { return };
        if now {
            m.event("power", "battery-good-symbolic", ORANGE, "Charger unplugged",
                &format!("Running on battery{suffix}"), false);
            let w = self.me.clone();
            glib::timeout_add_seconds_local_once(7, move || {
                if let Some(e) = w.upgrade() {
                    e.check_battery();
                }
            });
        } else {
            self.warned.borrow_mut().clear();
            if let Some(id) = m.tag_id("lowbattery") {
                m.close(id, 3);
            }
            let full = level.is_some_and(|l| l >= 99);
            m.event("power", "battery-full-charging-symbolic", GREEN, "Charger connected",
                &format!("{}{suffix}", if full { "Fully charged" } else { "Charging" }), false);
        }
    }

    fn check_battery(&self) {
        let level = self.percent();
        let (Some(true), Some(level)) = (*self.on_battery.borrow(), level) else { return };
        let crossed: Vec<u32> = [20u32, 10, 5]
            .into_iter()
            .filter(|t| level <= *t as i64 && !self.warned.borrow().contains(t))
            .collect();
        if crossed.is_empty() {
            return;
        }
        self.warned.borrow_mut().extend(crossed.iter().copied());
        let serious = crossed.iter().min().is_some_and(|t| *t <= 10);
        if let Some(m) = self.manager() {
            m.event("lowbattery", "battery-caution-symbolic", RED,
                if serious { "Battery very low" } else { "Low battery" },
                &format!("{level}% remaining. Plug in the charger{}", if serious { " now." } else { "." }),
                serious);
        }
    }

    fn check_device(&self, path: &str) {
        let get = |p: &str| self.get(UPOWER, path, "org.freedesktop.UPower.Device", p);
        let level = get("Percentage").and_then(|v| v.get::<f64>());
        let model = get("Model").and_then(|v| v.str().map(String::from)).filter(|s| !s.is_empty());
        let (Some(level), Some(model)) = (level, model) else { return };
        if get("PowerSupply").and_then(|v| v.get::<bool>()) == Some(true) {
            return;
        }
        if 0.0 < level && level <= 15.0 && !self.low_devices.borrow().contains(path) {
            self.low_devices.borrow_mut().insert(path.to_string());
            if let Some(m) = self.manager() {
                m.event(&format!("low:{path}"), "battery-caution-symbolic", RED, &model,
                    &format!("Battery low · {}%", level as i64), false);
            }
        } else if level > 25.0 {
            self.low_devices.borrow_mut().remove(path);
        }
    }

    // Wi-Fi
    fn wifi_now(&self) -> Option<String> {
        let active = self.get(NM, "/org/freedesktop/NetworkManager", NM, "ActiveConnections")?;
        let iface = "org.freedesktop.NetworkManager.Connection.Active";
        for path in active.iter().filter_map(|p| p.str().map(String::from)) {
            let t = self.get(NM, &path, iface, "Type").and_then(|v| v.str().map(String::from));
            let s = self.get(NM, &path, iface, "State").and_then(|v| v.get::<u32>());
            if t.as_deref() == Some("802-11-wireless") && s == Some(2) {
                return self.get(NM, &path, iface, "Id").and_then(|v| v.str().map(String::from));
            }
        }
        None
    }

    fn net_changed(&self, _path: &str, params: &Variant) {
        let iface = params.child_value(0);
        let changed = params.child_value(1);
        if iface.str().is_some_and(|i| i.starts_with(NM))
            && ["ActiveConnections", "State", "PrimaryConnection"].iter().any(|k| lookup(&changed, k).is_some())
        {
            self.debounce("wifi", 3000, |e| e.wifi_announce());
        }
    }

    fn wifi_announce(&self) {
        let now = self.wifi_now();
        if now == *self.wifi.borrow() {
            return;
        }
        let before = self.wifi.replace(now.clone());
        let Some(m) = self.manager() else { return };
        match now {
            Some(name) => m.event("wifi", "network-wireless-signal-excellent-symbolic", BLUE, "Wi-Fi connected", &name, false),
            None => m.event("wifi", "network-wireless-offline-symbolic", "#8e8e93", "Wi-Fi disconnected",
                &before.unwrap_or_default(), false),
        }
    }
}
