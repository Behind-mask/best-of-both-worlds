//! macOS-style Control Center for Xfce.
//!   control-center          open/close the Control Center
//!   control-center --wifi   open straight to the Wi-Fi list
//!   control-center --bt     open straight to the Bluetooth list
//!   (--anchor=X centres it under that x position: the tray icon that was clicked)
//! "Edit Controls" at the bottom lets you show/hide, move and resize each control.
//! The layout is saved in ~/.config/control-center/layout.json
//!
//! cc-tray hosts it in its always-running process so it opens at once; cc-open reaches it
//! through $XDG_RUNTIME_DIR/control-center.fifo, one request per line.

mod layout;
mod marquee;
pub(crate) mod media;
mod system;
mod window;

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

use window::ControlCenter;

const APP_ID: &str = "local.bobw.ControlCenter";

pub struct App {
    pub app: gtk::Application,
    win: RefCell<Option<Rc<ControlCenter>>>,
}

impl App {
    fn new() -> Rc<App> {
        let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
        let me = Rc::new(App { app: app.clone(), win: RefCell::new(None) });
        let w = Rc::downgrade(&me);
        app.connect_command_line(move |_, cl| {
            let args: Vec<String> = cl.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
            if let Some(me) = w.upgrade() {
                me.handle(&args);
            }
            0
        });
        me
    }

    /// Open/close for the given arguments.
    pub fn handle(self: &Rc<Self>, args: &[String]) {
        let start = if args.iter().any(|a| a == "--wifi") {
            "wifi"
        } else if args.iter().any(|a| a == "--bt") {
            "bt"
        } else {
            "main"
        };
        let mut anchor = None;
        for a in args {
            if let Some(v) = a.strip_prefix("--anchor=") {
                match v.parse::<i32>() {
                    Ok(n) => anchor = Some(n),
                    Err(_) => {
                        eprintln!("control-center: bad {a}");
                        return;
                    }
                }
            }
        }
        let current = self.win.borrow().clone();
        if let Some(win) = current.filter(|w| w.win.is_visible()) {
            let same = win.view() == start && win.anchor == anchor;
            win.close();
            if same || start == "main" {
                return;
            }
        }
        let cc = ControlCenter::new(&self.app, start, anchor);
        // a replaced window is destroyed late: only forget the one that is current
        let (w, me) = (Rc::downgrade(self), Rc::downgrade(&cc));
        cc.win.connect_destroy(move |_| {
            if let Some(app) = w.upgrade() {
                let mut cur = app.win.borrow_mut();
                if cur.as_ref().is_some_and(|c| std::ptr::eq(Rc::as_ptr(c), me.as_ptr())) {
                    *cur = None;
                }
            }
        });
        *self.win.borrow_mut() = Some(cc);
    }
}

/// For cc-tray: the Control Center inside the calling program, reachable through
/// control-center.fifo (cc-open) and the program's own command line (control-center ...).
/// None when a separate Control Center is already running.
pub fn host() -> Option<Rc<App>> {
    let app = App::new();
    if let Err(e) = app.app.register(gio::Cancellable::NONE) {
        crate::warn!("could not host the Control Center: {e}");
        return None;
    }
    if app.app.is_remote() {
        return None;
    }
    let a = app.clone();
    let fifo = crate::paths::runtime_dir().join("control-center.fifo");
    if let Err(e) = crate::fifo::listen_lines(&fifo, move |line| {
        let args: Vec<String> = line.split_whitespace().map(String::from).collect();
        a.handle(&args);
    }) {
        crate::warn!("no control-center.fifo: {e}");
    }
    Some(app)
}

/// On its own: one single-instance program; a second start hands its arguments to the first.
pub fn run_standalone() -> i32 {
    glib::set_prgname(Some("control-center"));
    let app = App::new();
    let args: Vec<String> = std::env::args().collect();
    app.app.run_with_args(&args).into()
}
