//! Tablet mode: what changes while the laptop is folded into a tablet or tent, so it works
//! like an Android tablet rather than a desktop with a touchscreen.
//!
//!   - apps fill the screen: each app window is maximized (Xfwm then drops its title bar),
//!     and new ones open that way; small pop-ups, dialogs and on-top windows (Teams' call
//!     window) are left as they are
//!   - text and controls are bigger: the screen's DPI goes from 96 to 120 (GTK apps, menus,
//!     the top bar, the touch keyboard), and the top bar and dock get taller
//!   - Home: touch-gestures shows the desktop (all windows out of the way) for a swipe up
//!     from the bottom edge, as Android does
//!
//! Unfolding puts everything back: the windows it maximized go back to their own size, and
//! the DPI and bar sizes are what they were. The old values are written to SAVED first
//! (the same file and format as the Python tablet.py, which touch-gestures-undo still uses),
//! so if touch-gestures stops while folded they are put back the next time it starts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;

use glib::prelude::*;
use serde_json::Value;

use super::log;
use crate::gestures::wnck;
use crate::paths;

/// 1.25 times the usual 96.
const DPI: i64 = 120;
/// Windows smaller than this when they open stay as they are.
const SMALL: (i32, i32) = (560, 420);
/// (channel, property, type, tablet value)
const SETTINGS: [(&str, &str, &str, i64); 3] = [
    ("xsettings", "/Xft/DPI", "int", DPI),
    ("xfce4-panel", "/panels/panel-1/size", "uint", 38), // top bar
    ("xfce4-panel", "/panels/panel-2/size", "uint", 76), // dock
];

fn saved() -> PathBuf {
    paths::home().join(".cache/bobw/tablet-saved.json")
}

fn xfconf_get(channel: &str, prop: &str) -> Option<String> {
    let out = Command::new("xfconf-query")
        .args(["-c", channel, "-p", prop])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn xfconf_set(channel: &str, prop: &str, kind: &str, value: &str) {
    let _ = Command::new("xfconf-query")
        .args(["-c", channel, "-p", prop, "-n", "-t", kind, "-s", value])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

pub struct Tablet {
    pub on: bool,
    /// xid: size and place before this maximized it
    maximized: HashMap<u64, wnck::Geometry>,
    screen: Option<wnck::Screen>,
}

impl Tablet {
    pub fn new() -> Rc<RefCell<Tablet>> {
        let t = Rc::new(RefCell::new(Tablet { on: false, maximized: HashMap::new(), screen: None }));
        if wnck::available() {
            if let Some(screen) = wnck::Screen::get_default_app() {
                screen.force_update();
                let me = Rc::downgrade(&t);
                screen.object().connect_local("window-opened", false, move |a| {
                    // later: set() may be busy with the windows when libwnck tells
                    let w = a[1].get::<glib::Object>().ok().map(wnck::Window::from_object);
                    let me = me.clone();
                    glib::idle_add_local_once(move || {
                        if let (Some(t), Some(w)) = (me.upgrade(), w) {
                            Tablet::opened(&t, &w);
                        }
                    });
                    None
                });
                let me = Rc::downgrade(&t);
                screen.object().connect_local("active-window-changed", false, move |_| {
                    let me = me.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(t) = me.upgrade() {
                            t.borrow_mut().activated();
                        }
                    });
                    None
                });
                t.borrow_mut().screen = Some(screen);
            }
        } else {
            log("tablet mode: no window control (libwnck-3 is missing)");
        }
        put_back_settings(); // left over from a run that stopped while folded
        t
    }

    fn tablet_settings(&self) {
        let mut old = serde_json::Map::new();
        for (c, p, _k, _v) in SETTINGS {
            old.insert(format!("{c}{p}"), xfconf_get(c, p).map_or(Value::Null, Value::String));
        }
        let path = saved();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("json.tmp");
        // json.dump's default layout: {"a": "b", "c": null}
        let text = crate::pyjson::dumps_flat(&Value::Object(old));
        if std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
            log("tablet mode: could not save the settings");
        }
        for (channel, prop, kind, value) in SETTINGS {
            xfconf_set(channel, prop, kind, &value.to_string());
        }
    }

    // ---- windows
    fn app_window(w: &wnck::Window, opening: bool) -> bool {
        if w.window_type() != wnck::TYPE_NORMAL || w.is_skip_tasklist() || w.is_above() {
            return false;
        }
        if w.transient().is_some() {
            return false; // a dialog of another window
        }
        if opening {
            let (_x, _y, ww, wh) = w.geometry();
            if ww < SMALL.0 || wh < SMALL.1 {
                return false;
            }
        }
        true
    }

    fn fill(&mut self, w: &wnck::Window) {
        if w.is_fullscreen() || w.is_maximized() {
            return;
        }
        if w.is_minimized() {
            return; // done when it is opened again
        }
        self.maximized.insert(w.xid(), w.geometry());
        w.maximize();
    }

    fn opened(t: &Rc<RefCell<Tablet>>, w: &wnck::Window) {
        if !t.borrow().on {
            return;
        }
        let xid = w.xid();
        let me = Rc::downgrade(t);
        // once it has its size and type
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            let Some(t) = me.upgrade() else { return };
            let wins = t.borrow().screen.as_ref().map(|s| s.windows()).unwrap_or_default();
            for win in wins {
                if win.xid() == xid && t.borrow().on && Tablet::app_window(&win, true) {
                    t.borrow_mut().fill(&win);
                }
            }
        });
    }

    /// A window brought back (from minimized, or from the dock) fills the screen too.
    fn activated(&mut self) {
        let w = if self.on { self.screen.as_ref().and_then(|s| s.active_window()) } else { None };
        if let Some(w) = w {
            if Tablet::app_window(&w, true) {
                self.fill(&w);
            }
        }
    }

    /// Android's Home: every window out of the way, the desktop and dock showing.
    pub fn home(&self) {
        if let Some(s) = &self.screen {
            s.toggle_showing_desktop(true);
        }
    }

    // ---- switching
    pub fn set(&mut self, on: bool) {
        if on == self.on {
            return;
        }
        self.on = on;
        if on {
            self.tablet_settings();
            if let Some(s) = self.screen.clone() {
                s.force_update();
                for w in s.windows() {
                    if Tablet::app_window(&w, false) {
                        self.fill(&w);
                    }
                }
            }
            log(&format!("tablet mode: on ({} window(s) filled the screen)", self.maximized.len()));
        } else {
            put_back_settings();
            let mut back = Vec::new();
            if let Some(s) = &self.screen {
                s.force_update();
                for w in s.windows() {
                    if let Some(&g) = self.maximized.get(&w.xid()) {
                        if w.is_maximized() {
                            w.unmaximize();
                            back.push((w, g));
                        }
                    }
                }
            }
            self.maximized.clear();
            let n = back.len();
            if !back.is_empty() {
                // Electron apps pick a size of their own
                glib::timeout_add_local_once(std::time::Duration::from_millis(400), move || {
                    for (w, g) in back {
                        if !w.is_maximized() {
                            w.set_geometry_nw(g.0, g.1, g.2, g.3);
                        }
                    }
                });
            }
            log(&format!("tablet mode: off ({n} window(s) back to their size)"));
        }
    }
}

/// The DPI and bar sizes as they were before tablet mode, if they were saved.
pub fn put_back_settings() {
    let path = saved();
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let Ok(Value::Object(old)) = serde_json::from_str::<Value>(&text) else { return };
    for (channel, prop, kind, _value) in SETTINGS {
        match old.get(&format!("{channel}{prop}")) {
            Some(Value::Null) | None => {}
            Some(Value::String(s)) => xfconf_set(channel, prop, kind, s),
            Some(v) => xfconf_set(channel, prop, kind, &v.to_string()),
        }
    }
    let _ = std::fs::remove_file(&path);
    log("tablet mode: settings put back");
}
