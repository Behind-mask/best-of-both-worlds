//! Windows-key + arrow window snapping, with a Snap Assist picker. Keyboard shortcuts call
//! ~/.local/bin/win-key, which writes the arrow's name into a small pipe (win-snap.fifo);
//! Alt+Tab and the touchscreen's gestures (touch-gestures) come through it too.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gdk::prelude::*;
use glib::{ControlFlow, IOCondition};

use super::overview::{ordinary, View};
use super::{ui, wnck, x};
use crate::paths;

#[derive(Clone, Copy, PartialEq)]
enum Before {
    Max,
    Rect((i32, i32, i32, i32)),
}

/// (place, arrow) -> new place
fn moves(arrow: &str, place: &str) -> Option<&'static str> {
    Some(match (arrow, place) {
        ("left", "free" | "max") => "L",
        ("left", "L" | "R" | "TL" | "BL") => "restore",
        ("left", "TR") => "TL",
        ("left", "BR") => "BL",
        ("right", "free" | "max") => "R",
        ("right", "R" | "L" | "TR" | "BR") => "restore",
        ("right", "TL") => "TR",
        ("right", "BL") => "BR",
        ("up", "free") => "max",
        ("up", "L") => "TL",
        ("up", "R") => "TR",
        ("up", "BL") => "L",
        ("up", "BR") => "R",
        ("up", "TL" | "TR") => "max",
        ("down", "max") => "restore",
        ("down", "L") => "BL",
        ("down", "R") => "BR",
        ("down", "TL") => "L",
        ("down", "TR") => "R",
        ("down", "BL" | "BR" | "free") => "min",
        _ => return None,
    })
}

fn screen_size() -> (i32, i32) {
    gdk::Display::default()
        .and_then(|d| d.monitor(0))
        .map(|m| (m.geometry().width(), m.geometry().height()))
        .unwrap_or((1366, 768))
}

pub fn slots() -> HashMap<&'static str, (i32, i32, i32, i32)> {
    let (w, h) = screen_size();
    let (a, b) = (w / 2, h / 2);
    HashMap::from([
        ("L", (0, 0, a, h)),
        ("R", (a, 0, w - a, h)),
        ("TL", (0, 0, a, b)),
        ("TR", (a, 0, w - a, b)),
        ("BL", (0, b, a, h - b)),
        ("BR", (a, b, w - a, h - b)),
    ])
}

const SLOT_ORDER: [&str; 6] = ["L", "R", "TL", "TR", "BL", "BR"];

/// Invisible border some apps draw around themselves: left, right, top, bottom.
fn shadow(win: &wnck::Window) -> (i32, i32, i32, i32) {
    let mut v = x::prop(win.xid(), "_GTK_FRAME_EXTENTS");
    v.resize(4, 0);
    (v[0] as i32, v[1] as i32, v[2] as i32, v[3] as i32)
}

fn visible_rect(win: &wnck::Window) -> (i32, i32, i32, i32) {
    let (x, y, w, h) = win.geometry();
    let (l, r, t, b) = shadow(win);
    (x + l, y + t, w - l - r, h - t - b)
}

fn move_to(win: &wnck::Window, rect: (i32, i32, i32, i32)) {
    let (x, y, w, h) = rect;
    let (l, r, t, b) = shadow(win);
    win.set_geometry(x - l, y - t, w + l + r, h + t + b);
}

fn immersive(win: &wnck::Window) -> bool {
    !x::prop(win.xid(), "_TOPBAR_IMMERSIVE").is_empty()
}

pub struct Snapper {
    before: RefCell<HashMap<u64, Before>>, // window -> where it was before snapping
    minimized: RefCell<Option<(wnck::Window, Instant)>>, // the last one sent down
    assist: RefCell<Option<Rc<View>>>,
}

impl Snapper {
    pub fn new() -> Rc<Snapper> {
        Rc::new(Snapper { before: RefCell::default(), minimized: RefCell::default(), assist: RefCell::default() })
    }

    fn place_of(&self, win: &wnck::Window) -> &'static str {
        if win.is_maximized() || immersive(win) {
            return "max";
        }
        let (x, y, w, h) = visible_rect(win);
        let slots = slots();
        for name in SLOT_ORDER {
            let (sx, sy, sw, sh) = slots[name];
            // terminals round their size to whole characters, hence the slack
            if [(x, sx), (y, sy), (w, sw), (h, sh)].iter().all(|(p, q)| (p - q).abs() <= 40) {
                return name;
            }
        }
        "free"
    }

    /// Make a maximized or full-screen-browser window movable.
    fn release(&self, win: &wnck::Window) {
        if immersive(win) {
            x::remove_prop(win.xid(), "_TOPBAR_IMMERSIVE");
        }
        if win.is_fullscreen() {
            win.set_fullscreen(false);
        }
        win.unmaximize();
    }

    fn snap(&self, win: &wnck::Window, name: &'static str) {
        self.release(win);
        move_to(win, slots()[name]);
        // some apps put their old size back a moment later: insist once
        let win = win.clone();
        glib::timeout_add_local_once(Duration::from_millis(180), move || move_to(&win, slots()[name]));
    }

    fn maximize(&self, win: &wnck::Window) {
        win.maximize();
        let wm_class = win.class_instance_name();
        let apps = std::fs::read_to_string(paths::home().join(".config/immersive-apps")).unwrap_or_default();
        if apps.split_whitespace().any(|a| a == wm_class) {
            // browsers go back to their full-screen style
            if let Some(ui) = ui() {
                win.activate(ui.now());
            }
            glib::timeout_add_local_once(Duration::from_millis(150), || {
                let _ = std::process::Command::new(paths::helper("immersive-toggle")).spawn();
            });
        }
    }

    fn restore(&self, win: &wnck::Window) {
        let old = self.before.borrow_mut().remove(&win.xid());
        let was_max = win.is_maximized();
        self.release(win);
        if old.is_none() && was_max {
            return; // the window manager remembers the old size
        }
        let rect = match old {
            Some(Before::Max) => return self.maximize(win),
            Some(Before::Rect(r)) => r,
            None => {
                let (w, h) = screen_size();
                let f = |v: i32, k: f64| (v as f64 * k) as i32;
                (f(w, 0.15), f(h, 0.12), f(w, 0.7), f(h, 0.76))
            }
        };
        move_to(win, rect);
        let win = win.clone();
        glib::timeout_add_local_once(Duration::from_millis(180), move || move_to(&win, rect));
    }

    fn target(&self) -> Option<wnck::Window> {
        if let Some(a) = self.assist.borrow().as_ref() {
            if a.is_open() {
                if let super::overview::Kind::Assist(a) = &a.kind {
                    return Some(a.borrow().snapped.clone());
                }
            }
        }
        let ui = ui()?;
        ui.screen.force_update();
        ui.screen.active_window().filter(ordinary)
    }

    pub fn press(&self, arrow: &str) {
        if !["left", "right", "up", "down"].contains(&arrow) {
            return;
        }
        let Some(ui) = ui() else { return };
        let win = self.target();
        if ui.view.borrow().is_some() {
            ui.close();
        }
        *self.assist.borrow_mut() = None;
        let minimized = self.minimized.borrow().clone();
        if let Some((gone, at)) = minimized {
            if arrow == "up" && at.elapsed().as_secs_f64() < 6.0 {
                *self.minimized.borrow_mut() = None;
                ui.screen.force_update();
                if ui.screen.windows().contains(&gone) && gone.is_minimized() {
                    return gone.unminimize(ui.now());
                }
            }
        }
        let Some(win) = win else { return };
        let here = self.place_of(&win);
        let Some(new) = moves(arrow, here) else { return };
        let side = matches!(new, "L" | "R");
        if matches!(here, "free" | "max") && side {
            let b = if here == "max" { Before::Max } else { Before::Rect(visible_rect(&win)) };
            self.before.borrow_mut().insert(win.xid(), b);
        } else if here == "free" && new == "max" {
            self.before.borrow_mut().insert(win.xid(), Before::Rect(visible_rect(&win)));
        }
        match new {
            "min" => {
                *self.minimized.borrow_mut() = Some((win.clone(), Instant::now()));
                win.minimize();
            }
            "max" => self.maximize(&win),
            "restore" => self.restore(&win),
            _ => {
                self.snap(&win, new);
                win.activate(ui.now());
                if matches!(here, "free" | "max") && side {
                    self.offer(&win, if new == "L" { "R" } else { "L" });
                }
            }
        }
    }

    /// Snap Assist: pick a window for the other half.
    fn offer(&self, snapped: &wnck::Window, side: &'static str) {
        let Some(ui) = ui() else { return };
        let space = ui.screen.active_workspace();
        let others: Vec<wnck::Window> = ui
            .screen
            .windows_stacked()
            .into_iter()
            .rev()
            .filter(|w| {
                w != snapped && ordinary(w) && !w.is_minimized()
                    && space.as_ref().is_some_and(|s| w.is_visible_on_workspace(s))
            })
            .take(8)
            .collect();
        if others.is_empty() {
            return;
        }
        ui.remember(Some(&others));
        let v = View::assist(snapped.clone(), &others, side);
        *self.assist.borrow_mut() = Some(v.clone());
        ui.show_view(v);
    }

    /// A window was picked in Snap Assist: what to do once the picker has closed.
    pub fn assist_chose(self: &Rc<Self>, win: &wnck::Window, side: &'static str) -> Box<dyn FnOnce(u32)> {
        let b = if self.place_of(win) == "max" { Before::Max } else { Before::Rect(visible_rect(win)) };
        self.before.borrow_mut().entry(win.xid()).or_insert(b);
        let (me, win) = (self.clone(), win.clone());
        Box::new(move |ts| {
            me.snap(&win, side);
            win.activate(ts);
        })
    }

    /// Listen on win-snap.fifo; `touch` handles "touch:..." words from touch-gestures.
    pub fn listen(self: &Rc<Self>, touch: fn(&[&str])) -> std::io::Result<()> {
        let pipe = paths::runtime_dir().join("win-snap.fifo");
        if pipe.symlink_metadata().is_ok() {
            std::fs::remove_file(&pipe)?;
        }
        let c = CString::new(pipe.as_os_str().as_bytes()).unwrap();
        if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // opened for writing too, so it never reports "end of file"
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NONBLOCK | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let me = self.clone();
        glib::source::unix_fd_add_local(fd, IOCondition::IN, move |fd, _| {
            let mut buf = [0u8; 1024];
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                return ControlFlow::Continue;
            }
            let text = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
            let words: Vec<&str> = text.split_whitespace().collect();
            let keys: Vec<&str> = words.iter().copied().filter(|w| !w.starts_with("touch:")).collect();
            let keys = &keys[keys.len().saturating_sub(3)..];
            for word in words.iter().copied().filter(|w| w.starts_with("touch:")) {
                let parts: Vec<&str> = word.split(':').skip(1).collect();
                touch(&parts);
            }
            for &word in keys {
                if word == "tab" || word == "shift-tab" {
                    if let Some(ui) = ui() {
                        ui.alt_tab(if word == "tab" { 1 } else { -1 });
                    }
                    continue;
                }
                me.press(word);
            }
            ControlFlow::Continue
        });
        Ok(())
    }
}
