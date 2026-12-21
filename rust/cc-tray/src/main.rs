//! macOS-style Wi-Fi and Bluetooth icons for the Xfce top bar.
//! Clicking an icon opens the matching Control Center view right under it.
//! Uses D-Bus (NetworkManager, BlueZ): no polling of command-line tools.
//!
//! To save memory and start-up time this one always-running process also hosts:
//!   - the Control Center itself (so it opens at once), also reachable through
//!     $XDG_RUNTIME_DIR/control-center.fifo (see cc-open)
//!   - the volume popup (volume-hud, fed by volume-key through its pipe)
//!   - the Blueman tray blocker (holds org.blueman.Tray)
//!   - the AT_SPI_BUS guard
//!   - the notification banners (mac-notify), while they are switched on
//!   - the top-bar island (mac-island), which then also shows the volume and brightness levels
//!     and the charger, Bluetooth and Wi-Fi messages
//!   - touchpad gestures, Task View, the app switcher and Win+arrow snapping (mac-gestures),
//!     while they are switched on
//!
//! What is not in Rust yet (the desktop widgets) runs in one Python host: the Python
//! cc-tray started with `--rest`, kept at ~/.local/share/bobw/python/cc-tray. It ends when this
//! program ends. See rust/PLAN.md.

use std::cell::{Cell, RefCell};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::rc::Rc;
use std::time::Duration;

use bobw::status_icon::StatusIcon;
use bobw::{a11y_guard, autostart, blueman_blocker, control_center, gestures, island, notify, paths, theme, volume_hud, warn};
use glib::{Variant, VariantTy};
use gtk::prelude::*;

const SIZE: i32 = 16;

thread_local! {
    /// The hosted Control Center (None: start it as its own program).
    static CC: RefCell<Option<Rc<control_center::App>>> = const { RefCell::new(None) };
}

/// Open the Control Center: the hosted one, or else control-center itself (which hands the
/// request to whichever Control Center already runs).
fn open_cc(args: &[String]) {
    if let Some(app) = CC.with(|c| c.borrow().clone()) {
        app.handle(args);
        return;
    }
    if let Err(e) = Command::new(paths::helper("control-center")).args(args).spawn() {
        warn!("could not start control-center: {e}");
    }
}

fn open_view(view: &str, icon: &StatusIcon) {
    let mut args = vec![format!("--{view}")];
    if let Some((x, _, w, _)) = icon.geometry() {
        args.push(format!("--anchor={}", x + w.div_euclid(2)));
    }
    open_cc(&args);
}

/// A tray icon that is only touched when something changed (each change redraws the tray).
struct Icon {
    icon: StatusIcon,
    shown: RefCell<Option<(String, String, bool)>>,
}

impl Icon {
    fn new(name: &str, title: &str, view: &'static str) -> Rc<Icon> {
        let icon = StatusIcon::new();
        icon.set_name(name);
        icon.set_title(title);
        let me = Rc::new(Icon { icon, shown: RefCell::new(None) });
        let weak = Rc::downgrade(&me);
        me.icon.connect_activate(move || {
            if let Some(me) = weak.upgrade() {
                open_view(view, &me.icon)
            }
        });
        let weak = Rc::downgrade(&me);
        me.icon.connect_popup_menu(move || {
            if let Some(me) = weak.upgrade() {
                open_view(view, &me.icon)
            }
        });
        me
    }

    fn set(&self, name: &str, tip: &str) {
        let key = (name.to_string(), tip.to_string(), theme::is_dark());
        if self.shown.borrow().as_ref() == Some(&key) {
            return;
        }
        if std::env::var_os("BOBW_DEBUG").is_some() {
            eprintln!("cc-tray: icon {name} \"{tip}\"");
        }
        self.icon.set_from_pixbuf(theme::symbolic_pixbuf(name, SIZE).as_ref());
        self.icon.set_tooltip_text(tip);
        *self.shown.borrow_mut() = Some(key);
    }
}

// ---------------------------------------------------------------- D-Bus helpers

/// One value of a dictionary variant (a{sv}, a{sa{sv}}, ...), as g_variant_lookup_value.
fn lookup(dict: &Variant, key: &str) -> Option<Variant> {
    use glib::translate::*;
    if !dict.type_().as_str().starts_with("a{") {
        return None;
    }
    unsafe {
        from_glib_full(glib::ffi::g_variant_lookup_value(
            dict.to_glib_none().0,
            key.to_glib_none().0,
            std::ptr::null(),
        ))
    }
}

fn get_prop(bus: &gio::DBusConnection, dest: &str, path: &str, iface: &str, prop: &str) -> Option<Variant> {
    let reply = bus
        .call_sync(
            Some(dest),
            path,
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&(iface, prop).into()),
            Some(VariantTy::new("(v)").unwrap()),
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )
        .ok()?;
    reply.child_value(0).as_variant()
}

/// Run `f` 250 ms after the first of a burst of signals (BlueZ and NetworkManager send
/// bursts of changes: RSSI, battery, ...), so the state is read once per burst.
fn debounced(ms: u64, f: Rc<dyn Fn()>) -> impl Fn() {
    let pending = Rc::new(Cell::new(false));
    move || {
        if pending.replace(true) {
            return;
        }
        let (pending, f) = (pending.clone(), f.clone());
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            pending.set(false);
            f();
        });
    }
}

// ---------------------------------------------------------------- Wi-Fi

const NM: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_DEVICE_TYPE_WIFI: u32 = 2;
const NM_STATE_ACTIVATED: u32 = 100;
// PREPARE, CONFIG, NEED_AUTH, IP_CONFIG
const NM_STATES_CONNECTING: [u32; 4] = [40, 50, 60, 70];

fn wifi_state(bus: &gio::DBusConnection) -> (&'static str, String) {
    let enabled = get_prop(bus, NM, NM_PATH, NM, "WirelessEnabled")
        .and_then(|v| v.get::<bool>())
        .unwrap_or(false);
    if !enabled {
        return ("network-wireless-offline-symbolic", "Wi-Fi: Off".into());
    }
    let mut name = "network-wireless-disconnected-symbolic";
    let mut tip = "Wi-Fi: Not Connected".to_string();
    let devices: Vec<String> = get_prop(bus, NM, NM_PATH, NM, "Devices")
        .map(|v| v.iter().filter_map(|d| d.str().map(String::from)).collect())
        .unwrap_or_default();
    let dev_if = "org.freedesktop.NetworkManager.Device";
    for d in devices {
        if get_prop(bus, NM, &d, dev_if, "DeviceType").and_then(|v| v.get::<u32>()) != Some(NM_DEVICE_TYPE_WIFI) {
            continue;
        }
        let state = get_prop(bus, NM, &d, dev_if, "State").and_then(|v| v.get::<u32>()).unwrap_or(0);
        let ap = get_prop(bus, NM, &d, "org.freedesktop.NetworkManager.Device.Wireless", "ActiveAccessPoint")
            .and_then(|v| v.str().map(String::from))
            .filter(|p| p != "/");
        if let (NM_STATE_ACTIVATED, Some(ap)) = (state, &ap) {
            let ap_if = "org.freedesktop.NetworkManager.AccessPoint";
            let s = get_prop(bus, NM, ap, ap_if, "Strength").and_then(|v| v.get::<u8>()).unwrap_or(0);
            let lvl = if s >= 75 {
                "excellent"
            } else if s >= 50 {
                "good"
            } else if s >= 25 {
                "ok"
            } else {
                "weak"
            };
            name = match lvl {
                "excellent" => "network-wireless-signal-excellent-symbolic",
                "good" => "network-wireless-signal-good-symbolic",
                "ok" => "network-wireless-signal-ok-symbolic",
                _ => "network-wireless-signal-weak-symbolic",
            };
            let ssid = get_prop(bus, NM, ap, ap_if, "Ssid")
                .and_then(|v| v.fixed_array::<u8>().ok().map(|b| b.to_vec()))
                .filter(|b| !b.is_empty());
            tip = format!(
                "Wi-Fi: {}",
                ssid.map(|b| String::from_utf8_lossy(&b).into_owned())
                    .unwrap_or_else(|| "Connected".into())
            );
        } else if NM_STATES_CONNECTING.contains(&state) {
            name = "network-wireless-acquiring-symbolic";
            tip = "Wi-Fi: Connecting…".into();
        }
    }
    (name, tip)
}

fn wifi_icon(bus: Option<gio::DBusConnection>) -> Rc<dyn Fn()> {
    let icon = Icon::new("cc-wifi", "Wi-Fi", "wifi");
    let update: Rc<dyn Fn()> = {
        let (icon, bus) = (icon.clone(), bus.clone());
        Rc::new(move || {
            let (name, tip) = match &bus {
                Some(bus) => wifi_state(bus),
                None => ("network-wireless-offline-symbolic", "Wi-Fi: Off".into()),
            };
            icon.set(name, &tip);
        })
    };
    if let Some(bus) = &bus {
        // what cc-tray's libnm client reported: wireless on/off, primary and activating
        // connection, the overall state, devices coming and going
        let soon = Rc::new(debounced(100, update.clone()));
        let s = soon.clone();
        bus.signal_subscribe(Some(NM), Some("org.freedesktop.DBus.Properties"), Some("PropertiesChanged"),
            Some(NM_PATH), Some(NM), gio::DBusSignalFlags::NONE, move |_, _, _, _, _, args| {
                let changed = args.child_value(1);
                if ["WirelessEnabled", "PrimaryConnection", "State", "ActivatingConnection"]
                    .iter()
                    .any(|k| lookup(&changed, k).is_some())
                {
                    s()
                }
            });
        for member in ["DeviceAdded", "DeviceRemoved", "StateChanged"] {
            let s = soon.clone();
            bus.signal_subscribe(Some(NM), Some(NM), Some(member), Some(NM_PATH), None,
                gio::DBusSignalFlags::NONE, move |_, _, _, _, _, _| s());
        }
    }
    let u = update.clone();
    glib::timeout_add_seconds_local(15, move || {
        u(); // signal strength refresh
        glib::ControlFlow::Continue
    });
    update();
    update
}

// ---------------------------------------------------------------- Bluetooth

fn bluetooth_state(bus: &gio::DBusConnection) -> (&'static str, String) {
    let mut powered = false;
    let mut connected: Vec<String> = Vec::new();
    if let Ok(reply) = bus.call_sync(
        Some("org.bluez"),
        "/",
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
        None,
        None,
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
    ) {
        for entry in reply.child_value(0).iter() {
            let ifs = entry.child_value(1);
            if let Some(a) = lookup(&ifs, "org.bluez.Adapter1") {
                if lookup(&a, "Powered").and_then(|v| v.get::<bool>()) == Some(true) {
                    powered = true;
                }
            }
            if let Some(d) = lookup(&ifs, "org.bluez.Device1") {
                if lookup(&d, "Connected").and_then(|v| v.get::<bool>()) == Some(true) {
                    let s = |k: &str| lookup(&d, k).and_then(|v| v.str().map(String::from)).filter(|s| !s.is_empty());
                    connected.push(s("Alias").or_else(|| s("Name")).unwrap_or_else(|| "Device".into()));
                }
            }
        }
    }
    let name = if powered { "bluetooth-active-symbolic" } else { "bluetooth-disabled-symbolic" };
    let tip = if !connected.is_empty() {
        connected.join(", ")
    } else if powered {
        "On".into()
    } else {
        "Off".into()
    };
    (name, format!("Bluetooth: {tip}"))
}

fn bluetooth_icon(bus: Option<gio::DBusConnection>) -> Rc<dyn Fn()> {
    let icon = Icon::new("cc-bluetooth", "Bluetooth", "bt");
    let update: Rc<dyn Fn()> = {
        let (icon, bus) = (icon.clone(), bus.clone());
        Rc::new(move || {
            let (name, tip) = match &bus {
                Some(bus) => bluetooth_state(bus),
                None => ("bluetooth-disabled-symbolic", "Bluetooth: Off".into()),
            };
            icon.set(name, &tip);
        })
    };
    if let Some(bus) = &bus {
        let soon = Rc::new(debounced(250, update.clone()));
        for iface in ["org.freedesktop.DBus.Properties", "org.freedesktop.DBus.ObjectManager"] {
            let s = soon.clone();
            let member = (iface == "org.freedesktop.DBus.Properties").then_some("PropertiesChanged");
            bus.signal_subscribe(Some("org.bluez"), Some(iface), member, None, None,
                gio::DBusSignalFlags::NONE, move |_, _, _, _, _, _| s());
        }
    }
    update();
    update
}

// ---------------------------------------------------------------- the Python host

/// Start the Python cc-tray with --rest for what is not in Rust yet. It gets SIGTERM when
/// this program ends (PR_SET_PDEATHSIG), so restarting cc-tray restarts it too.
fn start_python_host() {
    let script = std::env::var_os("BOBW_PYTHON_HOST")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| paths::state().join("python/cc-tray"));
    if !script.exists() {
        warn!("no Python host at {}: the desktop widgets run on their own", script.display());
        return;
    }
    let parent = unsafe { libc::getpid() };
    let mut cmd = Command::new("python3");
    cmd.arg(&script).arg("--rest");
    unsafe {
        cmd.pre_exec(move || {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            if libc::getppid() != parent {
                libc::_exit(0); // we are already gone
            }
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(child) => {
            let pid = child.id();
            // reap it when it ends, without blocking (a crash there leaves the icons up)
            glib::child_watch_add_local(glib::Pid(pid as i32), move |_, status| {
                if status != 0 {
                    warn!("the Python host ended (status {status})");
                }
            });
        }
        Err(e) => warn!("could not start the Python host: {e}"),
    }
}

fn main() {
    if gtk::init().is_err() {
        eprintln!("cc-tray: cannot open the display");
        std::process::exit(1);
    }
    a11y_guard::start();
    let system = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok();
    let bt = bluetooth_icon(system.clone());
    let wifi = wifi_icon(system);
    // redraw icons in the right colour when light/dark mode changes
    if let Some(settings) = gtk::Settings::default() {
        settings.connect_gtk_theme_name_notify(move |_| {
            wifi();
            bt();
        });
    }
    let cc = control_center::host();
    CC.with(|c| *c.borrow_mut() = cc);
    let hud = volume_hud::host();
    let _blocker = blueman_blocker::start();
    let banners = notify::host();
    if autostart::enabled("mac-gestures") {
        gestures::host(); // false: a separate mac-gestures has them
    }
    start_python_host();
    // a few seconds in, as the widgets and the island always started: the desktop is up by then
    let hosted: Rc<RefCell<Option<island::Hosted>>> = Rc::default();
    let h = hosted.clone();
    let popup = hud.as_ref().map(|h| h.popup.clone());
    let notes = banners.clone();
    glib::timeout_add_seconds_local_once(3, move || {
        let island = island::host();
        if let Some(island) = &island {
            if let Some(popup) = &popup {
                popup.set_island(island.island.clone());
            }
            if let Some(notes) = &notes {
                notes.set_island(island.island.clone());
            }
        }
        *h.borrow_mut() = island;
    });
    gtk::main();
    drop(hud); // held (with its D-Bus name) for the life of the program
    drop(banners);
}
