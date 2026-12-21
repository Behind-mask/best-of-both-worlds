//! Everything that talks to the X server for touch-gestures; GTK only draws.
//!
//! An XInput 2.2 "touch grab" on the root window shows us each touch first; every touch is
//! then accepted (a gesture: the app never sees it) or rejected (the app gets all of it,
//! from the start). Raw pointer events from other devices tell when the mouse or touchpad
//! is used again.

use std::collections::{HashMap, HashSet};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, MapState};
use x11rb::protocol::{randr::ConnectionExt as _, xfixes::ConnectionExt as _, xtest::ConnectionExt as _, Event};
use x11rb::rust_connection::RustConnection;

pub const ALL_DEVICES: u16 = 0;
pub const ALL_MASTERS: u16 = 1;
const ANY_MODIFIER: u32 = 1 << 31;

/// What came from the X server.
pub enum Ev {
    Begin(u32, f64, f64),
    Update(u32, f64, f64),
    End(u32),
    /// The pointer moved or a button was pressed, on this device.
    Pointer(u16),
}

pub struct Screen {
    pub conn: RustConnection,
    pub root: xproto::Window,
    master: u16,
    pub touchscreens: HashSet<u16>,
    /// Touchscreens and fake (XTest) devices: moving these is not "using the mouse".
    pub ignore: HashSet<u16>,
    hidden: bool,
    atoms: HashMap<&'static str, u32>,
}

fn fp(v: i32) -> f64 {
    v as f64 / 65536.0
}

impl Screen {
    pub fn open() -> Result<Screen, String> {
        let (conn, n) = RustConnection::connect(None).map_err(|_| "touch-gestures: no display".to_string())?;
        let root = conn.setup().roots[n].root;
        if conn.extension_information(xinput::X11_EXTENSION_NAME).ok().flatten().is_none() {
            return Err("touch-gestures: no XInput".into());
        }
        let v = conn
            .xinput_xi_query_version(2, 2)
            .ok()
            .and_then(|c| c.reply().ok())
            .map(|r| (r.major_version, r.minor_version));
        if v.map_or(true, |v| v < (2, 2)) {
            return Err("touch-gestures: X server has no multitouch (XInput 2.2)".into());
        }
        let _ = conn.xfixes_query_version(4, 0).map(|c| c.reply());
        let mut s = Screen {
            conn,
            root,
            master: 2,
            touchscreens: HashSet::new(),
            ignore: HashSet::new(),
            hidden: false,
            atoms: HashMap::new(),
        };
        s.devices();
        let masks = [
            xinput::EventMask {
                deviceid: ALL_MASTERS,
                mask: vec![xinput::XIEventMask::RAW_MOTION | xinput::XIEventMask::RAW_BUTTON_PRESS],
            },
            xinput::EventMask { deviceid: ALL_DEVICES, mask: vec![xinput::XIEventMask::HIERARCHY] },
        ];
        let _ = s.conn.xinput_xi_select_events(s.root, &masks);
        let grab = xinput::XIEventMask::TOUCH_BEGIN | xinput::XIEventMask::TOUCH_UPDATE | xinput::XIEventMask::TOUCH_END;
        let r = s
            .conn
            .xinput_xi_passive_grab_device(
                0u32,
                s.root,
                0u32,
                0,
                ALL_MASTERS,
                xinput::GrabType::TOUCH_BEGIN,
                xinput::GrabMode22::TOUCH,
                xproto::GrabMode::ASYNC,
                xinput::GrabOwner::NO_OWNER,
                &[u32::from(grab)],
                &[ANY_MODIFIER],
            )
            .map_err(|e| format!("touch-gestures: {e}"))?
            .reply();
        match r {
            Ok(rep) if rep.modifiers.is_empty() => {}
            Ok(rep) => {
                return Err(format!(
                    "touch-gestures: another program already watches touches ({})",
                    rep.modifiers.first().map(|m| u8::from(m.status)).unwrap_or(0)
                ))
            }
            Err(e) => return Err(format!("touch-gestures: another program already watches touches ({e:?})")),
        }
        Ok(s)
    }

    /// Which devices are touchscreens, and which are fake (XTest).
    pub fn devices(&mut self) {
        let Some(r) = self.conn.xinput_xi_query_device(ALL_DEVICES).ok().and_then(|c| c.reply().ok()) else { return };
        let (mut touch, mut fake) = (HashSet::new(), HashSet::new());
        for d in &r.infos {
            if d.name.windows(5).any(|w| w == b"XTEST") {
                fake.insert(d.deviceid);
            }
            for c in &d.classes {
                if let xinput::DeviceClassData::Touch(t) = &c.data {
                    if t.mode == xinput::TouchMode::DIRECT {
                        touch.insert(d.deviceid);
                    }
                }
            }
        }
        self.ignore = touch.union(&fake).copied().collect();
        self.touchscreens = touch;
    }

    pub fn fd(&self) -> i32 {
        use std::os::fd::AsRawFd;
        self.conn.stream().as_raw_fd()
    }

    /// Everything waiting. Err: the connection to the X server is gone.
    pub fn events(&mut self) -> Result<Vec<Ev>, String> {
        let mut out = Vec::new();
        loop {
            let e = self.conn.poll_for_event().map_err(|e| e.to_string())?;
            let Some(e) = e else { break };
            match e {
                Event::XinputTouchBegin(e) => {
                    self.master = e.deviceid;
                    out.push(Ev::Begin(e.detail, fp(e.root_x), fp(e.root_y)));
                }
                Event::XinputTouchUpdate(e) => {
                    self.master = e.deviceid;
                    out.push(Ev::Update(e.detail, fp(e.root_x), fp(e.root_y)));
                }
                Event::XinputTouchEnd(e) => {
                    self.master = e.deviceid;
                    out.push(Ev::End(e.detail));
                }
                Event::XinputRawMotion(e) => out.push(Ev::Pointer(e.sourceid)),
                Event::XinputRawButtonPress(e) => out.push(Ev::Pointer(e.sourceid)),
                Event::XinputHierarchy(_) => self.devices(),
                _ => {}
            }
        }
        Ok(out)
    }

    /// Keep (accept) or hand back (reject) these touches.
    pub fn allow(&self, ids: &[u32], accept: bool) {
        let mode = if accept { xinput::EventMode::ACCEPT_TOUCH } else { xinput::EventMode::REJECT_TOUCH };
        for &tid in ids {
            let _ = self.conn.xinput_xi_allow_events(0u32, self.master, mode, tid, self.root);
        }
        let _ = self.conn.flush();
    }

    pub fn monitor_at(&self, x: f64, y: f64) -> (i32, i32, i32, i32) {
        let mut found = None;
        if let Some(r) = self.conn.randr_get_monitors(self.root, true).ok().and_then(|c| c.reply().ok()) {
            for m in &r.monitors {
                let rect = (m.x as i32, m.y as i32, m.width as i32, m.height as i32);
                let inside = (m.x as f64) <= x
                    && x < (m.x as i32 + m.width as i32) as f64
                    && (m.y as f64) <= y
                    && y < (m.y as i32 + m.height as i32) as f64;
                if found.is_none() || inside {
                    found = Some(rect);
                }
            }
        }
        found.unwrap_or((0, 0, 1 << 15, 1 << 15))
    }

    fn fake(&self, kind: u8, detail: u8, x: i16, y: i16) {
        let _ = self.conn.xtest_fake_input(kind, detail, 0, 0, x, y, 0);
    }

    pub fn pointer_to(&self, x: f64, y: f64) {
        self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x as i32 as i16, y as i32 as i16);
        let _ = self.conn.flush();
    }

    pub fn click(&self, x: f64, y: f64, button: u8) {
        self.fake(xproto::MOTION_NOTIFY_EVENT, 0, x as i32 as i16, y as i32 as i16);
        self.fake(xproto::BUTTON_PRESS_EVENT, button, 0, 0);
        self.fake(xproto::BUTTON_RELEASE_EVENT, button, 0, 0);
        let _ = self.conn.flush();
    }

    pub fn right_click(&self, x: f64, y: f64) {
        self.click(x, y, 3);
    }

    /// The keyboard map: keysyms per keycode, as the server has it now.
    fn mapping(&self) -> Option<(u8, usize, Vec<u32>)> {
        let min = self.conn.setup().min_keycode;
        let max = self.conn.setup().max_keycode;
        let r = self.conn.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
        Some((min, r.keysyms_per_keycode as usize, r.keysyms))
    }

    /// Like Xlib's XKeysymToKeycode: the first key with this keysym in its first column,
    /// then in its second, and so on.
    fn keycode(map: &(u8, usize, Vec<u32>), sym: u32) -> u8 {
        let (min, per, syms) = map;
        if sym == 0 || *per == 0 {
            return 0;
        }
        let keys = syms.len() / per;
        for j in 0..*per {
            for i in 0..keys {
                if syms[i * per + j] == sym {
                    return min + i as u8;
                }
            }
        }
        0
    }

    /// Press a combination like "alt+Right" (to the window with the keyboard focus).
    pub fn keys(&self, combo: &str) {
        let Some(map) = self.mapping() else { return };
        let codes: Vec<u8> = combo
            .split('+')
            .map(|k| {
                let name = match k {
                    "alt" => "Alt_L",
                    "ctrl" => "Control_L",
                    "shift" => "Shift_L",
                    k => k,
                };
                Self::keycode(&map, keysym(name))
            })
            .collect();
        if codes.contains(&0) {
            return;
        }
        for &c in &codes {
            self.fake(xproto::KEY_PRESS_EVENT, c, 0, 0);
        }
        for &c in codes.iter().rev() {
            self.fake(xproto::KEY_RELEASE_EVENT, c, 0, 0);
        }
        let _ = self.conn.flush();
    }

    pub fn type_text(&self, text: &str) {
        let Some(map) = self.mapping() else { return };
        let shift_code = Self::keycode(&map, keysym("Shift_L"));
        for ch in text.chars() {
            let s;
            let name = match ch {
                ' ' => "space",
                '\'' => "apostrophe",
                '\u{8}' => "BackSpace",
                c => {
                    s = c.to_string();
                    &s
                }
            };
            let sym = keysym(name);
            let code = Self::keycode(&map, sym);
            if code == 0 {
                continue;
            }
            let first = map.2[(code - map.0) as usize * map.1];
            let shift = first != sym;
            if shift {
                self.fake(xproto::KEY_PRESS_EVENT, shift_code, 0, 0);
            }
            self.fake(xproto::KEY_PRESS_EVENT, code, 0, 0);
            self.fake(xproto::KEY_RELEASE_EVENT, code, 0, 0);
            if shift {
                self.fake(xproto::KEY_RELEASE_EVENT, shift_code, 0, 0);
            }
        }
        let _ = self.conn.flush();
    }

    fn atom(&mut self, name: &'static str) -> u32 {
        if let Some(&a) = self.atoms.get(name) {
            return a;
        }
        let a = self.conn.intern_atom(false, name.as_bytes()).ok().and_then(|c| c.reply().ok()).map_or(0, |r| r.atom);
        if a != 0 {
            self.atoms.insert(name, a);
        }
        a
    }

    fn prop_raw(&mut self, win: u32, name: &'static str) -> Option<xproto::GetPropertyReply> {
        let a = self.atom(name);
        let r = self.conn.get_property(false, win, a, AtomEnum::ANY, 0, 4096).ok()?.reply().ok()?;
        (r.type_ != 0).then_some(r)
    }

    pub fn prop_list(&mut self, win: u32, name: &'static str) -> Vec<u32> {
        self.prop_raw(win, name).and_then(|r| r.value32().map(|v| v.collect())).unwrap_or_default()
    }

    pub fn prop_bytes(&mut self, win: u32, name: &'static str) -> Vec<u8> {
        self.prop_raw(win, name).map(|r| r.value).unwrap_or_default()
    }

    /// (x, y, w, h) on the screen while shown, else None.
    pub fn geometry(&self, win: u32) -> Option<(i32, i32, i32, i32)> {
        let a = self.conn.get_window_attributes(win).ok()?.reply().ok()?;
        let g = self.conn.get_geometry(win).ok()?.reply().ok()?;
        let t = self.conn.translate_coordinates(win, self.root, 0, 0).ok().and_then(|c| c.reply().ok());
        let (x, y) = t.map_or((0, 0), |t| (t.dst_x as i32, t.dst_y as i32));
        (a.map_state == MapState::VIEWABLE).then_some((x, y, g.width as i32, g.height as i32))
    }

    /// WM_CLASS class name (lower case) and (x, y, w, h) of the topmost window at x, y.
    pub fn app_at(&mut self, x: f64, y: f64) -> Option<(String, (i32, i32, i32, i32))> {
        let root = self.root;
        for w in self.prop_list(root, "_NET_CLIENT_LIST_STACKING").into_iter().rev() {
            let Some(g) = self.geometry(w) else { continue };
            if g.0 as f64 <= x && x < (g.0 + g.2) as f64 && g.1 as f64 <= y && y < (g.1 + g.3) as f64 {
                let cls = self.prop_bytes(w, "WM_CLASS");
                let parts: Vec<&[u8]> = cls.split(|&b| b == 0).collect();
                let name = if parts.len() > 1 { parts[1] } else { parts[0] };
                return Some((String::from_utf8_lossy(name).to_lowercase(), g));
            }
        }
        None
    }

    /// Onboard's keyboard window (not its small floating button), or None.
    pub fn keyboard_window(&mut self) -> Option<u32> {
        let root = self.root;
        for w in self.prop_list(root, "_NET_CLIENT_LIST") {
            let cls = self.prop_bytes(w, "WM_CLASS");
            let parts: Vec<&[u8]> = cls.split(|&b| b == 0).take(2).collect();
            if parts == [b"onboard".as_slice(), b"Onboard".as_slice()]
                && self.geometry(w).map_or(0, |g| g.2) > 200
            {
                return Some(w);
            }
        }
        None
    }

    pub fn cursor(&mut self, show: bool) {
        if show == self.hidden {
            if show {
                let _ = self.conn.xfixes_show_cursor(self.root);
            } else {
                let _ = self.conn.xfixes_hide_cursor(self.root);
            }
            let _ = self.conn.flush();
            self.hidden = !show;
        }
    }
}

/// The few keysyms touch-gestures types (XStringToKeysym for these names).
pub fn keysym(name: &str) -> u32 {
    match name {
        "space" => 0x20,
        "apostrophe" => 0x27,
        "BackSpace" => 0xff08,
        "Left" => 0xff51,
        "Right" => 0xff53,
        "Shift_L" => 0xffe1,
        "Control_L" => 0xffe3,
        "Alt_L" => 0xffe9,
        _ => {
            let mut cs = name.chars();
            match (cs.next(), cs.next()) {
                (Some(c), None) if c.is_ascii_alphanumeric() => c as u32,
                _ => 0,
            }
        }
    }
}
