//! mac-power: macOS-style shut down / restart / log out questions.
//!   mac-power shutdown | restart | logout   "Are you sure...?" with a 60 second countdown
//!   mac-power power                         power-key dialog: Shut Down, Restart, Sleep, Log Out, Cancel
//!   mac-power sleep | lock                  no question, like macOS
//! The actions themselves are done by xfce4-session-logout (so apps are closed properly).
//! Follows the light/dark theme. Esc = Cancel, Return = the blue button, Space = focused button.
//! MAC_POWER_DRY_RUN=1 only prints what it would do (for testing).
//!
//! The same program as the Python `mac-power` it replaces, with the same application id, so a
//! second call is handed to the dialog already open (whichever of the two it is).

use std::cell::RefCell;
use std::ffi::{CString, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

const APP_ID: &str = "local.bobw.MacPower";
const SECONDS: u32 = 60;

fn action(kind: &str) -> &'static [&'static str] {
    match kind {
        "shutdown" => &["xfce4-session-logout", "--halt"],
        "restart" => &["xfce4-session-logout", "--reboot"],
        "logout" => &["xfce4-session-logout", "--logout"],
        "sleep" => &["xfce4-session-logout", "--suspend"],
        _ => &["xflock4"],
    }
}

/// (title, message with {} for the seconds left, button)
fn question(kind: &str) -> Option<(&'static str, &'static str, &'static str)> {
    Some(match kind {
        "shutdown" => ("Are you sure you want to shut down your computer now?",
                       "If you do nothing, the computer will shut down automatically in {} seconds.",
                       "Shut Down"),
        "restart" => ("Are you sure you want to restart your computer now?",
                      "If you do nothing, the computer will restart automatically in {} seconds.",
                      "Restart"),
        "logout" => ("Are you sure you want to quit all applications and log out now?",
                     "If you do nothing, you will be logged out automatically in {} seconds.",
                     "Log Out"),
        _ => return None,
    })
}

const CSS: &str = "
window.mac-alert { background: transparent; }
.alert {
  background-color: @bg; border-radius: 12px; padding: 20px 16px 16px 16px;
  border: 1px solid @edge; color: @fg;
  box-shadow: 0 8px 30px rgba(0,0,0,0.35);
  margin: 24px;
}
.alert .title { font-weight: 700; font-size: 13px; color: @fg; }
.alert .message { font-size: 11px; color: @fg; }
.alert button {
  background-image: none; background-color: @btn; color: @fg;
  border: none; border-radius: 6px; box-shadow: 0 0.5px 1px rgba(0,0,0,0.25);
  min-height: 26px; padding: 0 8px; font-size: 13px; outline: none;
  text-shadow: none; -gtk-icon-shadow: none;
}
.alert button label { color: @fg; }
.alert button:hover { background-color: @btnhover; }
.alert button:active { background-color: @btnactive; }
.alert button:focus:not(.primary) { box-shadow: 0 0 0 3px rgba(10,122,255,0.45); }
.alert button.primary { background-color: #0a7aff; }
.alert button.primary label { color: #ffffff; }
.alert button.primary:hover { background-color: #2b8bff; }
.alert button.primary:active { background-color: #0063d1; }
";

const DARK: [(&str, &str); 6] = [
    ("bg", "rgba(44,44,46,0.97)"), ("fg", "#ffffff"), ("edge", "rgba(255,255,255,0.12)"),
    ("btn", "rgba(255,255,255,0.16)"), ("btnhover", "rgba(255,255,255,0.22)"),
    ("btnactive", "rgba(255,255,255,0.28)"),
];
const LIGHT: [(&str, &str); 6] = [
    ("bg", "rgba(242,242,242,0.98)"), ("fg", "#1d1d1f"), ("edge", "rgba(0,0,0,0.10)"),
    ("btn", "#ffffff"), ("btnhover", "#f6f6f6"), ("btnactive", "#e2e2e2"),
];

/// a set, non-empty environment variable (Python's `if GLib.getenv(...)`)
fn env(name: &str) -> Option<String> {
    glib::getenv(name).map(|v| v.to_string_lossy().into_owned()).filter(|v| !v.is_empty())
}

fn is_dark() -> bool {
    let name = env("GTK_THEME")
        .or_else(|| gtk::Settings::default().and_then(|s| s.gtk_theme_name()).map(String::from))
        .unwrap_or_default();
    name.to_lowercase().contains("dark")
}

fn run(kind: &str) {
    let argv = action(kind);
    if env("MAC_POWER_DRY_RUN").is_some() {
        // for testing: say what would happen
        println!("mac-power would run: {}", argv.join(" "));
        return;
    }
    let mut cmd = Command::new(argv[0]);
    cmd.args(&argv[1..]);
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    if let Err(e) = cmd.spawn() {
        // as Python words an OSError: "[Errno 2] No such file or directory: 'xflock4'"
        let text = e.to_string();
        let text = text.split(" (os error").next().unwrap_or(&text);
        match e.raw_os_error() {
            Some(n) => eprintln!("mac-power: [Errno {n}] {text}: '{}'", argv[0]),
            None => eprintln!("mac-power: {text}"),
        }
    }
}

#[derive(Default)]
struct State {
    win: Option<gtk::Window>,
    timer: Option<glib::SourceId>,
    kind: String,
    left: u32,
    msg: Option<gtk::Label>,
    default_btn: Option<gtk::Button>,
}

type Shared = Rc<RefCell<State>>;

fn close(st: &Shared) {
    let (timer, win) = {
        let mut s = st.borrow_mut();
        (s.timer.take(), s.win.take())
    };
    if let Some(t) = timer {
        t.remove();
    }
    if let Some(w) = win {
        unsafe { w.destroy() };
    }
}

fn finish(st: &Shared, act: &str) {
    close(st);
    run(act);
}

fn update_msg(st: &Shared) {
    let s = st.borrow();
    if let (Some(msg), Some(q)) = (&s.msg, question(&s.kind)) {
        msg.set_text(&q.1.replace("{}", &s.left.to_string()));
    }
}

fn show(app: &gtk::Application, st: &Shared, kind: &str) {
    if st.borrow().win.is_some() {
        close(st);
    }
    {
        let mut s = st.borrow_mut();
        s.kind = kind.to_string();
        s.left = SECONDS;
    }
    let power = kind == "power";
    let q = question(kind);
    let win = gtk::Window::new(gtk::WindowType::Toplevel);
    win.set_application(Some(app));
    win.style_context().add_class("mac-alert");
    win.set_title(if power { "Shut Down" } else { q.unwrap().2 });
    if let Some(vis) = WidgetExt::screen(&win).and_then(|s| s.rgba_visual()) {
        win.set_visual(Some(&vis));
    }
    win.set_app_paintable(true);
    win.set_decorated(false);
    win.set_resizable(false);
    win.set_keep_above(true);
    win.set_skip_taskbar_hint(true);
    win.set_skip_pager_hint(true);
    win.set_type_hint(gdk::WindowTypeHint::Dialog);
    win.set_position(gtk::WindowPosition::CenterAlways);
    {
        let st = st.clone();
        win.connect_key_press_event(move |_, ev| {
            let k = ev.keyval();
            if k == gdk::keys::constants::Escape {
                close(&st);
                return glib::Propagation::Stop;
            }
            if k == gdk::keys::constants::Return || k == gdk::keys::constants::KP_Enter {
                let b = st.borrow().default_btn.clone();
                if let Some(b) = b {
                    b.clicked(); // like macOS: Return = blue button, Space = focused one
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
    }
    {
        let st = st.clone();
        win.connect_delete_event(move |_, _| {
            close(&st);
            glib::Propagation::Stop
        });
    }

    let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bx.style_context().add_class("alert");
    bx.set_size_request(260, -1);

    let icon = gtk::Image::from_icon_name(Some("computer"), gtk::IconSize::Dialog);
    icon.set_pixel_size(64);
    bx.pack_start(&icon, false, false, 0);

    let title = if power { question("shutdown").unwrap().0 } else { q.unwrap().0 };
    let t = gtk::Label::new(Some(title));
    t.style_context().add_class("title");
    t.set_line_wrap(true);
    t.set_max_width_chars(30);
    t.set_justify(gtk::Justification::Center);
    t.set_margin_top(14);
    bx.pack_start(&t, false, false, 0);

    st.borrow_mut().msg = None;
    if !power {
        let msg = gtk::Label::new(None);
        msg.style_context().add_class("message");
        msg.set_line_wrap(true);
        msg.set_max_width_chars(36);
        msg.set_justify(gtk::Justification::Center);
        msg.set_margin_top(8);
        bx.pack_start(&msg, false, false, 0);
        st.borrow_mut().msg = Some(msg);
        update_msg(st);
    }

    let (buttons, order): (gtk::Box, Vec<(&str, Option<&str>, bool)>) = if power {
        (gtk::Box::new(gtk::Orientation::Vertical, 8),
         vec![("Shut Down", Some("shutdown"), true), ("Restart", Some("restart"), false),
              ("Sleep", Some("sleep"), false), ("Log Out", Some("logout"), false),
              ("Cancel", None, false)])
    } else {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        b.set_homogeneous(true);
        (b, vec![("Cancel", None, false), (q.unwrap().2, Some(kind), true)])
    };
    buttons.set_margin_top(18);
    st.borrow_mut().default_btn = None;
    for (label, act, default) in order {
        let b = gtk::Button::with_label(label);
        if default {
            b.style_context().add_class("primary");
            st.borrow_mut().default_btn = Some(b.clone());
        }
        let st = st.clone();
        let act = act.map(String::from);
        b.connect_clicked(move |_| match &act {
            None => close(&st),
            Some(a) => finish(&st, a), // from the power-key dialog macOS acts at once, too
        });
        buttons.pack_start(&b, true, true, 0);
    }
    bx.pack_start(&buttons, false, false, 0);

    win.add(&bx);
    st.borrow_mut().win = Some(win.clone());
    win.show_all();
    win.present_with_time(gtk::current_event_time());
    let b = st.borrow().default_btn.clone();
    if let Some(b) = b {
        b.grab_focus();
    }
    {
        let st = st.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(150), move || {
            let w = st.borrow().win.clone();
            if let Some(gw) = w.and_then(|w| w.window()) {
                gw.focus(gdk::ffi::GDK_CURRENT_TIME as u32);
            }
        });
    }
    if !power {
        let st2 = st.clone();
        let id = glib::timeout_add_seconds_local(1, move || on_tick(&st2));
        st.borrow_mut().timer = Some(id);
    }
}

fn on_tick(st: &Shared) -> glib::ControlFlow {
    let (left, kind) = {
        let mut s = st.borrow_mut();
        s.left = s.left.saturating_sub(1);
        (s.left, s.kind.clone())
    };
    if left == 0 {
        // this source ends by returning Break: forget it so close() does not remove it again
        st.borrow_mut().timer = None;
        finish(st, &kind);
        return glib::ControlFlow::Break;
    }
    update_msg(st);
    glib::ControlFlow::Continue
}

/// gtk_init_check with the real argv, as PyGObject does on `import Gtk`: GTK takes its own
/// options (--display and so on) out, and the rest goes to the application.
fn gtk_init_args() -> Vec<String> {
    let args: Vec<OsString> = std::env::args_os().collect();
    let owned: Vec<CString> = args.iter().map(|a| CString::new(a.as_bytes()).unwrap_or_default()).collect();
    let mut ptrs: Vec<*mut libc::c_char> = owned.iter().map(|c| c.as_ptr() as *mut _).collect();
    ptrs.push(std::ptr::null_mut());
    let mut argc = args.len() as libc::c_int;
    let mut argv = ptrs.as_mut_ptr();
    let ok = unsafe { gtk_sys::gtk_init_check(&mut argc, &mut argv) } != 0;
    let rest = (0..argc as usize)
        .map(|i| unsafe { std::ffi::CStr::from_ptr(*argv.add(i)) })
        .map(|c| OsString::from_vec(c.to_bytes().to_vec()).to_string_lossy().into_owned())
        .collect();
    if ok {
        unsafe { gtk::set_initialized() };
    }
    rest
}

fn main() {
    let args = gtk_init_args();
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    app.connect_startup(|_| {
        let mut css = CSS.to_string();
        for (k, v) in if is_dark() { DARK } else { LIGHT } {
            css = format!("@define-color {k} {v};\n{css}");
        }
        let prov = gtk::CssProvider::new();
        let _ = prov.load_from_data(css.as_bytes());
        if let Some(screen) = gdk::Screen::default() {
            gtk::StyleContext::add_provider_for_screen(&screen, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        }
    });
    let st: Shared = Rc::default();
    app.connect_command_line(move |app, cl| {
        let args = cl.arguments();
        let kind = args.get(1).map(|a| a.to_string_lossy().into_owned()).unwrap_or_else(|| "power".into());
        if kind == "sleep" || kind == "lock" {
            run(&kind);
            return 0;
        }
        if question(&kind).is_none() && kind != "power" {
            eprintln!("usage: mac-power shutdown|restart|logout|power|sleep|lock");
            return 2;
        }
        show(app, &st, &kind);
        0
    });
    std::process::exit(app.run_with_args(&args).value());
}
