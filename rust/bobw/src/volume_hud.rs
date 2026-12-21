//! macOS-style volume popup: a dark, rounded, see-through box with a speaker icon and
//! a segmented bar, shown in the lower middle of the screen for about 1.6 s.
//! When the top-bar island (mac-island) runs, the level shows there instead.
//!
//! The volume keys run `volume-key`, a tiny shell script that writes "up"/"down"/"mute" into
//! $XDG_RUNTIME_DIR/volume-hud.fifo. `volume-hud up|down|mute` started by hand is handed to
//! the running popup through its application name, local.bobw.VolumeHUD.

use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;

use gio::prelude::*;
use gtk::prelude::*;

use crate::{fifo, island, paths};

pub const APP_ID: &str = "local.bobw.VolumeHUD";
const SEGMENTS: usize = 16;
const STEP: u32 = 5; // percent per key press (same as macOS' 1/16 steps)
const HIDE_MS: u64 = 1600;

const CSS: &str = "
window.hud { background: transparent; }
.box { background-color: rgba(28,28,30,0.82); border-radius: 22px; padding: 18px 22px 16px 22px;
       border: 1px solid rgba(255,255,255,0.08); color: #ffffff; }
.seg { background-color: rgba(255,255,255,0.22); border-radius: 3px; min-height: 6px; min-width: 6px; }
.seg.on { background-color: #ffffff; }
.mute { color: rgba(255,255,255,0.6); }
";

fn fifo_path() -> std::path::PathBuf {
    paths::runtime_dir().join("volume-hud.fifo")
}

fn pactl(args: &[&str]) -> String {
    Command::new("pactl")
        .args(args)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// (volume in percent, muted) of the default output.
fn get_volume() -> (u32, bool) {
    let out = pactl(&["get-sink-volume", "@DEFAULT_SINK@"]);
    let vol = out
        .split('/')
        .nth(1)
        .and_then(|s| s.trim().trim_end_matches('%').parse().ok())
        .unwrap_or(0);
    let muted = pactl(&["get-sink-mute", "@DEFAULT_SINK@"]).contains("yes");
    (vol, muted)
}

struct Built {
    win: gtk::Window,
    icon: gtk::Image,
    segs: Vec<gtk::Box>,
}

#[derive(Default)]
struct State {
    built: Option<Built>,
    timer: Option<glib::SourceId>,
    link: Option<island::Link>,
    island: Option<Rc<island::Island>>, // the island in this same process (cc-tray)
}

/// The popup and its key pipe.
#[derive(Clone, Default)]
pub struct Popup(Rc<RefCell<State>>);

impl Popup {
    pub fn setup(&self) {
        self.0.borrow_mut().link = island::Link::new();
        let prov = gtk::CssProvider::new();
        let _ = prov.load_from_data(CSS.as_bytes());
        if let Some(screen) = gdk::Screen::default() {
            gtk::StyleContext::add_provider_for_screen(
                &screen,
                &prov,
                gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }
        let me = self.clone();
        if let Err(e) = fifo::listen(&fifo_path(), move |data| {
            for word in String::from_utf8_lossy(data).split_whitespace() {
                me.do_action(word);
            }
        }) {
            crate::warn!("no key pipe: {e}");
        }
    }

    /// The island runs in this process: the level shows there (instead of over D-Bus).
    pub fn set_island(&self, island: Rc<island::Island>) {
        self.0.borrow_mut().island = Some(island);
    }

    pub fn do_action(&self, action: &str) {
        self.build(); // builds the popup, hidden
        match action {
            "up" => {
                pactl(&["set-sink-mute", "@DEFAULT_SINK@", "0"]);
                pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("+{STEP}%")]);
            }
            "down" => {
                pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("-{STEP}%")]);
            }
            "mute" => {
                pactl(&["set-sink-mute", "@DEFAULT_SINK@", "toggle"]);
            }
            _ => return, // started without a key: stay quiet
        }
        self.show_level();
    }

    fn build(&self) {
        let mut st = self.0.borrow_mut();
        if st.built.is_some() {
            return;
        }
        let win = gtk::Window::new(gtk::WindowType::Popup);
        win.style_context().add_class("hud");
        if let Some(vis) = WidgetExt::screen(&win).and_then(|s| s.rgba_visual()) {
            win.set_visual(Some(&vis));
        }
        win.set_app_paintable(true);
        win.set_keep_above(true);

        let bx = gtk::Box::new(gtk::Orientation::Vertical, 12);
        bx.style_context().add_class("box");
        let icon = gtk::Image::from_icon_name(Some("audio-volume-high-symbolic"), gtk::IconSize::Dialog);
        icon.set_pixel_size(40);
        icon.set_halign(gtk::Align::Center);
        bx.add(&icon);
        let bars = gtk::Box::new(gtk::Orientation::Horizontal, 3);
        bars.set_halign(gtk::Align::Center);
        let segs: Vec<gtk::Box> = (0..SEGMENTS)
            .map(|_| {
                let s = gtk::Box::new(gtk::Orientation::Horizontal, 0);
                s.style_context().add_class("seg");
                s.set_size_request(8, 6);
                bars.add(&s);
                s
            })
            .collect();
        bx.add(&bars);
        win.add(&bx);
        bx.show_all(); // shown only by place(), never at start-up
        st.built = Some(Built { win, icon, segs });
    }

    fn show_level(&self) {
        let (vol, muted) = get_volume();
        {
            let st = self.0.borrow();
            let value = if muted { 0.0 } else { vol as f64 };
            let shown = match (&st.island, &st.link) {
                (Some(island), _) => island.level("volume", value, None),
                (None, Some(link)) => link.level("volume", value, None),
                (None, None) => false,
            };
            if shown {
                if let Some(b) = &st.built {
                    b.win.hide();
                }
                return;
            }
        }
        let on = if muted { 0 } else { (vol as f64 / 100.0 * SEGMENTS as f64).round() as usize };
        let name = if muted || vol == 0 {
            "audio-volume-muted-symbolic"
        } else if vol > 66 {
            "audio-volume-high-symbolic"
        } else if vol > 33 {
            "audio-volume-medium-symbolic"
        } else {
            "audio-volume-low-symbolic"
        };
        {
            let st = self.0.borrow();
            let Some(b) = &st.built else { return };
            for (i, s) in b.segs.iter().enumerate() {
                let ctx = s.style_context();
                if i < on {
                    ctx.add_class("on");
                } else {
                    ctx.remove_class("on");
                }
            }
            b.icon.set_from_icon_name(Some(name), gtk::IconSize::Dialog);
            b.icon.set_pixel_size(40);
            place(&b.win);
        }
        let me = self.clone();
        let mut st = self.0.borrow_mut();
        if let Some(t) = st.timer.take() {
            t.remove();
        }
        st.timer = Some(glib::timeout_add_local_once(
            std::time::Duration::from_millis(HIDE_MS),
            move || {
                let mut st = me.0.borrow_mut();
                st.timer = None;
                if let Some(b) = &st.built {
                    b.win.hide();
                }
            },
        ));
    }
}

fn place(win: &gtk::Window) {
    win.show_all();
    let Some(disp) = gdk::Display::default() else { return };
    let Some(mon) = disp.primary_monitor().or_else(|| disp.monitor(0)) else { return };
    let g = mon.geometry();
    let (w, h) = win.size();
    win.move_(
        g.x() + (g.width() - w).div_euclid(2),
        g.y() + g.height() - h - (g.height() as f64 * 0.14) as i32,
    );
}

fn first_arg(cl: &gio::ApplicationCommandLine) -> String {
    cl.arguments()
        .get(1)
        .map(|a| a.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Hosted in another program (cc-tray): owns the app name with a plain gio::Application.
/// None when a separate volume-hud already runs (leave it to that one).
pub struct Hosted {
    pub app: gio::Application,
    pub popup: Popup,
    _hold: gio::ApplicationHoldGuard,
}

pub fn host() -> Option<Hosted> {
    let app = gio::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    let popup = Popup::default();
    let p = popup.clone();
    app.connect_command_line(move |_, cl| {
        p.do_action(&first_arg(cl));
        0
    });
    if let Err(e) = app.register(gio::Cancellable::NONE) {
        crate::warn!("could not host the volume popup: {e}");
        return None;
    }
    if app.is_remote() {
        return None;
    }
    let hold = app.hold();
    popup.setup();
    Some(Hosted { app, popup, _hold: hold })
}

/// On its own (`volume-hud up|down|mute`): one single-instance app, so quick key presses
/// update the same box. Returns the exit status.
pub fn run_standalone() -> i32 {
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    let popup = Popup::default();
    let hold: Rc<RefCell<Option<gio::ApplicationHoldGuard>>> = Rc::default();
    {
        let (popup, hold) = (popup.clone(), hold.clone());
        app.connect_startup(move |app| {
            *hold.borrow_mut() = Some(app.hold()); // stay resident to show the popup again quickly
            popup.setup();
        });
    }
    app.connect_command_line(move |_, cl| {
        popup.do_action(&first_arg(cl));
        0
    });
    app.run().into()
}
