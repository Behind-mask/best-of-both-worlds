//! Touchscreen gestures, as on a Windows 11 touch laptop (and an iPad).
//!
//!   press and hold        right-click (a ring fills under the finger first)
//!   swipe in, left edge   Control Center
//!   swipe in, right edge  Back, as on a phone (an arrow follows the finger; slide back
//!                         to the edge before lifting to cancel)
//!   swipe down, top edge  show the top bar; from the right quarter: Control Center (iPad)
//!   swipe up, bottom edge show the dock; keep going up a third of the screen: Task View
//!   double tap            in a video player (VLC, mpv, Celluloid...): on the right side
//!                         skip forward, on the left side skip back (keep tapping to skip
//!                         more); in the middle it stays the player's (full screen)
//!   3 fingers up / down   Task View / show the desktop (same as the touchpad)
//!   3 fingers sideways    switch apps (keep sliding to move, lift to choose)
//!   4 fingers sideways    switch desktops
//!   slide over letters    on the touch keyboard: swipe typing (see swipe.rs); taps and
//!                         held keys go straight to the keyboard
//!   touching              hides the mouse pointer until the mouse or touchpad is used
//!   tablet posture        a text box tapped on the touchscreen brings up the on-screen
//!                         keyboard (only when folded into a tablet or tent: see posture.rs),
//!                         and a keyboard button sits in the bottom-right corner for apps
//!                         that don't say when a text box is tapped
//!
//! Tablet mode (folded into a tablet or tent, laptop screen only): it works like an Android
//! tablet. Apps fill the screen and text is bigger (see tablet.rs), and the edges work as
//! Android's gesture navigation does:
//!
//!   swipe in, either side Back
//!   swipe down, top edge  Control Center (Android's quick settings and notifications)
//!   swipe up, bottom edge Home: the desktop and dock, every window out of the way; keep
//!                         going up a third of the screen: Task View (Android's Recents),
//!                         where a card flicked up closes its app
//!
//! Everything else (tap, drag, scroll, pinch, two fingers) goes to the app exactly as
//! before. How: an X "touch grab" shows us each touch first. Within a moment (the finger
//! moves, lifts, or a second finger comes) we either give it back to the app, which then
//! gets all of it from the start, or keep it as a gesture, and then the app never sees it.
//! No touch is held longer than the press-and-hold time.
//!
//!   touch-gestures          run (autostarted at login)
//!   touch-gestures --log    also print each decision

mod posture;
pub mod recognize;
pub mod swipe;
mod tablet;
mod typing;
mod x;

use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use gtk::cairo;
use gtk::prelude::*;

use crate::paths;
use posture::Posture;
use recognize::{Out, Recognizer, Rect, BACK};
use tablet::Tablet;
use typing::Typing;
use x::{Ev, Screen};

static LOGGING: AtomicBool = AtomicBool::new(false);
/// Seconds since start: only differences count, as with Python's time.monotonic().
fn now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() + 1000.0
}

pub(crate) fn log(msg: &str) {
    let time = glib::DateTime::now_local().ok().and_then(|t| t.format("%H:%M:%S").ok()).unwrap_or_default();
    let line = format!("{time} {msg}");
    if LOGGING.load(Ordering::Relaxed) {
        println!("{line}");
        let _ = std::io::stdout().flush();
    }
    let file = paths::home().join(".cache/touch-gestures.log");
    let big = std::fs::metadata(&file).map(|m| m.len() > 200_000).unwrap_or(false);
    let f = std::fs::OpenOptions::new().create(true).write(true).append(!big).truncate(big).open(&file);
    if let Ok(mut f) = f {
        let _ = writeln!(f, "{line}");
    }
}

/// Video players a double tap skips in, and the keys that skip back / forward in each
/// (most use the arrow keys; VLC's plain arrows don't, Alt+arrow is its 10 second jump).
fn player_keys(app: &str) -> Option<(&'static str, &'static str)> {
    const ARROWS: [&str; 19] = [
        "mpv", "celluloid", "io.github.celluloid_player.celluloid", "totem", "org.gnome.totem",
        "parole", "smplayer", "haruna", "org.kde.haruna", "clapper", "com.github.rafostar.clapper",
        "showtime", "org.gnome.showtime", "dragon", "org.kde.dragonplayer", "kaffeine", "mplayer",
        "xplayer", "hypnotix",
    ];
    if app == "vlc" {
        Some(("alt+Left", "alt+Right"))
    } else if ARROWS.contains(&app) {
        Some(("Left", "Right"))
    } else {
        None
    }
}
/// In a video player: taps in the left / right 40% skip back / forward.
const SEEK_SIDE: f64 = 0.4;

/// Hand a gesture to mac-gestures (Task View, app switcher, desktops).
fn tell_gestures(word: &str) {
    let fifo = paths::runtime_dir().join("win-snap.fifo");
    let f = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&fifo);
    match f {
        Ok(mut f) => {
            let _ = f.write_all(format!("{word}\n").as_bytes());
        }
        Err(_) => log("mac-gestures is not running"),
    }
}
use std::os::unix::fs::OpenOptionsExt;

// ---------------------------------------------------------------- the ring and the hint
const SIZE: i32 = 64;

fn overlay() -> gtk::Window {
    let w = gtk::Window::new(gtk::WindowType::Popup);
    w.set_app_paintable(true);
    if let Some(v) = WidgetExt::screen(&w).and_then(|s| s.rgba_visual()) {
        w.set_visual(Some(&v));
    }
    w.set_default_size(SIZE, SIZE);
    w.realize();
    w.input_shape_combine_region(Some(&cairo::Region::create())); // touches go through it
    w
}

fn clear(cr: &cairo::Context) {
    cr.set_operator(cairo::Operator::Source);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    let _ = cr.paint();
    cr.set_operator(cairo::Operator::Over);
}

/// The press-and-hold ring.
struct Ring {
    win: gtk::Window,
    progress: Rc<Cell<f64>>,
}

impl Ring {
    fn new() -> Ring {
        let win = overlay();
        let progress = Rc::new(Cell::new(0.0));
        let p = progress.clone();
        win.connect_draw(move |_, cr| {
            clear(cr);
            let (c, r) = (SIZE as f64 / 2.0, SIZE as f64 / 2.0 - 6.0);
            cr.set_line_width(4.0);
            cr.arc(c, c, r, 0.0, 2.0 * PI);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.25);
            let _ = cr.stroke_preserve();
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.18);
            cr.set_line_width(6.0);
            let _ = cr.stroke();
            cr.set_line_width(4.0);
            cr.arc(c, c, r, -PI / 2.0, -PI / 2.0 + 2.0 * PI * p.get());
            cr.set_source_rgba(0.04, 0.52, 1.0, 0.95); // macOS accent blue
            let _ = cr.stroke();
            glib::Propagation::Stop
        });
        Ring { win, progress }
    }
}

/// The arrow that follows a Back swipe, and the chevrons a double tap skip shows.
struct Hint {
    win: gtk::Window,
    kind: Rc<Cell<&'static str>>,
    progress: Rc<Cell<f64>>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl Hint {
    fn new() -> Rc<Hint> {
        let win = overlay();
        let kind = Rc::new(Cell::new("back"));
        let progress = Rc::new(Cell::new(0.0));
        let (k, p) = (kind.clone(), progress.clone());
        win.connect_draw(move |_, cr| {
            clear(cr);
            let (c, r) = (SIZE as f64 / 2.0, SIZE as f64 / 2.0 - 4.0);
            let kind = k.get();
            let ready = kind != "back" || p.get() >= 1.0;
            cr.arc(c, c, r, 0.0, 2.0 * PI);
            if ready {
                cr.set_source_rgba(0.04, 0.52, 1.0, 0.92); // macOS accent blue
            } else {
                cr.set_source_rgba(0.12, 0.13, 0.15, 0.55 + 0.3 * p.get());
            }
            let _ = cr.fill();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.95);
            cr.set_line_width(4.0);
            cr.set_line_cap(cairo::LineCap::Round);
            cr.set_line_join(cairo::LineJoin::Round);
            let way = if kind == "forward" { 1.0 } else { -1.0 };
            let dxs: &[f64] = if kind == "back" { &[0.0] } else { &[-7.0, 7.0] };
            for dx in dxs {
                let tip = c + way * 8.0 + dx;
                cr.move_to(tip - way * 10.0, c - 11.0);
                cr.line_to(tip, c);
                cr.line_to(tip - way * 10.0, c + 11.0);
                let _ = cr.stroke();
            }
            glib::Propagation::Stop
        });
        Rc::new(Hint { win, kind, progress, timer: RefCell::new(None) })
    }

    fn show(self: &Rc<Self>, kind: &'static str, x: f64, y: f64, progress: f64, linger: Option<u64>) {
        if let Some(t) = self.timer.borrow_mut().take() {
            t.remove();
        }
        self.kind.set(kind);
        self.progress.set(progress);
        self.win.move_((x - SIZE as f64 / 2.0) as i32, (y - SIZE as f64 / 2.0) as i32);
        if !self.win.is_visible() {
            self.win.show();
        }
        self.win.queue_draw();
        if let Some(ms) = linger {
            let me = Rc::downgrade(self);
            *self.timer.borrow_mut() = Some(glib::timeout_add_local_once(Duration::from_millis(ms), move || {
                if let Some(me) = me.upgrade() {
                    me.timer.borrow_mut().take();
                    me.win.hide();
                }
            }));
        }
    }
}

// ---------------------------------------------------------------- doing
struct Doer {
    scr: Rc<RefCell<Screen>>,
    ring: Rc<Ring>,
    hint: Rc<Hint>,
    typing: Option<Rc<RefCell<Typing>>>,
    tablet: Rc<RefCell<Tablet>>,
}

impl Out for Doer {
    fn keyboard(&mut self, x: f64, y: f64) -> Option<&'static str> {
        self.typing.as_ref().and_then(|t| t.borrow_mut().at(x, y))
    }
    fn type_start(&mut self, x: f64, y: f64) {
        if let Some(t) = &self.typing {
            t.borrow_mut().start(x, y);
        }
    }
    fn type_point(&mut self, x: f64, y: f64) {
        if let Some(t) = &self.typing {
            t.borrow_mut().point(x, y);
        }
    }
    fn type_end(&mut self) {
        if let Some(t) = &self.typing {
            Typing::end(t);
        }
    }
    fn own(&mut self, ids: &[u32]) {
        self.scr.borrow().allow(ids, true);
    }
    fn give(&mut self, ids: &[u32]) {
        self.scr.borrow().allow(ids, false);
    }
    fn ring(&mut self, at: Option<(f64, f64, f64)>) {
        let Some((x, y, p)) = at else {
            self.ring.win.hide();
            return;
        };
        self.ring.progress.set(p.clamp(0.0, 1.0));
        self.ring.win.move_((x - SIZE as f64 / 2.0) as i32, (y - SIZE as f64 / 2.0) as i32);
        if !self.ring.win.is_visible() {
            self.ring.win.show();
        }
        self.ring.win.queue_draw();
    }
    fn right_click(&mut self, x: f64, y: f64) {
        self.scr.borrow().right_click(x, y);
    }
    fn seek_side(&mut self, x: f64, y: f64) -> Option<&'static str> {
        let (app, g) = self.scr.borrow_mut().app_at(x, y)?;
        player_keys(&app)?;
        let share = (x - g.0 as f64) / g.2.max(1) as f64;
        if share < SEEK_SIDE {
            Some("back")
        } else if share > 1.0 - SEEK_SIDE {
            Some("forward")
        } else {
            None
        }
    }
    fn seek(&mut self, way: &str, x: f64, y: f64) {
        let Some((app, _g)) = self.scr.borrow_mut().app_at(x, y) else { return };
        if let Some((back, fwd)) = player_keys(&app) {
            self.scr.borrow().keys(if way == "forward" { fwd } else { back });
            self.hint.show(if way == "forward" { "forward" } else { "back" }, x, y, 1.0, Some(450));
        }
    }
    fn back_arrow(&mut self, y: Option<f64>, inward: f64, edge: &str, screen: Rect) {
        let Some(y) = y else {
            if self.hint.kind.get() == "back" {
                self.hint.win.hide();
            }
            return;
        };
        let (sx, _sy, sw, _sh) = screen;
        let p = (inward / BACK).clamp(0.0, 1.0);
        let step = 8.0 + p * (SIZE as f64 / 2.0 + 6.0);
        let x = if edge == "left" { sx as f64 + step } else { (sx + sw) as f64 - step };
        self.hint.show("back", x, y, p, None);
    }
    fn tablet(&mut self) -> bool {
        self.tablet.borrow().on
    }
    fn swipe(&mut self, way: &str, fingers: usize) {
        tell_gestures(&format!("touch:{way}:{fingers}"));
    }
    fn step(&mut self, way: i32) {
        tell_gestures(&format!("touch:step:{way}"));
    }
    fn done(&mut self) {
        tell_gestures("touch:done");
    }
    fn edge(&mut self, action: &str, x: f64, y: f64, screen: Rect) {
        let (sx, sy, sw, sh) = screen;
        match action {
            "back" => {
                // the "back" mouse button, at the finger: browsers, Files, VS Code, most
                // apps go back a page for it
                let bx = (sx as f64 + BACK).max(x.min((sx + sw) as f64 - BACK));
                self.scr.borrow().click(bx, y, 8);
            }
            "home" => self.tablet.borrow().home(),
            "taskview" => tell_gestures("touch:taskview"),
            "control" => {
                let child = std::process::Command::new(paths::helper("cc-open"))
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
                if let Ok(mut c) = child {
                    std::thread::spawn(move || c.wait());
                }
            }
            "topbar" => self.scr.borrow().pointer_to(x, sy as f64), // the top bar slides in
            _ => self.scr.borrow().pointer_to(x, (sy + sh - 1) as f64), // the dock slides in
        }
    }
    fn note(&mut self, msg: &str) {
        log(msg);
    }
}

// ---------------------------------------------------------------- the program
struct Main {
    scr: Rc<RefCell<Screen>>,
    rec: RefCell<Recognizer<Doer>>,
    timer: RefCell<Option<glib::SourceId>>,
    posture: RefCell<Posture>,
    touching: Cell<bool>,
    mode: Cell<Option<&'static str>>,
    button: Option<gio::Settings>,
    typing: Option<Rc<RefCell<Typing>>>,
    tablet: Rc<RefCell<Tablet>>,
}

impl Main {
    /// Onboard's floating keyboard button, shown only in tablet posture, like the touch
    /// keyboard button Windows puts on the taskbar in tablet mode.
    fn keyboard_button(&self, on: bool) {
        if let Some(b) = &self.button {
            if b.boolean("in-use") != on {
                let _ = b.set_boolean("in-use", on);
                log(&format!("keyboard button: {}", if on { "shown" } else { "hidden" }));
            }
        }
    }

    /// The on-screen keyboard comes up by itself only in tablet posture, and only while the
    /// touchscreen is the thing in use (a mouse click in a text box never brings it).
    /// Onboard's auto-show stays on; it asks ~/.cache/touch-keyboard-mode first. (Switching
    /// auto-show off instead made Onboard pop the keyboard up: it shows itself when
    /// auto-show ends.)
    fn auto_keyboard(&self) {
        let want = if self.touching.get() && self.posture.borrow().tablet { "tablet" } else { "laptop" };
        if Some(want) != self.mode.get() {
            let file = paths::home().join(".cache/touch-keyboard-mode");
            let tmp = paths::home().join(".cache/touch-keyboard-mode.tmp");
            match std::fs::write(&tmp, format!("{want}\n")).and_then(|_| std::fs::rename(&tmp, &file)) {
                Ok(()) => {
                    self.mode.set(Some(want));
                    log(&format!(
                        "keyboard: {}",
                        if want == "tablet" { "comes up for text boxes" } else { "stays down" }
                    ));
                }
                Err(e) => log(&format!("keyboard mode: {e}")),
            }
        }
    }

    fn touch_mode(&self, on: bool) {
        self.scr.borrow_mut().cursor(!on);
        self.touching.set(on);
        self.auto_keyboard();
    }

    fn hide_keyboard(&self) {
        if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            bus.call(
                Some("org.onboard.Onboard"),
                "/org/onboard/Onboard/Keyboard",
                "org.onboard.Onboard.Keyboard",
                "Hide",
                None,
                None,
                gio::DBusCallFlags::NO_AUTO_START,
                2000,
                gio::Cancellable::NONE,
                |_| {},
            );
        }
    }

    /// Once a second while nothing is going on; four times a second while the posture may
    /// be changing or the touch keyboard is up (so it can learn where the keys are).
    fn check_posture(self: &Rc<Self>) {
        let mut busy = false;
        if let Some(t) = &self.typing {
            if self.rec.borrow().touches.is_empty() {
                busy = Typing::idle(t);
            }
        }
        if self.posture.borrow_mut().poll(now()) {
            self.auto_keyboard();
            let tablet = self.posture.borrow().tablet;
            self.keyboard_button(tablet);
            if !tablet {
                self.hide_keyboard(); // unfolded: put the keyboard away, like Windows
            }
        }
        // tablet mode: folded, with the laptop screen the only one (a monitor means a desk)
        let monitors = gdk::Display::default().map_or(1, |d| d.n_monitors());
        let want = self.posture.borrow().tablet && monitors == 1;
        if want != self.tablet.borrow().on {
            self.tablet.borrow_mut().set(want);
        }
        let fast = busy || self.posture.borrow().changing() || !self.rec.borrow().touches.is_empty();
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(if fast { 250 } else { 1000 }), move || {
            me.check_posture()
        });
        self.on_x(); // anything that came in while we asked the X server
    }

    fn schedule(self: &Rc<Self>) {
        if let Some(t) = self.timer.borrow_mut().take() {
            t.remove();
        }
        let wait = self.rec.borrow_mut().tick(now());
        if let Some(wait) = wait {
            let me = self.clone();
            let ms = ((wait * 1000.0) as u64).max(1);
            *self.timer.borrow_mut() = Some(glib::timeout_add_local_once(Duration::from_millis(ms), move || {
                me.timer.borrow_mut().take();
                me.schedule();
                me.on_x();
            }));
        }
    }

    fn on_x(self: &Rc<Self>) {
        loop {
            let evs = match self.scr.borrow_mut().events() {
                Ok(e) => e,
                Err(e) => {
                    eprintln!("touch-gestures: lost the display ({e})");
                    std::process::exit(1);
                }
            };
            if evs.is_empty() {
                break;
            }
            for ev in evs {
                let t = now();
                match ev {
                    Ev::Begin(tid, x, y) => {
                        self.touch_mode(true);
                        let empty = self.rec.borrow().touches.is_empty();
                        let screen = if empty {
                            self.scr.borrow().monitor_at(x, y)
                        } else {
                            self.rec.borrow().screen.unwrap_or((0, 0, 1 << 15, 1 << 15))
                        };
                        self.rec.borrow_mut().begin(tid, x, y, t, screen);
                    }
                    Ev::Update(tid, x, y) => self.rec.borrow_mut().update(tid, x, y, t),
                    Ev::End(tid) => self.rec.borrow_mut().end(tid, t),
                    Ev::Pointer(src) => {
                        if !self.scr.borrow().ignore.contains(&src) {
                            self.touch_mode(false);
                        }
                    }
                }
            }
            self.schedule();
        }
    }

    fn bye(&self) {
        self.tablet.borrow_mut().set(false);
        self.touch_mode(false);
        self.keyboard_button(false);
        gio::Settings::sync();
        gtk::main_quit();
    }
}

pub fn run() -> i32 {
    // for touch-gestures-undo: tablet mode's settings back, if a stopped run left them
    if std::env::args().skip(1).any(|a| a == "--put-back") {
        tablet::put_back_settings();
        return 0;
    }
    if std::env::args().skip(1).any(|a| a == "--log") {
        LOGGING.store(true, Ordering::Relaxed);
    }
    let lock = paths::runtime_dir().join("touch-gestures.lock");
    let Ok(file) = std::fs::OpenOptions::new().create(true).write(true).truncate(true).open(&lock) else {
        eprintln!("touch-gestures: cannot open {}", lock.display());
        return 1;
    };
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        eprintln!("touch-gestures is already running");
        return 1;
    }
    std::mem::forget(file); // held for the life of the program
    if gtk::init().is_err() {
        eprintln!("touch-gestures: no display");
        return 1;
    }
    let scr = match Screen::open() {
        Ok(s) => Rc::new(RefCell::new(s)),
        Err(e) => {
            eprintln!("{e}");
            return 1;
        }
    };
    now();
    let posture = Posture::new();
    let button = gio::SettingsSchemaSource::default()
        .and_then(|s| s.lookup("org.onboard.icon-palette", true))
        .map(|_| gio::Settings::new("org.onboard.icon-palette"));
    let ring = Rc::new(Ring::new());
    let hint = Hint::new();
    let typing = Some(Typing::new(scr.clone()));
    let tablet = Tablet::new();
    let doer = Doer { scr: scr.clone(), ring, hint, typing: typing.clone(), tablet: tablet.clone() };
    let main = Rc::new(Main {
        scr: scr.clone(),
        rec: RefCell::new(Recognizer::new(doer, LOGGING.load(Ordering::Relaxed))),
        timer: RefCell::new(None),
        posture: RefCell::new(posture),
        touching: Cell::new(false),
        mode: Cell::new(None),
        button,
        typing,
        tablet,
    });
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        let m = main.clone();
        glib::unix_signal_add_local(sig, move || {
            m.bye();
            glib::ControlFlow::Break
        });
    }
    main.touch_mode(false);
    main.keyboard_button(false); // until the posture is known
    let m = main.clone();
    glib::timeout_add_local_once(Duration::from_millis(250), move || m.check_posture());
    let fd = scr.borrow().fd();
    let m = main.clone();
    let id = glib::source::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| {
        m.on_x();
        glib::ControlFlow::Continue
    });
    // touches before anything else, as the Python one had it
    if let Some(src) = glib::MainContext::default().find_source_by_id(&id) {
        use glib::translate::{IntoGlib, ToGlibPtr};
        unsafe { glib::ffi::g_source_set_priority(src.to_glib_none().0, glib::Priority::HIGH.into_glib()) };
    }
    main.on_x();
    log("watching the touchscreen");
    gtk::main();
    0
}
