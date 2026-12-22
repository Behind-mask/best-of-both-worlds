//! Settings > Network, like macOS System Settings > Network.
//!   system-settings network            the list: Ethernet, Wi-Fi, VPN… each with a coloured dot
//!   system-settings network DEVICE     open straight to one connection's details (e.g. enp3s0)
//! Green = connected, yellow = connected without internet or connecting, red = not
//! connected, grey = off. Click a connection for its address, router, DNS and hardware,
//! and to turn it off or on. "Advanced…" opens the full connection editor.
//! Everything is read live from NetworkManager through libnm (loaded when the page opens, as
//! Python's `NM` module loads it), so the window updates by itself and names, speeds and
//! hardware descriptions are libnm's own.

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::rc::{Rc, Weak};

use glib::translate::{from_glib_none, ToGlibPtr};
use gtk::prelude::*;
use gtk::{gdk, glib};

use crate::ui::{self, label};

const GREEN: &str = "#30d158";
const YELLOW: &str = "#ffcc00";
const RED: &str = "#ff453a";
const GREY: &str = "#8e8e93";

const CSS: &str = "
.ns-page-title { font-weight: 700; font-size: 15px; }
.ns-group {
  background-color: alpha(currentColor, 0.045); border-radius: 10px;
  border: 1px solid alpha(currentColor, 0.09);
}
.ns-row { padding: 9px 12px; }
.ns-row-button { padding: 0; border-radius: 0; border: none; box-shadow: none;
  background: transparent; background-image: none; }
.ns-row-button:hover { background-color: alpha(currentColor, 0.05); }
.ns-group > .ns-sep { min-height: 1px; background-color: alpha(currentColor, 0.09);
  margin: 0 12px; }
.ns-name { font-weight: 600; font-size: 13px; }
.ns-status { font-size: 11px; opacity: 0.7; }
.ns-key { font-size: 13px; }
.ns-value { font-size: 13px; opacity: 0.7; }
.ns-big-name { font-weight: 700; font-size: 17px; }
.ns-section { font-weight: 700; font-size: 13px; margin: 6px 4px 0 4px; }
.ns-chevron { opacity: 0.45; }
.ns-back { padding: 2px 6px; border: none; box-shadow: none; background: transparent; }
.ns-back:hover { background-color: alpha(currentColor, 0.08); }
";

// NMDeviceType, NMDeviceState, NMConnectivityState
const ETHERNET: c_int = 1;
const WIFI: c_int = 2;
const BT: c_int = 5;
const MODEM: c_int = 8;
const TUN: c_int = 16;
const WIREGUARD: c_int = 29;
const UNAVAILABLE: c_int = 20;
const ACTIVATED: c_int = 100;
const DEACTIVATING: c_int = 110;
const FAILED: c_int = 120;
const BUSY: [c_int; 6] = [40, 50, 60, 70, 80, 90];
const C_UNKNOWN: c_int = 0;
const C_NONE: c_int = 1;
const C_PORTAL: c_int = 2;
const C_LIMITED: c_int = 3;

/// device type: (name, icon, colour of the round badge)
fn kind(t: c_int) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match t {
        ETHERNET => ("Ethernet", "network-wired-symbolic", "#0a7aff"),
        WIFI => ("Wi-Fi", "network-wireless-symbolic", "#0a7aff"),
        BT => ("Bluetooth PAN", "bluetooth-symbolic", "#0a7aff"),
        MODEM => ("Mobile Broadband", "network-cellular-symbolic", "#30b158"),
        WIREGUARD | TUN => ("VPN", "network-vpn-symbolic", "#8e8e93"),
        _ => return None,
    })
}

type P = *mut c_void;
type GPtrArray = glib::ffi::GPtrArray;

bobw::dl_table!(Nm, "libnm.so.0", {
    nm_client_new: fn(P, *mut *mut glib::ffi::GError) -> P;
    nm_client_get_devices: fn(P) -> *const GPtrArray;
    nm_client_get_primary_connection: fn(P) -> P;
    nm_client_wireless_get_enabled: fn(P) -> c_int;
    nm_client_get_device_by_iface: fn(P, *const c_char) -> P;
    nm_device_get_device_type: fn(P) -> c_int;
    nm_device_get_managed: fn(P) -> c_int;
    nm_device_get_state: fn(P) -> c_int;
    nm_device_get_iface: fn(P) -> *const c_char;
    nm_device_get_hw_address: fn(P) -> *const c_char;
    nm_device_get_active_connection: fn(P) -> P;
    nm_device_get_ip4_config: fn(P) -> P;
    nm_device_get_ip6_config: fn(P) -> P;
    nm_device_get_connectivity: fn(P, c_int) -> c_int;
    nm_device_get_description: fn(P) -> *const c_char;
    nm_device_get_vendor: fn(P) -> *const c_char;
    nm_device_get_product: fn(P) -> *const c_char;
    nm_device_wifi_get_active_access_point: fn(P) -> P;
    nm_device_wifi_get_bitrate: fn(P) -> u32;
    nm_device_ethernet_get_speed: fn(P) -> u32;
    nm_access_point_get_ssid: fn(P) -> *mut glib::ffi::GBytes;
    nm_access_point_get_strength: fn(P) -> u8;
    nm_access_point_get_frequency: fn(P) -> u32;
    nm_utils_ssid_to_utf8: fn(*const u8, usize) -> *mut c_char;
    nm_active_connection_get_id: fn(P) -> *const c_char;
    nm_active_connection_get_uuid: fn(P) -> *const c_char;
    nm_active_connection_get_connection: fn(P) -> P;
    nm_connection_get_setting_ip4_config: fn(P) -> P;
    nm_setting_ip_config_get_method: fn(P) -> *const c_char;
    nm_ip_config_get_addresses: fn(P) -> *mut GPtrArray;
    nm_ip_config_get_gateway: fn(P) -> *const c_char;
    nm_ip_config_get_nameservers: fn(P) -> *const *const c_char;
    nm_ip_address_get_address: fn(P) -> *const c_char;
    nm_ip_address_get_prefix: fn(P) -> u32;
    nm_device_wifi_get_type: fn() -> glib::ffi::GType;
    nm_device_ethernet_get_type: fn() -> glib::ffi::GType;
});

fn s(p: *const c_char) -> Option<String> {
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

fn array(a: *const GPtrArray) -> Vec<P> {
    if a.is_null() {
        return Vec::new();
    }
    unsafe { (0..(*a).len as usize).map(|i| *(*a).pdata.add(i)).collect() }
}

/// A libnm object held as a GObject (so it stays alive and can have signals).
fn obj(p: P) -> glib::Object {
    unsafe { from_glib_none(p as *mut glib::gobject_ffi::GObject) }
}

fn ptr(o: &glib::Object) -> P {
    let p: *mut glib::gobject_ffi::GObject = o.to_glib_none().0;
    p as P
}

struct Net {
    nm: Nm,
    client: glib::Object,
    wifi_t: glib::Type,
    eth_t: glib::Type,
}

impl Net {
    fn c(&self) -> P {
        ptr(&self.client)
    }
    fn is_wifi(&self, d: &glib::Object) -> bool {
        d.type_().is_a(self.wifi_t)
    }
    fn is_eth(&self, d: &glib::Object) -> bool {
        d.type_().is_a(self.eth_t)
    }
    fn dtype(&self, d: &glib::Object) -> c_int {
        unsafe { (self.nm.nm_device_get_device_type)(ptr(d)) }
    }
    fn state(&self, d: &glib::Object) -> c_int {
        unsafe { (self.nm.nm_device_get_state)(ptr(d)) }
    }
    fn iface(&self, d: &glib::Object) -> String {
        s(unsafe { (self.nm.nm_device_get_iface)(ptr(d)) }).unwrap_or_default()
    }
    fn devices(&self) -> Vec<glib::Object> {
        array(unsafe { (self.nm.nm_client_get_devices)(self.c()) }).into_iter().map(obj).collect()
    }
    fn by_iface(&self, iface: &str) -> Option<glib::Object> {
        let c = CString::new(iface).ok()?;
        let p = unsafe { (self.nm.nm_client_get_device_by_iface)(self.c(), c.as_ptr()) };
        (!p.is_null()).then(|| obj(p))
    }
    fn wireless_enabled(&self) -> bool {
        unsafe { (self.nm.nm_client_wireless_get_enabled)(self.c()) != 0 }
    }
    fn active(&self, d: &glib::Object) -> P {
        unsafe { (self.nm.nm_device_get_active_connection)(ptr(d)) }
    }
    fn ac_id(&self, ac: P) -> Option<String> {
        if ac.is_null() { None } else { s(unsafe { (self.nm.nm_active_connection_get_id)(ac) }) }
    }

    fn ssid_of(&self, d: &glib::Object) -> Option<String> {
        if !self.is_wifi(d) {
            return None;
        }
        let ap = unsafe { (self.nm.nm_device_wifi_get_active_access_point)(ptr(d)) };
        if ap.is_null() {
            return None;
        }
        let b = unsafe { (self.nm.nm_access_point_get_ssid)(ap) };
        if b.is_null() {
            return None;
        }
        unsafe {
            let mut n = 0usize;
            let data = glib::ffi::g_bytes_get_data(b, &mut n);
            let out = (self.nm.nm_utils_ssid_to_utf8)(data as *const u8, n);
            let r = s(out);
            glib::ffi::g_free(out as *mut c_void);
            r
        }
    }

    /// (dot colour, text), like the grey line under each service on macOS.
    fn status(&self, d: &glib::Object) -> (&'static str, &'static str) {
        let st = self.state(d);
        if self.is_wifi(d) && !self.wireless_enabled() {
            return (GREY, "Off");
        }
        if st == ACTIVATED {
            let c = unsafe { (self.nm.nm_device_get_connectivity)(ptr(d), libc::AF_INET) };
            return match c {
                C_PORTAL => (YELLOW, "Connected, sign-in needed"),
                C_LIMITED | C_NONE => (YELLOW, "Connected, no internet"),
                _ => (GREEN, "Connected"),
            };
        }
        if BUSY.contains(&st) {
            return (YELLOW, "Connecting…");
        }
        if st == DEACTIVATING {
            return (YELLOW, "Disconnecting…");
        }
        if st == UNAVAILABLE && self.is_eth(d) {
            return (RED, "Cable unplugged");
        }
        if st == UNAVAILABLE {
            return (RED, "Not available");
        }
        if st == FAILED {
            return (RED, "Could not connect");
        }
        (RED, "Not connected")
    }

    /// The devices to list, connected ones first (the one used for the internet on top), and
    /// for each kind the devices of that kind.
    fn services(&self) -> (Vec<glib::Object>, Vec<(&'static str, Vec<glib::Object>)>) {
        let primary = unsafe { (self.nm.nm_client_get_primary_connection)(self.c()) };
        let mut out = Vec::new();
        for d in self.devices() {
            let t = self.dtype(&d);
            if kind(t).is_none() || unsafe { (self.nm.nm_device_get_managed)(ptr(&d)) } == 0 {
                continue;
            }
            if (t == WIREGUARD || t == TUN) && self.state(&d) != ACTIVATED {
                continue;
            }
            out.push(d);
        }
        let mut names: Vec<(&'static str, Vec<glib::Object>)> = Vec::new();
        for d in &out {
            let base = kind(self.dtype(d)).unwrap().0;
            match names.iter_mut().find(|(k, _)| *k == base) {
                Some((_, v)) => v.push(d.clone()),
                None => names.push((base, vec![d.clone()])),
            }
        }
        let pid = if primary.is_null() { None } else { Some(self.ac_id(primary)) };
        out.sort_by_cached_key(|d| {
            let ac = self.active(d);
            let on_top = pid.as_ref().is_some_and(|p| !ac.is_null() && self.ac_id(ac) == *p);
            (!on_top, self.state(d) != ACTIVATED, self.dtype(d) != ETHERNET, self.iface(d))
        });
        (out, names)
    }

    fn display_name(&self, d: &glib::Object, names: &[(&'static str, Vec<glib::Object>)]) -> String {
        let t = self.dtype(d);
        let base = kind(t).unwrap().0;
        if t == WIREGUARD || t == TUN {
            let ac = self.active(d);
            return if ac.is_null() { base.into() } else { self.ac_id(ac).unwrap_or_default() };
        }
        let mut same = names.iter().find(|(k, _)| *k == base).map(|(_, v)| v.clone()).unwrap_or_else(|| vec![d.clone()]);
        same.sort_by_cached_key(|x| self.iface(x));
        if same.len() < 2 {
            base.into()
        } else {
            format!("{base} {}", same.iter().position(|x| x == d).map_or(0, |i| i + 1))
        }
    }
}

fn mask(prefix: u32) -> String {
    let n = ((0xffff_ffffu64 << (32 - prefix.min(32))) & 0xffff_ffff) as u32;
    let b = n.to_be_bytes();
    format!("{}.{}.{}.{}", b[0], b[1], b[2], b[3])
}

fn info_row(key: &str, value: &str, selectable: bool) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.style_context().add_class("ns-row");
    row.pack_start(&label(key, "ns-key"), false, false, 0);
    let v = label(value, "ns-value");
    v.set_selectable(selectable);
    v.set_ellipsize(pango::EllipsizeMode::End);
    v.set_justify(gtk::Justification::Right);
    v.set_xalign(1.0);
    v.set_can_focus(false);
    row.pack_end(&v, true, true, 0);
    row.upcast()
}

fn group(rows: &[gtk::Widget]) -> gtk::Box {
    ui::group(rows, "ns-group", "ns-sep")
}

fn status_line(colour: &str, text: &str) -> gtk::Box {
    let st = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    st.pack_start(&ui::dot(colour, 8), false, false, 0);
    st.pack_start(&label(text, "ns-status"), false, false, 0);
    st
}

/// The Network page of Settings.
pub struct Page {
    widget: gtk::Box,
    net: Option<Net>,
    current: RefCell<Option<String>>, // iface shown on the details page, or None for the list
    pending: Cell<Option<glib::SourceId>>,
    back: RefCell<Option<gtk::Button>>,
    title: RefCell<Option<gtk::Label>>,
    stack: RefCell<Option<gtk::Stack>>,
    list_page: gtk::Box,
    detail_page: gtk::Box,
    me: RefCell<Weak<Page>>,
}

impl Page {
    pub fn new() -> Rc<dyn crate::Page> {
        ui::add_css(CSS);
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 12);
        ui::margins(&outer, 18, 22);
        let mut err = None;
        let net = Nm::load().and_then(|nm| {
            let mut e: *mut glib::ffi::GError = std::ptr::null_mut();
            let c = unsafe { (nm.nm_client_new)(std::ptr::null_mut(), &mut e) };
            if c.is_null() {
                err = Some(if e.is_null() { "libnm failed".to_string() } else {
                    let ge: glib::Error = unsafe { glib::translate::from_glib_full(e) };
                    ge.message().to_string()
                });
                return None;
            }
            let client: glib::Object = unsafe { glib::translate::from_glib_full(c as *mut glib::gobject_ffi::GObject) };
            let wifi_t = unsafe { glib::translate::from_glib((nm.nm_device_wifi_get_type)()) };
            let eth_t = unsafe { glib::translate::from_glib((nm.nm_device_ethernet_get_type)()) };
            Some(Net { nm, client, wifi_t, eth_t })
        });
        if net.is_none() && err.is_none() {
            err = Some("libnm is not installed".into());
        }
        let page = Rc::new(Page {
            widget: outer.clone(),
            net,
            current: RefCell::default(),
            pending: Cell::new(None),
            back: RefCell::default(),
            title: RefCell::default(),
            stack: RefCell::default(),
            list_page: gtk::Box::new(gtk::Orientation::Vertical, 12),
            detail_page: gtk::Box::new(gtk::Orientation::Vertical, 12),
            me: RefCell::default(),
        });
        *page.me.borrow_mut() = Rc::downgrade(&page);
        if let Some(e) = err {
            outer.pack_start(&label("Network", "ns-page-title"), false, false, 0);
            outer.pack_start(&label(&format!("NetworkManager is not running ({e})."), "ns-status"), false, false, 0);
            return page;
        }
        page.build(&outer);
        page
    }

    fn net(&self) -> &Net {
        self.net.as_ref().unwrap()
    }

    fn weak(&self) -> Weak<Page> {
        self.me.borrow().clone()
    }

    fn build(&self, outer: &gtk::Box) {
        let net = self.net();
        for sig in ["device-added", "device-removed", "notify::primary-connection", "notify::wireless-enabled",
                    "notify::connectivity", "active-connection-added", "active-connection-removed"] {
            let me = self.weak();
            net.client.connect_local(sig, false, move |_| {
                if let Some(me) = me.upgrade() {
                    me.soon();
                }
                None
            });
        }
        for d in net.devices() {
            self.watch(&d);
        }
        let me = self.weak();
        net.client.connect_local("device-added", false, move |v| {
            if let (Some(me), Some(d)) = (me.upgrade(), v.get(1).and_then(|d| d.get::<glib::Object>().ok())) {
                me.watch(&d);
            }
            None
        });

        let (head, back, title) = ui::head("Back to Network", "Network", "ns-back", "ns-page-title");
        let me = self.weak();
        back.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.show_list();
            }
        });
        outer.pack_start(&head, false, false, 0);
        *self.back.borrow_mut() = Some(back);
        *self.title.borrow_mut() = Some(title);

        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
        stack.set_transition_duration(180);
        for (name, page) in [("list", &self.list_page), ("detail", &self.detail_page)] {
            let sc = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
            sc.set_hscrollbar_policy(gtk::PolicyType::Never);
            sc.add(page);
            stack.add_named(&sc, name);
        }
        outer.pack_start(&stack, true, true, 0);
        *self.stack.borrow_mut() = Some(stack);
        self.fill_list();
    }

    fn watch(&self, d: &glib::Object) {
        for sig in ["state-changed", "notify::ip4-config", "notify::ip6-config", "notify::active-access-point", "notify::speed"] {
            // not every kind of device has every property: those are left out
            if sig.starts_with("notify::") && d.find_property(&sig[8..]).is_none() {
                continue;
            }
            let me = self.weak();
            d.connect_local(sig, false, move |_| {
                if let Some(me) = me.upgrade() {
                    me.soon();
                }
                None
            });
        }
    }

    /// Many NetworkManager changes come at once: redraw once, a moment later.
    fn soon(&self) {
        let p = self.pending.take();
        if p.is_some() {
            self.pending.set(p);
            return;
        }
        let me = self.weak();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            if let Some(me) = me.upgrade() {
                me.refresh();
            }
        });
        self.pending.set(Some(id));
    }

    fn refresh(&self) {
        self.pending.set(None);
        let cur = self.current.borrow().clone();
        match cur {
            Some(i) => self.fill_detail(&i),
            None => self.fill_list(),
        }
    }

    fn clear(b: &gtk::Box) {
        for c in b.children() {
            unsafe { c.destroy() };
        }
    }

    // ------------------------------------------------------------ the list
    fn fill_list(&self) {
        let net = self.net();
        Self::clear(&self.list_page);
        let (devs, names) = net.services();
        let mut rows: Vec<gtk::Widget> = Vec::new();
        for d in &devs {
            let (colour, text) = net.status(d);
            let mut text = text.to_string();
            if net.is_wifi(d) && colour == GREEN {
                if let Some(ssid) = net.ssid_of(d) {
                    text = format!("Connected to {ssid}");
                }
            }
            let (_, icon, badge) = kind(net.dtype(d)).unwrap();
            let b = gtk::Button::new();
            b.style_context().add_class("ns-row-button");
            b.set_relief(gtk::ReliefStyle::None);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.style_context().add_class("ns-row");
            row.pack_start(&ui::badge(icon, "network-workgroup-symbolic", badge, 30), false, false, 0);
            let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
            txt.set_valign(gtk::Align::Center);
            txt.pack_start(&label(&net.display_name(d, &names), "ns-name"), false, false, 0);
            txt.pack_start(&status_line(colour, &text), false, false, 0);
            row.pack_start(&txt, true, true, 0);
            let chev = gtk::Image::from_icon_name(Some("go-next-symbolic"), gtk::IconSize::Menu);
            chev.style_context().add_class("ns-chevron");
            row.pack_end(&chev, false, false, 0);
            b.add(&row);
            let iface = net.iface(d);
            let me = self.weak();
            b.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.show_device(&iface);
                }
            });
            rows.push(b.upcast());
        }
        if !rows.is_empty() {
            self.list_page.pack_start(&group(&rows), false, false, 0);
        } else {
            self.list_page.pack_start(&label("No network hardware found.", "ns-status"), false, false, 0);
        }
        let foot = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let adv = gtk::Button::with_label("Advanced…");
        adv.set_tooltip_text(Some("Every connection and all of its settings"));
        adv.connect_clicked(|_| ui::run(&["nm-connection-editor"], "network"));
        foot.pack_end(&adv, false, false, 0);
        self.list_page.pack_start(&foot, false, false, 0);
        self.list_page.show_all();
    }

    fn show_list(&self) {
        *self.current.borrow_mut() = None;
        self.fill_list();
        if let Some(t) = self.title.borrow().as_ref() {
            t.set_text("Network");
        }
        if let Some(b) = self.back.borrow().as_ref() {
            b.hide();
        }
        if let Some(s) = self.stack.borrow().as_ref() {
            s.set_visible_child_name("list");
        }
    }

    // ------------------------------------------------------------ one connection
    fn show_device(&self, iface: &str) {
        if self.net().by_iface(iface).is_none() {
            return;
        }
        *self.current.borrow_mut() = Some(iface.to_string());
        self.fill_detail(iface);
        if let Some(b) = self.back.borrow().as_ref() {
            b.show();
        }
        if let Some(s) = self.stack.borrow().as_ref() {
            s.set_visible_child_name("detail");
        }
    }

    fn fill_detail(&self, iface: &str) {
        let net = self.net();
        let Some(d) = net.by_iface(iface) else { return self.show_list() };
        let nm = &net.nm;
        let dp = ptr(&d);
        Self::clear(&self.detail_page);
        let (_devs, names) = net.services();
        let name = net.display_name(&d, &names);
        if let Some(t) = self.title.borrow().as_ref() {
            t.set_text(&name);
        }
        let (_, icon, badge) = kind(net.dtype(&d)).unwrap();
        let (colour, text) = net.status(&d);
        let wifi = net.is_wifi(&d);
        let active = net.state(&d) == ACTIVATED;

        // header: badge, name, status and the on/off switch
        let top = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        top.style_context().add_class("ns-row");
        top.pack_start(&ui::badge(icon, "network-workgroup-symbolic", badge, 40), false, false, 0);
        let txt = gtk::Box::new(gtk::Orientation::Vertical, 3);
        txt.set_valign(gtk::Align::Center);
        txt.pack_start(&label(&name, "ns-big-name"), false, false, 0);
        txt.pack_start(&status_line(colour, text), false, false, 0);
        top.pack_start(&txt, true, true, 0);
        let sw = gtk::Switch::new();
        sw.set_valign(gtk::Align::Center);
        if wifi {
            sw.set_active(net.wireless_enabled());
            sw.set_tooltip_text(Some("Turn Wi-Fi on or off"));
        } else {
            sw.set_active(active || BUSY.contains(&net.state(&d)));
            sw.set_tooltip_text(Some(&format!("Use {name} or make it inactive")));
            sw.set_sensitive(net.state(&d) != UNAVAILABLE);
        }
        let me = self.weak();
        let ifc = iface.to_string();
        sw.connect_state_set(move |_, on| {
            if let Some(me) = me.upgrade() {
                me.on_switch(on, &ifc);
            }
            glib::Propagation::Proceed
        });
        top.pack_end(&sw, false, false, 0);
        self.detail_page.pack_start(&group(&[top.upcast()]), false, false, 0);

        let ac = net.active(&d);
        if wifi && active {
            let ap = unsafe { (nm.nm_device_wifi_get_active_access_point)(dp) };
            let mut rows = vec![info_row("Network name", &net.ssid_of(&d).unwrap_or_else(|| "—".into()), true)];
            if !ap.is_null() {
                let f = unsafe { (nm.nm_access_point_get_frequency)(ap) };
                rows.push(info_row("Signal", &format!("{}%", unsafe { (nm.nm_access_point_get_strength)(ap) }), true));
                rows.push(info_row("Band", if f > 4900 { "5 GHz" } else if f != 0 { "2.4 GHz" } else { "—" }, true));
            }
            let br = unsafe { (nm.nm_device_wifi_get_bitrate)(dp) };
            if br != 0 {
                rows.push(info_row("Speed", &format!("{} Mb/s", br / 1000), true));
            }
            self.detail_page.pack_start(&group(&rows), false, false, 0);
        }

        if active && !ac.is_null() {
            self.detail_page.pack_start(&label("TCP/IP", "ns-section"), false, false, 0);
            self.detail_page.pack_start(&group(&self.ip_rows(dp, ac)), false, false, 0);
        }

        self.detail_page.pack_start(&label("Hardware", "ns-section"), false, false, 0);
        let hwaddr = s(unsafe { (nm.nm_device_get_hw_address)(dp) }).filter(|x| !x.is_empty());
        let mut hw = vec![info_row("MAC address", hwaddr.as_deref().unwrap_or("—"), true), info_row("Device", iface, true)];
        let product = s(unsafe { (nm.nm_device_get_product)(dp) }).filter(|x| !x.is_empty());
        if net.is_eth(&d) {
            let sp = if active { unsafe { (nm.nm_device_ethernet_get_speed)(dp) } } else { 0 };
            hw.insert(0, info_row("Speed", &if sp != 0 { format!("{sp} Mb/s") } else { "—".into() }, true));
            let desc = s(unsafe { (nm.nm_device_get_description)(dp) }).unwrap_or_default();
            if sp != 0 && sp < 1000 && format!("{desc}{}", product.as_deref().unwrap_or("")).contains("Gigabit") {
                hw.insert(1, info_row("Note", "This port can do 1000 Mb/s: try another cable or router port", false));
            }
        }
        if let Some(p) = &product {
            let vendor = s(unsafe { (nm.nm_device_get_vendor)(dp) }).filter(|x| !x.is_empty());
            hw.push(info_row("Hardware", &format!("{}{p}", vendor.map(|v| v + " ").unwrap_or_default()), true));
        }
        self.detail_page.pack_start(&group(&hw), false, false, 0);

        let foot = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        foot.set_margin_top(4);
        if wifi {
            let nets = gtk::Button::with_label("Wi-Fi Networks…");
            nets.connect_clicked(|_| ui::run(&["sh", "-c", "\"$HOME/.local/bin/cc-open\" --wifi"], "network"));
            foot.pack_start(&nets, false, false, 0);
        }
        let adv = gtk::Button::with_label(if ac.is_null() { "Advanced…" } else { "Details…" });
        adv.set_tooltip_text(Some("All settings of this connection"));
        let mut cmd = vec!["nm-connection-editor".to_string()];
        if !ac.is_null() {
            cmd.push(format!("--edit={}", s(unsafe { (nm.nm_active_connection_get_uuid)(ac) }).unwrap_or_else(|| "None".into())));
        }
        adv.connect_clicked(move |_| ui::run(&cmd.iter().map(|x| x.as_str()).collect::<Vec<_>>(), "network"));
        foot.pack_end(&adv, false, false, 0);
        self.detail_page.pack_start(&foot, false, false, 0);
        self.detail_page.show_all();
    }

    fn ip_rows(&self, d: P, ac: P) -> Vec<gtk::Widget> {
        let nm = &self.net().nm;
        let mut rows = Vec::new();
        let conn = unsafe { (nm.nm_active_connection_get_connection)(ac) };
        let s4 = if conn.is_null() { std::ptr::null_mut() } else { unsafe { (nm.nm_connection_get_setting_ip4_config)(conn) } };
        let method = if s4.is_null() { None } else { s(unsafe { (nm.nm_setting_ip_config_get_method)(s4) }) };
        let shown = match method.as_deref() {
            Some("auto") => "Using DHCP".to_string(),
            Some("manual") => "Manually".into(),
            Some("shared") => "Sharing".into(),
            Some("link-local") => "Link-local".into(),
            Some(m) if !m.is_empty() => m.into(),
            _ => "—".into(),
        };
        rows.push(info_row("Configure IPv4", &shown, false));
        let ip4 = unsafe { (nm.nm_device_get_ip4_config)(d) };
        if !ip4.is_null() {
            let addrs = array(unsafe { (nm.nm_ip_config_get_addresses)(ip4) });
            if let Some(&a) = addrs.first() {
                rows.push(info_row("IP address", &s(unsafe { (nm.nm_ip_address_get_address)(a) }).unwrap_or_default(), true));
                rows.push(info_row("Subnet mask", &mask(unsafe { (nm.nm_ip_address_get_prefix)(a) }), true));
            }
            let gw = s(unsafe { (nm.nm_ip_config_get_gateway)(ip4) }).filter(|g| !g.is_empty());
            rows.push(info_row("Router", gw.as_deref().unwrap_or("—"), true));
            let ns = unsafe { (nm.nm_ip_config_get_nameservers)(ip4) };
            let mut dns = Vec::new();
            if !ns.is_null() {
                let mut i = 0;
                while let Some(x) = s(unsafe { *ns.add(i) }) {
                    dns.push(x);
                    i += 1;
                }
            }
            if !dns.is_empty() {
                rows.push(info_row("DNS servers", &dns.join(", "), true));
            }
        }
        let ip6 = unsafe { (nm.nm_device_get_ip6_config)(d) };
        if !ip6.is_null() {
            let glob: Vec<String> = array(unsafe { (nm.nm_ip_config_get_addresses)(ip6) })
                .into_iter()
                .filter_map(|a| s(unsafe { (nm.nm_ip_address_get_address)(a) }))
                .filter(|a| !a.starts_with("fe80"))
                .collect();
            if let Some(g) = glob.first() {
                rows.push(info_row("IPv6 address", g, true));
            }
        }
        rows
    }

    fn on_switch(&self, on: bool, iface: &str) {
        let net = self.net();
        let Some(d) = net.by_iface(iface) else { return };
        if net.is_wifi(&d) {
            ui::run(&["nmcli", "radio", "wifi", if on { "on" } else { "off" }], "network");
        } else {
            ui::run(&["nmcli", "device", if on { "connect" } else { "disconnect" }, iface], "network");
        }
    }
}

impl crate::Page for Page {
    fn widget(&self) -> gtk::Widget {
        self.widget.clone().upcast()
    }

    fn open(&self, args: &[String]) {
        if let (Some(a), Some(_)) = (args.first(), &self.net) {
            self.show_device(a);
        }
    }

    fn on_key(&self, ev: &gdk::EventKey) -> bool {
        if ev.keyval() == gdk::keys::constants::Escape && self.current.borrow().is_some() {
            self.show_list();
            return true;
        }
        false
    }
}

#[allow(dead_code)]
const _: c_int = C_UNKNOWN;
