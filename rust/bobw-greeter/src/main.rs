//! macOS-style login and lock screen for LightDM (Best of Both Worlds).
//!
//! LightDM runs this as its greeter. The same screen is shown when the screen is locked
//! (light-locker asks LightDM for a greeter with the lock hint).
//!
//!   bobw-greeter              run as the LightDM greeter
//!   bobw-greeter --check      start-up self test, used by the wrapper to fall back
//!   bobw-greeter --preview [lock|login] [--fullscreen]
//!                             show it in a normal window with a pretend LightDM
//!
//! A port of the Python greeter.py this project had before. If it cannot start, the
//! wrapper (greeter/bobw-greeter-session) uses the standard lightdm-gtk-greeter.

mod draw;
mod ldm;
mod py;
mod system;

use draw::{avatar, background, status_icons, symbolic, FONT};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use ldm::{Greeter, Signal, User};
use std::cell::{Cell, RefCell};
use std::ffi::{CString, OsString};
use std::io::Read;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};
use system::{lid_closed, set_touch, touchscreens, Posture};

const CSS: &str = r#"
* { font-family: "Ubuntu Sans", "Lato", sans-serif; }
window, .bg { background: transparent; }
label { color: white; text-shadow: 0 1px 3px rgba(0,0,0,0.35); }
.name { font-size: 17px; font-weight: 600; }
.small-name { font-size: 12px; font-weight: 500; }
.ph { font-size: 13px; color: rgba(255,255,255,0.62); text-shadow: none; }
.hint { font-size: 12px; color: rgba(255,255,255,0.80); }
.status { font-size: 13px; font-weight: 600; }
entry.pw {
  background: rgba(255,255,255,0.20);
  color: white; caret-color: white;
  border: none; border-radius: 999px; box-shadow: none; outline: none;
  min-height: 30px; padding: 0 6px 0 14px;
  font-size: 13px;
}
entry.pw:focus { background: rgba(255,255,255,0.26); box-shadow: none; }
entry.pw image { color: white; -gtk-icon-shadow: none; }
entry.pw selection { background: rgba(255,255,255,0.35); }
button.flat-round {
  background: transparent; border: none; box-shadow: none; padding: 2px;
}
button.flat-round:hover .circle { background: rgba(255,255,255,0.32); }
button.flat-round:active .circle { background: rgba(255,255,255,0.42); }
.circle {
  background: rgba(255,255,255,0.20); border-radius: 999px;
  min-width: 40px; min-height: 40px;
}
.circle image { color: white; }
button.flat-round label { font-size: 12px; font-weight: 500; }
button.user { background: transparent; border: none; box-shadow: none; padding: 6px; border-radius: 12px; }
button.user:hover { background: rgba(255,255,255,0.12); }
"#;

/// An error that Python raised out of a LightDM call: its traceback's last line
type R = Result<(), String>;

/// In a signal handler Python printed the traceback and carried on.
fn report(r: R) {
    if let Err(e) = r {
        eprintln!("Traceback (most recent call last):\n{e}");
    }
}

fn add_class(w: &impl IsA<gtk::Widget>, c: &str) {
    w.style_context().add_class(c);
}

// ---------------------------------------------------------------- touch keyboard
/// Onboard, embedded at the bottom of the screen with the password box. The desktop's own
/// Onboard lives on the desktop's X server and can't show on the lock screen's.
struct TouchKeyboard {
    screen: Weak<Screen>,
    shown: Cell<bool>,
    height: Cell<i32>,
    proc: RefCell<Option<Child>>,
    old: RefCell<Vec<Child>>,
    win: gtk::Window,
    socket: gtk::Socket,
}

impl TouchKeyboard {
    fn new(screen: &Rc<Screen>) -> Rc<TouchKeyboard> {
        let win = gtk::Window::new(gtk::WindowType::Popup); // never takes the keyboard focus
        win.set_accept_focus(false);
        let socket = gtk::Socket::new();
        let kb = Rc::new(TouchKeyboard {
            screen: Rc::downgrade(screen),
            shown: Cell::new(false),
            height: Cell::new(0),
            proc: RefCell::new(None),
            old: RefCell::new(Vec::new()),
            win: win.clone(),
            socket: socket.clone(),
        });
        let weak = Rc::downgrade(&kb);
        socket.connect_plug_removed(move |_| {
            if let Some(kb) = weak.upgrade() {
                kb.on_gone();
            }
            true // keep the socket for the next one
        });
        win.add(&socket);
        socket.show();
        win.realize();
        kb.place(&screen.geo.borrow().clone());
        kb.start();
        kb
    }

    fn place(&self, geo: &gdk::Rectangle) {
        let portrait = geo.height() > geo.width();
        let h = 200.max((geo.height() as f64 * if portrait { 0.26 } else { 0.34 }) as i32);
        self.height.set(h);
        self.win.move_(geo.x(), geo.y() + geo.height() - h);
        self.win.resize(geo.width(), h);
        self.win.set_size_request(geo.width(), h);
        if let Some(s) = self.screen.upgrade() {
            s.place_password();
        }
    }

    fn start(self: &Rc<Self>) {
        let mut cmd: Vec<&str> = vec!["onboard", "--xid", "-l", "Compact", "-t", "/usr/share/onboard/themes/Nightshade.theme"];
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|v| v.is_empty())
            && std::path::Path::new("/usr/bin/dbus-run-session").exists()
        {
            cmd.splice(0..0, ["dbus-run-session", "--"]); // Onboard wants a session bus
        }
        let mut c = Command::new(cmd[0]);
        c.args(&cmd[1..]).stdout(Stdio::piped()).stderr(Stdio::null());
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        let mut child = match c.spawn() {
            Ok(ch) => ch,
            Err(e) => {
                let n = e.raw_os_error().unwrap_or(0);
                let msg = unsafe { std::ffi::CStr::from_ptr(libc::strerror(n)) }.to_string_lossy().into_owned();
                eprintln!("touch keyboard not started: [Errno {n}] {msg}: '{}'", cmd[0]);
                return;
            }
        };
        let fd = child.stdout.as_ref().map(|s| std::os::fd::AsRawFd::as_raw_fd(s)).unwrap_or(-1);
        if let Some(old) = self.proc.replace(None) {
            self.old.borrow_mut().push(old);
        }
        self.old.borrow_mut().retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_)) | Err(_)));
        let mut out = child.stdout.take();
        *self.proc.borrow_mut() = Some(child);
        let weak = Rc::downgrade(self);
        glib::source::unix_fd_add_local(fd, glib::IOCondition::IN | glib::IOCondition::HUP, move |_, cond| {
            // one line: the window id onboard made for us
            let mut line = Vec::new();
            if cond.contains(glib::IOCondition::IN) {
                if let Some(o) = out.as_mut() {
                    let mut b = [0u8; 1];
                    while let Ok(1) = o.read(&mut b) {
                        line.push(b[0]);
                        if b[0] == b'\n' {
                            break;
                        }
                    }
                }
            }
            match py::int(&String::from_utf8_lossy(&line)) {
                Some(xid) if xid >= 0 => {
                    if let Some(kb) = weak.upgrade() {
                        kb.socket.add_id(xid as _);
                    }
                }
                _ => eprintln!("touch keyboard: no window from onboard"),
            }
            if let (Some(kb), Some(o)) = (weak.upgrade(), out.take()) {
                kb.keep_pipe(o); // Python kept the pipe open
            }
            glib::ControlFlow::Break
        });
    }

    fn keep_pipe(&self, o: std::process::ChildStdout) {
        if let Some(c) = self.proc.borrow_mut().as_mut() {
            c.stdout = Some(o);
        }
    }

    /// Onboard closed (its own close key) or crashed: hide, and have it ready again.
    fn on_gone(self: &Rc<Self>) {
        self.set_shown(false);
        self.stop();
        let me = self.clone();
        glib::timeout_add_seconds_local_once(1, move || me.start());
    }

    fn set_shown(&self, on: bool) {
        if on == self.shown.get() {
            return;
        }
        self.shown.set(on);
        if on {
            self.win.show();
        } else {
            self.win.hide();
        }
        if let Some(s) = self.screen.upgrade() {
            s.place_password();
        }
    }

    fn stop(&self) {
        if let Some(c) = self.proc.borrow_mut().as_mut() {
            if let Ok(None) = c.try_wait() {
                unsafe { libc::killpg(c.id() as i32, 15) };
            }
        }
    }
}

// ---------------------------------------------------------------- the screen
struct Screen {
    g: Greeter,
    users: Vec<User>,
    preview: bool,
    lock: bool,
    user: RefCell<Option<String>>,
    busy: Cell<bool>,
    screens: RefCell<Vec<(gtk::Window, gtk::Overlay, gdk::Rectangle)>>,
    current: Cell<usize>,
    main: RefCell<Option<gtk::Window>>,
    keyboard: RefCell<Option<Rc<TouchKeyboard>>>,
    has_touch: bool,
    posture: RefCell<Posture>,
    lid: Cell<Option<bool>>,
    geo: RefCell<gdk::Rectangle>,
    date_px: Cell<i32>,
    time_px: Cell<i32>,
    moving: Vec<gtk::Widget>, // widgets that go with the password box to another screen
    top: gtk::Box,
    date_label: gtk::Label,
    time_label: gtk::Label,
    bottom: gtk::Box,
    picker: gtk::Box,
    single: gtk::Box,
    avatar_slot: gtk::Box,
    name_label: gtk::Label,
    entry: gtk::Entry,
    entry_box: gtk::Box,
    ph: gtk::Label,
    hint: gtk::Label,
    back_btn: gtk::Button,
    row: Option<gtk::Box>,
    kb_button: gtk::Button,
    power_buttons: Vec<(gtk::Button, Option<&'static str>)>,
}

impl Screen {
    fn new(g: Greeter, users: Vec<User>, preview: bool, fullscreen: bool) -> Result<Rc<Screen>, String> {
        let lock = g.lock_hint();
        let mut want = None;
        if !preview {
            // never touch the desktop's screens in a preview
            want = system::apply_session_layout();
            system::map_touch_to_builtin();
        }
        let display = gdk::Display::default().expect("display");
        let mons: Vec<gdk::Monitor> = (0..display.n_monitors()).filter_map(|i| display.monitor(i)).collect();
        let primary = system::main_monitor(&display, &mons, want.as_deref());
        let pg = primary.geometry();
        let has_touch = !touchscreens().is_empty();
        let posture = Posture::new();

        // the widgets of build() (made once, on the main screen's window)
        let top = gtk::Box::new(gtk::Orientation::Vertical, 0);
        top.set_halign(gtk::Align::Center);
        top.set_valign(gtk::Align::Start);
        let date_label = gtk::Label::new(None);
        let time_label = gtk::Label::new(None);
        top.pack_start(&date_label, false, false, 0);
        top.pack_start(&time_label, false, false, 0);
        let mut moving: Vec<gtk::Widget> = vec![top.clone().upcast()];

        let status = status_icons();
        status.set_halign(gtk::Align::End);
        status.set_valign(gtk::Align::Start);
        status.set_margin_top(10);
        status.set_margin_end(18);
        moving.push(status.upcast());

        let bottom = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bottom.set_halign(gtk::Align::Center);
        bottom.set_valign(gtk::Align::End);
        moving.push(bottom.clone().upcast());

        // users to pick from (only when there is more than one and none is chosen)
        let picker = gtk::Box::new(gtk::Orientation::Horizontal, 26);
        picker.set_halign(gtk::Align::Center);
        bottom.pack_start(&picker, false, false, 0);

        let single = gtk::Box::new(gtk::Orientation::Vertical, 0);
        single.set_halign(gtk::Align::Center);
        let avatar_slot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        avatar_slot.set_halign(gtk::Align::Center);
        single.pack_start(&avatar_slot, false, false, 0);
        let name_label = gtk::Label::new(None);
        add_class(&name_label, "name");
        name_label.set_margin_top(12);
        single.pack_start(&name_label, false, false, 0);

        let entry = gtk::Entry::new();
        add_class(&entry, "pw");
        entry.set_visibility(false);
        entry.set_invisible_char(Some('●'));
        entry.set_width_chars(20);
        entry.set_max_width_chars(20);
        entry.set_size_request(210, -1);
        entry.set_halign(gtk::Align::Center);
        let entry_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        entry_box.set_halign(gtk::Align::Center);
        entry_box.set_margin_top(12);
        let ph = gtk::Label::new(None);
        add_class(&ph, "ph");
        ph.set_halign(gtk::Align::Start);
        ph.set_margin_start(15);
        let ov = gtk::Overlay::new();
        ov.add(&entry);
        ov.add_overlay(&ph);
        ov.set_overlay_pass_through(&ph, true);
        entry_box.pack_start(&ov, false, false, 0);
        single.pack_start(&entry_box, false, false, 0);

        let hint = gtk::Label::new(None);
        add_class(&hint, "hint");
        hint.set_margin_top(10);
        hint.set_no_show_all(true);
        single.pack_start(&hint, false, false, 0);

        let back_btn = gtk::Button::with_label("Other users");
        add_class(&back_btn, "user");
        back_btn.set_halign(gtk::Align::Center);
        back_btn.set_margin_top(6);
        back_btn.set_no_show_all(true);
        single.pack_start(&back_btn, false, false, 0);
        bottom.pack_start(&single, false, false, 0);

        let mut power_buttons = Vec::new();
        let mut row = None;
        if !lock {
            let r = gtk::Box::new(gtk::Orientation::Horizontal, 36);
            r.set_halign(gtk::Align::Center);
            r.set_valign(gtk::Align::End);
            for (label, icon, act) in [("Sleep", "weather-clear-night-symbolic", "sleep"),
                                       ("Restart", "system-reboot-symbolic", "restart"),
                                       ("Shut Down", "system-shutdown-symbolic", "shutdown")] {
                let b = power_button(Some(label), icon);
                r.pack_start(&b, false, false, 0);
                power_buttons.push((b, Some(act)));
            }
            moving.push(r.clone().upcast());
            row = Some(r);
        }

        // touch keyboard button, bottom right (like the one on Windows' tablet taskbar)
        let kb_button = power_button(None, "input-keyboard-symbolic");
        kb_button.set_halign(gtk::Align::End);
        kb_button.set_valign(gtk::Align::End);
        if let Some(c) = kb_button.child() {
            c.show_all();
        }
        kb_button.set_no_show_all(true);
        moving.push(kb_button.clone().upcast());
        power_buttons.push((kb_button.clone(), None));

        let s = Rc::new(Screen {
            g,
            users,
            preview,
            lock,
            user: RefCell::new(None),
            busy: Cell::new(false),
            screens: RefCell::new(Vec::new()),
            current: Cell::new(0),
            main: RefCell::new(None),
            keyboard: RefCell::new(None),
            has_touch,
            posture: RefCell::new(posture),
            lid: Cell::new(None),
            geo: RefCell::new(pg),
            date_px: Cell::new(0),
            time_px: Cell::new(0),
            moving,
            top,
            date_label,
            time_label,
            bottom,
            picker,
            single,
            avatar_slot,
            name_label,
            entry,
            entry_box,
            ph,
            hint,
            back_btn,
            row,
            kb_button,
            power_buttons,
        });
        s.connect_widgets();
        {
            let w = Rc::downgrade(&s);
            ldm::set_handler(move |sig| {
                let Some(s) = w.upgrade() else { return };
                match sig {
                    Signal::Prompt(text, ty) => s.on_prompt(text.as_deref(), ty),
                    Signal::Message(text) => s.show_hint(text.as_deref().unwrap_or("")),
                    Signal::Complete => report(s.on_complete()),
                }
            });
        }

        for m in &mons {
            let mut geo = m.geometry();
            if *m != primary && (geo.x(), geo.y(), geo.width(), geo.height()) == (pg.x(), pg.y(), pg.width(), pg.height()) {
                continue; // mirrors the main screen: its window would cover the password box
            }
            if preview {
                if *m != primary {
                    continue;
                }
                if !fullscreen {
                    geo = gdk::Rectangle::new(0, 0, 1280, 720);
                }
            }
            let win = gtk::Window::new(gtk::WindowType::Toplevel);
            win.set_title("Login");
            win.set_decorated(false);
            win.move_(geo.x(), geo.y());
            win.set_default_size(geo.width(), geo.height());
            win.set_size_request(geo.width(), geo.height());
            win.set_resizable(false);
            let overlay = gtk::Overlay::new();
            overlay.add(&background(geo.width(), geo.height()));
            win.add(&overlay);
            if *m == primary {
                for w in &s.moving {
                    overlay.add_overlay(w);
                }
                s.size_for(&geo);
                *s.main.borrow_mut() = Some(win.clone());
                s.current.set(s.screens.borrow().len());
            }
            {
                let w = Rc::downgrade(&s);
                win.connect_key_press_event(move |_, ev| match w.upgrade() {
                    Some(s) => s.on_key(ev),
                    None => glib::Propagation::Proceed,
                });
            }
            win.add_events(gdk::EventMask::POINTER_MOTION_MASK | gdk::EventMask::BUTTON_PRESS_MASK);
            for motion in [true, false] {
                let w = Rc::downgrade(&s);
                let f = move |win: &gtk::Window| {
                    if let Some(s) = w.upgrade() {
                        s.on_pointer(win);
                    }
                    glib::Propagation::Proceed
                };
                if motion {
                    win.connect_motion_notify_event(move |win, _| f(win));
                } else {
                    win.connect_button_press_event(move |win, _| f(win));
                }
            }
            s.screens.borrow_mut().push((win.clone(), overlay, geo));
            if preview && fullscreen {
                win.fullscreen();
            }
        }
        if preview {
            if let Some(m) = s.main.borrow().as_ref() {
                let w = Rc::downgrade(&s);
                m.connect_destroy(move |_| {
                    if let Some(s) = w.upgrade() {
                        s.quit();
                    }
                });
            }
        }

        s.tick();
        {
            let w = Rc::downgrade(&s);
            glib::timeout_add_seconds_local(1, move || {
                if let Some(s) = w.upgrade() {
                    s.tick();
                }
                glib::ControlFlow::Continue
            });
        }

        let wins: Vec<gtk::Window> = s.screens.borrow().iter().map(|x| x.0.clone()).collect();
        for w in wins {
            w.show_all();
        }
        s.kb_button.set_visible(s.has_touch && !lid_closed());
        if !preview {
            s.warp_pointer();
        }
        s.after_show()?;
        if s.has_touch {
            let kb = TouchKeyboard::new(&s);
            *s.keyboard.borrow_mut() = Some(kb);
            s.auto_keyboard(true);
        }
        Ok(s)
    }

    fn connect_widgets(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        let me = move || w.upgrade();
        {
            let me = me.clone();
            self.entry.connect_activate(move |_| if let Some(s) = me() { report(s.submit()) });
        }
        {
            let me = me.clone();
            self.entry.connect_changed(move |_| if let Some(s) = me() { s.update_icons() });
        }
        {
            let me = me.clone();
            self.entry.connect_icon_press(move |_, _, _| if let Some(s) = me() { report(s.submit()) });
        }
        {
            let me = me.clone();
            self.back_btn.connect_clicked(move |_| if let Some(s) = me() { report(s.show_picker()) });
        }
        for (b, act) in &self.power_buttons {
            let me = me.clone();
            let act = *act;
            b.connect_clicked(move |_| if let Some(s) = me() { s.on_power(act) });
        }
    }

    fn quit(&self) {
        // also on SIGTERM
        if let Some(kb) = self.kb() {
            kb.stop();
        }
        gtk::main_quit();
    }

    fn kb(&self) -> Option<Rc<TouchKeyboard>> {
        self.keyboard.borrow().clone()
    }

    fn main_win(&self) -> Option<gtk::Window> {
        self.main.borrow().clone()
    }

    // -------- layout
    /// Clock size and margins for the screen the password box is on.
    fn size_for(&self, geo: &gdk::Rectangle) {
        let h = geo.height() as f64;
        *self.geo.borrow_mut() = *geo;
        self.top.set_margin_top((h * 0.075) as i32);
        self.date_px.set(18.max((h * 0.022) as i32));
        self.time_px.set(64.max((h * 0.105) as i32));
        if let Some(r) = &self.row {
            r.set_margin_bottom((h * 0.035) as i32);
        }
        self.kb_button.set_margin_end((h * 0.025) as i32);
        self.kb_button.set_margin_bottom((h * 0.025) as i32);
        self.place_password();
    }

    /// Password box above the touch keyboard while it is up.
    fn place_password(&self) {
        let h = self.geo.borrow().height() as f64;
        let mut m = (h * if !self.lock { 0.20 } else { 0.13 }) as i32;
        let kb = self.kb();
        let shown = kb.as_ref().is_some_and(|k| k.shown.get());
        if let (true, Some(k)) = (shown, &kb) {
            m = m.max(k.height.get() + 24);
            self.kb_button.set_margin_bottom(k.height.get() + 12);
        } else {
            self.kb_button.set_margin_bottom((h * 0.025) as i32);
        }
        self.bottom.set_margin_bottom(m);
        if let Some(r) = &self.row {
            r.set_visible(!shown); // power buttons would sit under the keyboard
        }
    }

    // -------- several screens: the password box goes where the pointer or a finger is
    fn warp_pointer(&self) {
        let g = *self.geo.borrow();
        let Some(display) = gdk::Display::default() else { return };
        if let (Some(p), Some(screen)) = (display.default_seat().and_then(|s| s.pointer()), gdk::Screen::default()) {
            p.warp(&screen, g.x() + g.width().div_euclid(2), g.y() + g.height().div_euclid(2));
        }
    }

    fn on_pointer(self: &Rc<Self>, win: &gtk::Window) {
        let i = self.screens.borrow().iter().position(|s| &s.0 == win);
        if let Some(i) = i {
            if i != self.current.get() {
                self.move_to(i);
            }
        }
    }

    fn move_to(self: &Rc<Self>, i: usize) {
        let (old, win, overlay, geo) = {
            let sc = self.screens.borrow();
            (sc[self.current.get()].1.clone(), sc[i].0.clone(), sc[i].1.clone(), sc[i].2)
        };
        for w in &self.moving {
            old.remove(w);
            overlay.add_overlay(w);
        }
        self.current.set(i);
        *self.main.borrow_mut() = Some(win);
        self.size_for(&geo);
        self.tick_clock();
        if let Some(kb) = self.kb() {
            kb.place(&geo);
        }
        self.idle_focus();
    }

    fn idle_focus(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(s) = w.upgrade() {
                s.focus_entry();
            }
        });
    }

    // -------- touch keyboard
    fn toggle_keyboard(self: &Rc<Self>) {
        let Some(kb) = self.kb() else { return };
        kb.set_shown(!kb.shown.get());
        self.idle_focus();
    }

    /// Up in tablet or tent posture, down in laptop posture (as on the desktop).
    fn auto_keyboard(&self, force: bool) {
        let Some(kb) = self.kb() else { return };
        // between posture changes the user's own choice (button, real keyboard) stands
        if force {
            self.posture.borrow_mut().judge_now();
        } else if !self.posture.borrow_mut().poll() {
            return;
        }
        let tablet = self.posture.borrow().tablet;
        kb.set_shown(tablet && !lid_closed());
    }

    fn on_power(self: &Rc<Self>, action: Option<&str>) {
        match action {
            None => self.toggle_keyboard(), // the keyboard button
            Some(a) if self.preview => println!("power {a}"),
            Some(a) => ldm::power(a),
        }
    }

    // -------- users
    fn after_show(self: &Rc<Self>) -> R {
        let mut chosen = self.g.select_user_hint().filter(|c| !c.is_empty());
        if chosen.is_none() && self.users.len() == 1 {
            chosen = Some(self.users[0].name()).filter(|c| !c.is_empty());
        }
        if chosen.is_none() && !self.preview {
            chosen = system::read_last_user();
        }
        match chosen {
            Some(c) if self.users.iter().any(|u| u.name() == c) => self.choose(Some(&c)),
            _ if !self.users.is_empty() && !self.g.hide_users_hint() => self.show_picker(),
            _ => self.choose(None), // type a user name
        }
    }

    fn show_picker(self: &Rc<Self>) -> R {
        if self.g.in_authentication() {
            self.g.cancel_authentication()?;
        }
        *self.user.borrow_mut() = None;
        for c in self.picker.children() {
            self.picker.remove(&c);
        }
        for u in &self.users {
            let b = gtk::Button::new();
            add_class(&b, "user");
            b.set_can_focus(false);
            let bx = gtk::Box::new(gtk::Orientation::Vertical, 8);
            bx.pack_start(&avatar(72, &u.display_name(), u.image().as_deref()), false, false, 0);
            let lab = gtk::Label::new(Some(&u.display_name()));
            add_class(&lab, "small-name");
            bx.pack_start(&lab, false, false, 0);
            b.add(&bx);
            let w = Rc::downgrade(self);
            let n = u.name();
            b.connect_clicked(move |_| {
                if let Some(s) = w.upgrade() {
                    report(s.choose(Some(&n)));
                }
            });
            self.picker.pack_start(&b, false, false, 0);
        }
        self.single.hide();
        self.picker.show_all();
        Ok(())
    }

    fn choose(self: &Rc<Self>, name: Option<&str>) -> R {
        self.picker.hide();
        for c in self.avatar_slot.children() {
            self.avatar_slot.remove(&c);
        }
        *self.user.borrow_mut() = name.map(|n| n.to_string());
        match name {
            Some(n) => {
                let Some(u) = self.users.iter().find(|u| u.name() == n) else {
                    return Err("StopIteration".into());
                };
                self.avatar_slot.pack_start(&avatar(88, &u.display_name(), u.image().as_deref()), false, false, 0);
                self.name_label.set_text(&u.display_name());
                self.entry.set_visibility(false);
                self.set_placeholder("Enter Password");
            }
            None => {
                // no user list: ask for the name first
                self.avatar_slot.pack_start(&avatar(88, "?", None), false, false, 0);
                self.name_label.set_text("Other…");
                self.entry.set_visibility(true);
                self.set_placeholder("Name");
            }
        }
        self.single.show_all();
        self.hint.hide();
        if self.users.len() > 1 && !self.lock {
            self.back_btn.show();
        } else {
            self.back_btn.hide();
        }
        self.entry.set_text("");
        self.start_auth()?;
        self.focus_entry();
        Ok(())
    }

    fn start_auth(&self) -> R {
        if self.g.in_authentication() {
            self.g.cancel_authentication()?;
        }
        self.busy.set(false);
        self.entry.set_sensitive(true);
        let user = self.user.borrow().clone();
        if let Some(u) = user {
            self.g.authenticate(&u)?;
        }
        Ok(())
    }

    fn focus_entry(&self) {
        // No window manager runs on the login screen: give focus ourselves.
        if let Some(gw) = self.main_win().and_then(|m| m.window()) {
            gw.focus(0);
        }
        self.entry.grab_focus();
    }

    // -------- LightDM signals
    fn on_prompt(self: &Rc<Self>, text: Option<&str>, ptype: i32) {
        let secret = ptype == 1;
        self.busy.set(false);
        self.entry.set_sensitive(true);
        self.entry.set_visibility(!secret);
        self.entry.set_text("");
        if secret {
            self.set_placeholder("Enter Password");
        } else {
            let t = py::strip(text.unwrap_or("")).trim_end_matches(':');
            let l = t.to_lowercase();
            self.set_placeholder(if ["login", "username", ""].contains(&l.as_str()) { "Name" } else { t });
        }
        self.update_icons();
        self.idle_focus();
    }

    fn on_complete(self: &Rc<Self>) -> R {
        if self.g.is_authenticated() {
            self.hint.hide();
            if !self.preview {
                system::save_last_user(self.user.borrow().as_deref());
            }
            if let Some(kb) = self.kb() {
                kb.set_shown(false);
                kb.stop();
            }
            let ok = match self.g.start_session_sync() {
                Ok(ok) => ok,
                Err(e) => {
                    eprintln!("start session failed: {e}");
                    false
                }
            };
            if !ok {
                self.show_hint("Could not start the session.");
                self.start_auth()?;
            }
            return Ok(());
        }
        self.shake();
        self.entry.set_text("");
        self.entry.set_sensitive(true);
        if self.user.borrow().is_some() {
            self.start_auth()?;
        } else {
            self.choose(None)?;
        }
        self.idle_focus();
        Ok(())
    }

    // -------- input
    fn submit(&self) -> R {
        if self.busy.get() {
            return Ok(());
        }
        let text = self.entry.text().to_string();
        if !self.g.in_authentication() {
            if self.user.borrow().is_none() {
                // typed a user name
                let t = py::strip(&text);
                if t.is_empty() {
                    return Ok(());
                }
                *self.user.borrow_mut() = Some(t.to_string());
                self.name_label.set_text(t);
                self.entry.set_text("");
                return self.start_auth();
            }
            return self.start_auth();
        }
        self.busy.set(true);
        self.entry.set_sensitive(false);
        self.hint.hide();
        self.g.respond(&text)
    }

    fn set_placeholder(&self, text: &str) {
        self.ph.set_text(text);
    }

    fn update_icons(&self) {
        let has = !self.entry.text().is_empty();
        self.ph.set_visible(!has);
        let caps = gdk::Display::default().and_then(|d| gdk::Keymap::for_display(&d)).is_some_and(|k| k.is_caps_locked());
        let pos = gtk::EntryIconPosition::Secondary;
        if has {
            self.entry.set_icon_from_gicon(pos, Some(&gio::ThemedIcon::new("go-next-symbolic")));
        } else if caps && !EntryExt::is_visible(&self.entry) {
            self.entry.set_icon_from_gicon(pos, Some(&gio::ThemedIcon::new("caps-lock-symbolic")));
        } else {
            self.entry.set_icon_from_gicon(pos, None::<&gio::Icon>);
        }
    }

    fn on_key(self: &Rc<Self>, ev: &gdk::EventKey) -> glib::Propagation {
        if let Some(kb) = self.kb() {
            let dev = ev.source_device();
            if kb.shown.get() && dev.is_some_and(|d| !d.name().map(|n| n.to_lowercase()).unwrap_or_default().contains("xtest")) {
                kb.set_shown(false); // typing on a real keyboard: no need for the touch one
            }
        }
        if ev.keyval() == gdk::keys::constants::Escape {
            self.entry.set_text("");
            if self.users.len() > 1 && !self.lock && self.user.borrow().is_some() {
                report(self.show_picker());
            }
            return glib::Propagation::Stop;
        }
        let w = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(s) = w.upgrade() {
                s.update_icons();
            }
        });
        let string = unsafe {
            let raw: *const gdk::ffi::GdkEventKey = glib::translate::ToGlibPtr::to_glib_none(ev).0;
            let p = (*raw).string;
            (!p.is_null()).then(|| std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned())
        };
        if !self.entry.has_focus() && self.single.is_visible() && string.is_some_and(|s| !s.is_empty() && py::is_printable(&s)) {
            self.focus_entry();
            self.entry.event(ev);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    }

    fn show_hint(&self, text: &str) {
        self.hint.set_text(text);
        self.hint.show();
    }

    fn shake(&self) {
        let t0 = Instant::now();
        let b = self.entry_box.clone();
        glib::timeout_add_local(Duration::from_millis(16), move || {
            let t = t0.elapsed().as_secs_f64();
            if t >= 0.45 {
                b.set_margin_start(0);
                b.set_margin_end(0);
                return glib::ControlFlow::Break;
            }
            let dx = (14.0 * (t * 2.0 * std::f64::consts::PI * 6.5).sin() * (1.0 - t / 0.45)) as i32;
            b.set_margin_start(dx.max(0) * 2);
            b.set_margin_end((-dx).max(0) * 2);
            glib::ControlFlow::Continue
        });
    }

    // -------- clock
    fn tick(&self) {
        let closed = lid_closed();
        if Some(closed) != self.lid.get() {
            if !self.preview {
                set_touch(!closed); // never touch the desktop's devices in a preview
            }
            self.kb_button.set_visible(self.has_touch && !closed);
            if let (Some(kb), true) = (self.kb(), closed) {
                kb.set_shown(false);
            }
            self.lid.set(Some(closed));
        }
        self.auto_keyboard(false);
        self.tick_clock();
    }

    fn tick_clock(&self) {
        let date = strftime("%A %-d %B");
        let hm = strftime("%-I:%M");
        self.date_label.set_markup(&format!(
            "<span font_desc=\"{FONT} {}px\" weight=\"600\" foreground=\"#ffffff\" alpha=\"92%\">{}</span>",
            self.date_px.get(),
            glib::markup_escape_text(&date)
        ));
        self.time_label.set_markup(&format!(
            "<span font_desc=\"{FONT} {}px\" weight=\"700\" foreground=\"#ffffff\" alpha=\"86%\" letter_spacing=\"-2048\">{hm}</span>",
            self.time_px.get()
        ));
    }
}

fn power_button(label: Option<&str>, icon: &str) -> gtk::Button {
    let b = gtk::Button::new();
    add_class(&b, "flat-round");
    b.set_can_focus(false);
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let circle = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    add_class(&circle, "circle");
    circle.set_halign(gtk::Align::Center);
    let img = match symbolic(icon, 18) {
        Some(pb) => gtk::Image::from_pixbuf(Some(&pb)),
        None => gtk::Image::new(),
    };
    img.set_hexpand(true);
    img.set_vexpand(true);
    circle.pack_start(&img, true, true, 0);
    bx.pack_start(&circle, false, false, 0);
    if let Some(l) = label {
        bx.pack_start(&gtk::Label::new(Some(l)), false, false, 0);
    }
    b.add(&bx);
    b
}

/// time.strftime(fmt) for now, in the locale GTK set up
fn strftime(fmt: &str) -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        let f = CString::new(fmt).unwrap_or_default();
        let mut buf = vec![0u8; 512];
        let n = libc::strftime(buf.as_mut_ptr().cast(), buf.len(), f.as_ptr(), &tm);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

fn setup_style() {
    if let Some(s) = gtk::Settings::default() {
        s.set_gtk_theme_name(Some("Adwaita"));
        s.set_gtk_icon_theme_name(Some("Adwaita"));
        s.set_gtk_application_prefer_dark_theme(true);
    }
    let prov = gtk::CssProvider::new();
    let _ = prov.load_from_data(CSS.as_bytes());
    if let Some(screen) = gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(&screen, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 10);
    }
}

fn set_root_cursor() {
    let (Some(d), Some(screen)) = (gdk::Display::default(), gdk::Screen::default()) else { return };
    if let Some(root) = screen.root_window() {
        root.set_cursor(gdk::Cursor::from_name(&d, "default").as_ref());
    }
}

/// gtk_init_check with the real argv, as PyGObject did on `import Gtk`: GTK takes its own
/// options (--display and so on) out, and the rest goes to the program.
fn gtk_init_args() -> Vec<String> {
    // the Python greeter's windows were "greeter.py" to X; keep that name
    glib::set_prgname(Some("greeter.py"));
    let args: Vec<OsString> = std::env::args_os().collect();
    let owned: Vec<CString> = args.iter().map(|a| CString::new(a.as_bytes()).unwrap_or_default()).collect();
    let mut ptrs: Vec<*mut libc::c_char> = owned.iter().map(|c| c.as_ptr() as *mut _).collect();
    ptrs.push(std::ptr::null_mut());
    let mut argc = args.len() as libc::c_int;
    let mut argv = ptrs.as_mut_ptr();
    let ok = unsafe { gtk_sys::gtk_init_check(&mut argc, &mut argv) } != 0;
    let rest = (1..argc as usize)
        .map(|i| unsafe { std::ffi::CStr::from_ptr(*argv.add(i)) })
        .map(|c| OsString::from_vec(c.to_bytes().to_vec()).to_string_lossy().into_owned())
        .collect();
    if ok {
        unsafe { gtk::set_initialized() };
    }
    rest
}

fn on_signals(s: &Rc<Screen>) {
    for sig in [15, 2] {
        // LightDM stops the greeter with SIGTERM
        let w = Rc::downgrade(s);
        glib::unix_signal_add_local_once(sig, move || {
            if let Some(s) = w.upgrade() {
                s.quit();
            }
        });
    }
}

fn main() {
    let args = gtk_init_args();
    let has = |a: &str| args.iter().any(|x| x == a);
    if has("--check") {
        // Everything the real start needs, without talking to LightDM.
        if ldm::lib().is_none() {
            py::crash("ValueError: Namespace LightDM not available");
        }
        let Some(d) = gdk::Display::default() else { py::crash("AssertionError: no display") };
        setup_style();
        let mons: Vec<gdk::Monitor> = (0..d.n_monitors()).filter_map(|i| d.monitor(i)).collect();
        let g = system::main_monitor(&d, &mons, None).geometry();
        draw::load_wallpaper(g.width(), g.height());
        std::process::exit(0);
    }

    if gdk::Display::default().is_none() {
        py::crash("AttributeError: 'NoneType' object has no attribute 'set_property'");
    }
    setup_style();
    if has("--preview") {
        let lock = has("lock");
        let g = Greeter::Fake { lock, user: RefCell::new(None) };
        let screen = match Screen::new(g, ldm::fake_users(), true, has("--fullscreen")) {
            Ok(s) => s,
            Err(e) => py::crash(&e),
        };
        on_signals(&screen);
        gtk::main();
        std::process::exit(0);
    }

    let Some(lib) = ldm::lib() else { py::crash("ValueError: Namespace LightDM not available") };
    let greeter = match Greeter::real(lib) {
        Ok(g) => g,
        Err(e) => py::crash(&e),
    };
    let users = ldm::users(lib);
    let screen = match Screen::new(greeter, users, false, true) {
        Ok(s) => s,
        Err(e) => py::crash(&e),
    };
    set_root_cursor();
    on_signals(&screen);
    gtk::main();
    std::process::exit(0);
}
