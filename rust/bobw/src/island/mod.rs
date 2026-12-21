//! A Dynamic Island for the top bar: a black pill at the top centre of the screen, like the
//! notch apps on a MacBook. It only shows when something is going on:
//!   - music or a video playing (any app that shows its media controls: browsers, Spotify,
//!     VLC...): the cover on the left, moving bars on the right
//!   - a timer you started (counts down on the right; chimes when it is done)
//!   - a meeting from the Calendar widget starting within 10 minutes (Join while it starts)
//!   - the volume and brightness keys (a level bar in the pill instead of the box at the bottom)
//!   - charger plugged in or out, Bluetooth devices, Wi-Fi (instead of a banner)
//! While the top bar is showing, a small empty pill sits in its middle too.
//! Rest the pointer on the pill (or tap it) and it opens: what is playing with its controls
//! and progress, your next meeting with a Join button, and a timer (1, 5, 10 or 25 minutes).
//!
//! Other programs (mac-notify, volume-hud running on their own) reach it over D-Bus through
//! org.gtk.Actions on /local/bobw/Island: "level" (sds: kind, value, icon) and "announce"
//! (ssss: icon, colour, title, body). See `Link`.

mod draw;
mod link;
mod media;
mod meetings;
mod screen;

use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gdk::prelude::*;
use glib::{ControlFlow, Propagation, SourceId};
use gtk::cairo;
use gtk::prelude::*;

use draw::{hex_rgb, mmss, paint_icon, rounded, text, text_width, Align, Rgb, BLACK, DIM, GREEN, GREY, ORANGE, WHITE};
pub use link::Link;
pub(crate) use media::lookup as lookup_value;
use media::Media;
use meetings::{Event, Meetings};
use screen::Screen;

use crate::paths;

pub const APP_ID: &str = "local.bobw.Island";
pub const PATH: &str = "/local/bobw/Island";

const WIN_W: i32 = 480; // the window: room for the opened island and its shadow
const WIN_H: i32 = 240;
const TOP: f64 = 3.0; // gap between the screen's top edge and the pill
const IDLE: (f64, f64) = (126.0, 24.0); // the empty pill while the top bar is showing
const COMPACT: (f64, f64) = (232.0, 26.0); // something live
const OPEN_W: f64 = 440.0;
const HUD_MS: u64 = 1600;
const EVENT_MS: u64 = 3400;
const MEETING_SOON: f64 = 10.0 * 60.0;
const MEETING_JOIN: f64 = 15.0 * 60.0; // Join shows this long before the start
const CHIME: &str = "/usr/share/sounds/freedesktop/stereo/complete.oga";

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Idle,
    Live,
    Hud,
    Event,
    Open,
}

#[derive(Clone)]
enum Action {
    Media(&'static str),
    Join(String),
    StartTimer(f64),
    CancelTimer,
    DismissDone,
}

struct Hud {
    level: f64,
    icon: String,
    until: f64,
}

struct Announcement {
    icon: String,
    rgb: Rgb,
    title: String,
    body: String,
    until: f64,
}

type Geometry = (i32, i32, i32, i32);

struct State {
    cur: [f64; 3], // drawn width, height, corner radius
    target: [f64; 3],
    alpha: f64,
    target_alpha: f64,
    mode: Option<Mode>,
    content: Option<Mode>, // what the pill shows (kept while it shrinks away)
    anim: Option<SourceId>, // the animation's frame timer
    slow: Option<SourceId>, // the slow tick while settled
    last_frame: Instant,
    hud: Option<Hud>,
    event: Option<Announcement>,
    hud_timer: Option<SourceId>,
    expanded: bool,
    hover_timer: Option<SourceId>,
    leave_timer: Option<SourceId>,
    timer_end: Option<f64>, // Unix time when the timer rings
    timer_len: f64,
    timer_done: bool,
    hits: Vec<((f64, f64, f64, f64), Action)>,
    bars_phase: f64,
    mon: Option<Geometry>,
    bar_visible: bool,
    fullscreen: bool,
    pending: Option<SourceId>,
}

pub struct Island {
    alive: Cell<bool>,
    win: gtk::Window,
    st: RefCell<State>,
    media: RefCell<Option<Rc<Media>>>,
    meetings: RefCell<Option<Rc<Meetings>>>,
    screen: RefCell<Option<Rc<Screen>>>,
    me: Weak<Island>,
    on_quit: RefCell<Option<Box<dyn FnOnce()>>>,
}

fn remove(id: &mut Option<SourceId>) {
    if let Some(id) = id.take() {
        id.remove();
    }
}

impl Island {
    pub fn new() -> Rc<Island> {
        let win = gtk::Window::new(gtk::WindowType::Popup);
        win.set_title("mac-island");
        if let Some(vis) = WidgetExt::screen(&win).and_then(|s| s.rgba_visual()) {
            win.set_visual(Some(&vis));
        }
        win.set_app_paintable(true);
        win.set_size_request(WIN_W, WIN_H);
        win.set_keep_above(true);
        win.add_events(
            gdk::EventMask::POINTER_MOTION_MASK | gdk::EventMask::BUTTON_PRESS_MASK
                | gdk::EventMask::BUTTON_RELEASE_MASK | gdk::EventMask::ENTER_NOTIFY_MASK
                | gdk::EventMask::LEAVE_NOTIFY_MASK | gdk::EventMask::SCROLL_MASK
                | gdk::EventMask::TOUCH_MASK,
        );
        let island = Rc::new_cyclic(|me: &Weak<Island>| Island {
            alive: Cell::new(true),
            win: win.clone(),
            st: RefCell::new(State {
                cur: [IDLE.0, IDLE.1, IDLE.1 / 2.0],
                target: [IDLE.0, IDLE.1, IDLE.1 / 2.0],
                alpha: 0.0,
                target_alpha: 0.0,
                mode: None,
                content: None,
                anim: None,
                slow: None,
                last_frame: Instant::now(),
                hud: None,
                event: None,
                hud_timer: None,
                expanded: false,
                hover_timer: None,
                leave_timer: None,
                timer_end: None,
                timer_len: 0.0,
                timer_done: false,
                hits: Vec::new(),
                bars_phase: 0.0,
                mon: None,
                bar_visible: false,
                fullscreen: false,
                pending: None,
            }),
            media: RefCell::new(None),
            meetings: RefCell::new(None),
            screen: RefCell::new(None),
            me: me.clone(),
            on_quit: RefCell::new(None),
        });
        let soon = island.soon_fn();
        *island.media.borrow_mut() = Media::new(Box::new({
            let s = soon.clone();
            move || s()
        }));
        *island.meetings.borrow_mut() = Some(Meetings::new(soon.clone()));
        *island.screen.borrow_mut() = Screen::new(soon.clone());

        let w = island.me.clone();
        win.connect_draw(move |_, cr| {
            if let Some(i) = w.upgrade() {
                i.on_draw(cr);
            }
            Propagation::Stop
        });
        let w = island.me.clone();
        win.connect_enter_notify_event(move |_, ev| {
            if let Some(i) = w.upgrade() {
                i.on_enter(ev);
            }
            Propagation::Proceed
        });
        let w = island.me.clone();
        win.connect_leave_notify_event(move |_, ev| {
            if let Some(i) = w.upgrade() {
                i.on_leave(ev);
            }
            Propagation::Proceed
        });
        let w = island.me.clone();
        win.connect_button_release_event(move |_, ev| match w.upgrade() {
            Some(i) if i.on_click(ev) => Propagation::Stop,
            _ => Propagation::Proceed,
        });
        win.connect_scroll_event(|_, _| Propagation::Stop);
        win.realize();

        if let Some(scr) = gdk::Screen::default() {
            let s = soon.clone();
            scr.connect_monitors_changed(move |_| s());
            let s = soon.clone();
            scr.connect_size_changed(move |_| s());
        }
        // meetings come and go
        let w = island.me.clone();
        glib::timeout_add_seconds_local(20, move || match w.upgrade() {
            Some(i) if i.alive.get() => {
                i.minute_tick();
                ControlFlow::Continue
            }
            _ => ControlFlow::Break,
        });
        // the Calendar widget's file: checked once things have settled after login
        let w = island.me.clone();
        glib::timeout_add_seconds_local_once(30, move || {
            if let Some(m) = w.upgrade().and_then(|i| i.meetings.borrow().clone()) {
                m.check();
            }
        });
        island.soon();
        island
    }

    fn soon_fn(&self) -> Rc<dyn Fn()> {
        let w = self.me.clone();
        Rc::new(move || {
            if let Some(i) = w.upgrade() {
                i.soon()
            }
        })
    }

    fn media(&self) -> Option<Rc<Media>> {
        self.media.borrow().clone()
    }

    fn playing(&self) -> bool {
        self.media().is_some_and(|m| m.playing())
    }

    fn next_meeting(&self, t: f64) -> Option<Event> {
        self.meetings.borrow().as_ref().and_then(|m| m.next(t))
    }

    // -- what is around us ------------------------------------------------

    fn monitors() -> Vec<Geometry> {
        let Some(d) = gdk::Display::default() else { return vec![] };
        (0..d.n_monitors())
            .filter_map(|i| d.monitor(i))
            .map(|m| {
                let g = m.geometry();
                (g.x(), g.y(), g.width(), g.height())
            })
            .collect()
    }

    fn look_around(&self) {
        let mons = Self::monitors();
        let screen = self.screen.borrow().clone();
        let mut bar_mon = None;
        if let Some(s) = &screen {
            for (x, y, ww, hh) in s.docks() {
                for &g in &mons {
                    if ww == g.2 && x == g.0 && (16..=60).contains(&hh) && g.1 <= y && y <= g.1 + 4 {
                        bar_mon = Some(g);
                    }
                }
            }
        }
        let bar_visible = bar_mon.is_some();
        let mon = bar_mon.or_else(|| {
            let (px, py) = gdk::Display::default()
                .and_then(|d| d.default_seat())
                .and_then(|s| s.pointer())
                .map(|p| {
                    let (_, x, y) = p.position();
                    (x, y)
                })
                .unwrap_or((0, 0));
            mons.iter()
                .find(|g| g.0 <= px && px < g.0 + g.2 && g.1 <= py && py < g.1 + g.3)
                .copied()
                .or_else(|| mons.first().copied())
        });
        let mut fullscreen = false;
        if let (Some(s), Some(m)) = (&screen, mon) {
            if let Some((x, y, ww, hh)) = s.fullscreen_active() {
                let (cx, cy) = (x + ww.div_euclid(2), y + hh.div_euclid(2));
                fullscreen = m.0 <= cx && cx < m.0 + m.2 && m.1 <= cy && cy < m.1 + m.3;
            }
        }
        let mut st = self.st.borrow_mut();
        st.bar_visible = bar_visible;
        st.mon = mon;
        st.fullscreen = fullscreen;
    }

    // -- what to show -----------------------------------------------------

    /// (the next meeting, whether it is starting about now)
    fn meeting(&self, t: f64) -> (Option<Event>, bool) {
        match self.next_meeting(t) {
            None => (None, false),
            Some(e) => {
                let live = e.start - MEETING_SOON <= t && t < e.end.min(e.start + 600.0);
                (Some(e), live)
            }
        }
    }

    /// (mode, size) for right now.
    fn decide(&self) -> (Option<Mode>, (f64, f64)) {
        let t = now();
        let (expanded, timer_live, fullscreen, bar_visible) = {
            let st = self.st.borrow();
            if st.hud.as_ref().is_some_and(|h| h.until > t) {
                return (Some(Mode::Hud), ((COMPACT.0 + 60.0).max(290.0), 30.0));
            }
            if let Some(ev) = st.event.as_ref().filter(|e| e.until > t) {
                let w = 58.0 + text_width(&ev.title, 10.0, true).max(text_width(&ev.body, 9.0, false)) + 22.0;
                return (Some(Mode::Event), (w.max(COMPACT.0 + 40.0).min(OPEN_W), 44.0));
            }
            (st.expanded, st.timer_done || st.timer_end.is_some(), st.fullscreen, st.bar_visible)
        };
        if expanded {
            return (Some(Mode::Open), (OPEN_W, self.open_height()));
        }
        let live = timer_live || self.meeting(t).1 || self.playing();
        if live && !fullscreen {
            return (Some(Mode::Live), COMPACT);
        }
        if bar_visible && !fullscreen {
            return (Some(Mode::Idle), IDLE);
        }
        (None, IDLE)
    }

    fn open_height(&self) -> f64 {
        let mut h = 14.0;
        if self.media().and_then(|m| m.info()).is_some() {
            h += 92.0;
        }
        if self.next_meeting(now()).is_some() {
            h += 46.0;
        }
        h += 40.0; // timer row
        h + 10.0
    }

    pub fn soon(&self) {
        let mut st = self.st.borrow_mut();
        if st.pending.is_none() {
            let w = self.me.clone();
            st.pending = Some(glib::idle_add_local(move || {
                if let Some(i) = w.upgrade() {
                    i.st.borrow_mut().pending = None;
                    i.refresh();
                }
                ControlFlow::Break
            }));
        }
    }

    fn refresh(&self) {
        if !self.alive.get() {
            return;
        }
        self.look_around();
        let (mode, size) = self.decide();
        let (show, mon) = {
            let mut st = self.st.borrow_mut();
            if mode.is_some() {
                st.content = mode;
            }
            st.mode = mode;
            st.target = [size.0, size.1, if mode == Some(Mode::Open) { 22.0 } else { size.1 / 2.0 }];
            st.target_alpha = if mode.is_some() { 1.0 } else { 0.0 };
            (mode.is_some(), st.mon)
        };
        if let (true, Some(mon)) = (show, mon) {
            let visible = self.win.is_visible();
            if !visible {
                let mut st = self.st.borrow_mut();
                st.cur = [IDLE.0 * 0.6, IDLE.1 * 0.7, IDLE.1 * 0.35];
                st.alpha = 0.0;
            }
            self.win.move_(mon.0 + (mon.2 - WIN_W).div_euclid(2), mon.1);
            if !visible {
                self.win.show();
                self.shape();
            }
        }
        self.start_anim();
    }

    fn start_anim(&self) {
        let mut st = self.st.borrow_mut();
        remove(&mut st.slow); // a slow tick waits: animate now instead
        if st.anim.is_none() {
            st.last_frame = Instant::now();
            let w = self.me.clone();
            st.anim = Some(glib::timeout_add_local(Duration::from_millis(16), move || match w.upgrade() {
                Some(i) => i.frame(),
                None => ControlFlow::Break,
            }));
        }
    }

    /// Something moving: the bars while music plays, a running timer, the open view.
    fn needs_ticks(&self) -> bool {
        let (mode, content, timer) = {
            let st = self.st.borrow();
            (st.mode, st.content, st.timer_end.is_some())
        };
        self.win.is_visible()
            && mode.is_some()
            && (matches!(content, Some(Mode::Open) | Some(Mode::Hud)) || timer
                || (content == Some(Mode::Live) && self.playing()))
    }

    fn frame(&self) -> ControlFlow {
        let (moving, hide) = {
            let mut st = self.st.borrow_mut();
            let n = Instant::now();
            let dt = n.duration_since(st.last_frame).as_secs_f64().min(0.05);
            st.last_frame = n;
            let k = 1.0 - (-dt * 16.0).exp(); // quick spring-like ease
            let mut moving = false;
            for i in 0..3 {
                let d = st.target[i] - st.cur[i];
                if d.abs() > 0.3 {
                    st.cur[i] += d * k;
                    moving = true;
                } else {
                    st.cur[i] = st.target[i];
                }
            }
            let da = st.target_alpha - st.alpha;
            if da.abs() > 0.02 {
                st.alpha += da * (k * 1.4).min(1.0);
                moving = true;
            } else {
                st.alpha = st.target_alpha;
            }
            st.bars_phase += dt;
            let hide = st.alpha == 0.0 && st.mode.is_none();
            if hide {
                st.content = None;
            }
            (moving, hide)
        };
        if hide {
            self.win.hide();
        } else {
            self.shape();
            self.win.queue_draw();
        }
        if moving {
            return ControlFlow::Continue;
        }
        // settled: keep a slow tick only while something moves on its own
        self.st.borrow_mut().anim = None;
        if self.needs_ticks() {
            let (content, timer) = {
                let st = self.st.borrow();
                (st.content, st.timer_end.is_some())
            };
            let mut fps = if content == Some(Mode::Live) && self.playing() && !timer { 12 } else { 2 };
            if matches!(content, Some(Mode::Open) | Some(Mode::Hud)) {
                fps = 4;
            }
            let w = self.me.clone();
            self.st.borrow_mut().slow = Some(glib::timeout_add_local_once(
                Duration::from_millis(1000 / fps),
                move || {
                    if let Some(i) = w.upgrade() {
                        i.st.borrow_mut().slow = None;
                        i.slow_tick();
                    }
                },
            ));
        }
        ControlFlow::Break
    }

    fn slow_tick(&self) {
        if self.st.borrow().timer_end.is_some_and(|e| now() >= e) {
            self.ring();
        }
        {
            let mut st = self.st.borrow_mut();
            st.last_frame = Instant::now();
            st.bars_phase += 1.0 / 12.0;
        }
        let (mode, size) = self.decide();
        let (cur_mode, target_h) = {
            let st = self.st.borrow();
            (st.mode, st.target[1])
        };
        if mode != cur_mode || (mode == Some(Mode::Open) && size.1 != target_h) {
            self.refresh();
            return;
        }
        self.win.queue_draw();
        if self.needs_ticks() {
            self.start_anim();
        }
    }

    fn minute_tick(&self) {
        if self.st.borrow().timer_end.is_some_and(|e| now() >= e) {
            self.ring();
        }
        if let Some(m) = self.meetings.borrow().clone() {
            m.check();
        }
        self.soon();
    }

    fn pill_rect(&self) -> (f64, f64, f64, f64, f64) {
        let [w, h, r] = self.st.borrow().cur;
        ((WIN_W as f64 - w) / 2.0, TOP, w, h, r)
    }

    fn shape(&self) {
        let (x, y, w, h, _) = self.pill_rect();
        let reg = cairo::Region::create_rectangle(&cairo::RectangleInt::new(
            x as i32, y as i32, w.ceil() as i32, h.ceil() as i32,
        ));
        if let Some(gw) = self.win.window() {
            gw.input_shape_combine_region(&reg, 0, 0);
        }
    }

    // -- drawing ----------------------------------------------------------

    fn on_draw(&self, cr: &cairo::Context) {
        cr.set_operator(cairo::Operator::Source);
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = cr.paint();
        cr.set_operator(cairo::Operator::Over);
        let (alpha, target, content) = {
            let st = self.st.borrow();
            (st.alpha, st.target, st.content)
        };
        if alpha <= 0.01 {
            return;
        }
        let (x, y, w, h, r) = self.pill_rect();
        // soft shadow under the opened island
        if h > 40.0 {
            for (i, a) in [(6.0, 0.05), (3.0, 0.08)] {
                rounded(cr, x - i, y, w + 2.0 * i, h + i * 1.6, r + i);
                cr.set_source_rgba(0.0, 0.0, 0.0, a * alpha);
                let _ = cr.fill();
            }
        }
        rounded(cr, x, y, w, h, r);
        cr.set_source_rgba(0.0, 0.0, 0.0, alpha);
        let _ = cr.fill();
        // the content fades in once the pill has (nearly) its new size
        let (tw, th) = (target[0], target[1]);
        let off = ((tw - w).abs() / tw.max(1.0)).max((th - h).abs() / th.max(1.0));
        let a = alpha * (1.0 - off * 4.0).max(0.0);
        self.st.borrow_mut().hits.clear();
        let Some(content) = content else { return };
        if a <= 0.02 {
            return;
        }
        let _ = cr.save();
        rounded(cr, x, y, w, h, r);
        cr.clip();
        match content {
            Mode::Idle => {}
            Mode::Live => self.draw_live(cr, x, y, w, h, a),
            Mode::Hud => self.draw_hud(cr, x, y, w, h, a),
            Mode::Event => self.draw_event(cr, x, y, w, h, a),
            Mode::Open => self.draw_open(cr, x, y, w, h, a),
        }
        let _ = cr.restore();
    }

    /// Four little bars bouncing to the music.
    fn bars(&self, cr: &cairo::Context, x: f64, y: f64, h: f64, a: f64, rgb: Rgb) {
        let playing = self.playing();
        let phase = self.st.borrow().bars_phase;
        for i in 0..4 {
            let fi = i as f64;
            let v = if playing { 0.35 + 0.65 * (phase * (5.2 + fi * 1.7) + fi * 1.3).sin().abs() } else { 0.3 };
            let bh = (h * v).max(3.0);
            rounded(cr, x + fi * 4.5, y + (h - bh) / 2.0, 2.6, bh, 1.3);
            cr.set_source_rgba(rgb.0, rgb.1, rgb.2, a);
            let _ = cr.fill();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn art(&self, cr: &cairo::Context, art: Option<&gdk::gdk_pixbuf::Pixbuf>, x: f64, y: f64, size: f64, radius: f64, a: f64) {
        if let Some(pb) = art {
            let _ = cr.save();
            rounded(cr, x, y, size, size, radius);
            cr.clip();
            cr.translate(x, y);
            cr.scale(size / pb.width() as f64, size / pb.height() as f64);
            cr.set_source_pixbuf(pb, 0.0, 0.0);
            let _ = cr.paint_with_alpha(a);
            let _ = cr.restore();
        } else {
            rounded(cr, x, y, size, size, radius);
            cr.set_source_rgba(0.22, 0.22, 0.24, a);
            let _ = cr.fill();
            let s = (size * 0.6) as i32;
            paint_icon(cr, "audio-x-generic-symbolic", x + (size - s as f64) / 2.0, y + (size - s as f64) / 2.0, s, WHITE, a);
        }
    }

    fn draw_live(&self, cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, a: f64) {
        let t = now();
        let (e, meeting_live) = self.meeting(t);
        let (l, r, cy) = (x + 9.0, x + w - 11.0, y + h / 2.0);
        let (timer_done, timer_end) = {
            let st = self.st.borrow();
            (st.timer_done, st.timer_end)
        };
        if timer_done {
            paint_icon(cr, "alarm-symbolic", l, cy - 8.0, 16, ORANGE, a);
            text(cr, "Timer done", r, cy - 8.0, 10.0, true, ORANGE, a, None, Align::Right);
        } else if let (true, Some(e)) = (meeting_live, &e) {
            paint_icon(cr, "x-office-calendar-symbolic", l, cy - 8.0, 16, hex_rgb(&e.color), a);
            if t >= e.start {
                let label = if e.link.is_empty() { "Now" } else { "Join" };
                text(cr, label, r, cy - 8.0, 10.0, true, GREEN, a, None, Align::Right);
            } else {
                let mins = ((e.start - t) / 60.0).ceil() as i64;
                text(cr, &format!("in {mins} min"), r, cy - 8.0, 10.0, true, WHITE, a, None, Align::Right);
            }
        } else if let Some(end) = timer_end {
            paint_icon(cr, "alarm-symbolic", l, cy - 8.0, 16, ORANGE, a);
            text(cr, &mmss(end - now() + 0.99), r, cy - 8.0, 10.5, true, ORANGE, a, None, Align::Right);
        } else {
            let art = self.media().and_then(|m| m.info()).and_then(|i| i.art);
            self.art(cr, art.as_ref(), l - 2.0, cy - 9.0, 18.0, 5.0, a);
            self.bars(cr, r - 15.0, cy - 7.0, 14.0, a, GREEN);
        }
    }

    fn draw_hud(&self, cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, a: f64) {
        let (level, icon) = {
            let st = self.st.borrow();
            let Some(hud) = &st.hud else { return };
            (hud.level, hud.icon.clone())
        };
        let cy = y + h / 2.0;
        paint_icon(cr, &icon, x + 14.0, cy - 8.0, 16, WHITE, a);
        let (bx, bw) = (x + 42.0, w - 42.0 - 52.0);
        rounded(cr, bx, cy - 3.0, bw, 6.0, 3.0);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.22 * a);
        let _ = cr.fill();
        let lvl = level.clamp(0.0, 100.0) / 100.0;
        if lvl > 0.0 {
            rounded(cr, bx, cy - 3.0, (bw * lvl).max(6.0), 6.0, 3.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, a);
            let _ = cr.fill();
        }
        text(cr, &format!("{}", level.round_ties_even() as i64), x + w - 16.0, cy - 8.0, 10.0, true, DIM, a, None, Align::Right);
    }

    fn draw_event(&self, cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, a: f64) {
        let st = self.st.borrow();
        let Some(ev) = &st.event else { return };
        let cy = y + h / 2.0;
        cr.arc(x + 25.0, cy, 14.0, 0.0, 2.0 * PI);
        cr.set_source_rgba(ev.rgb.0, ev.rgb.1, ev.rgb.2, a);
        let _ = cr.fill();
        paint_icon(cr, &ev.icon, x + 17.0, cy - 8.0, 16, WHITE, a);
        text(cr, &ev.title, x + 48.0, cy - 15.0, 10.0, true, WHITE, a, Some(w - 48.0 - 18.0), Align::Left);
        text(cr, &ev.body, x + 48.0, cy + 1.0, 9.0, false, DIM, a, Some(w - 48.0 - 18.0), Align::Left);
    }

    #[allow(clippy::too_many_arguments)]
    fn button(&self, cr: &cairo::Context, label: &str, x: f64, y: f64, w: f64, h: f64, bg: Rgb, fg: Rgb, a: f64, action: Action) {
        rounded(cr, x, y, w, h, h / 2.0);
        cr.set_source_rgba(bg.0, bg.1, bg.2, a);
        let _ = cr.fill();
        text(cr, label, x + w / 2.0, y + (h - 15.0) / 2.0, 9.5, true, fg, a, None, Align::Center);
        self.st.borrow_mut().hits.push(((x, y, w, h), action));
    }

    #[allow(clippy::too_many_arguments)]
    fn icon_button(&self, cr: &cairo::Context, name: &str, cx: f64, cy: f64, size: i32, a: f64, action: Action, enabled: bool) {
        let s = size as f64;
        paint_icon(cr, name, cx - s / 2.0, cy - s / 2.0, size, WHITE, a * if enabled { 1.0 } else { 0.35 });
        if enabled {
            self.st.borrow_mut().hits.push(((cx - s / 2.0 - 6.0, cy - s / 2.0 - 6.0, s + 12.0, s + 12.0), action));
        }
    }

    fn draw_open(&self, cr: &cairo::Context, x: f64, y: f64, w: f64, _h: f64, a: f64) {
        let mut cy = y + 14.0;
        let (l, r) = (x + 18.0, x + w - 18.0);
        let t = now();
        if let Some(info) = self.media().and_then(|m| m.info()) {
            self.art(cr, info.art.as_ref(), l, cy, 58.0, 12.0, a);
            let tx = l + 70.0;
            text(cr, &info.title, tx, cy + 4.0, 11.0, true, WHITE, a, Some(r - tx - 130.0), Align::Left);
            let sub = if info.artist.is_empty() { capitalize(&info.app) } else { info.artist.clone() };
            text(cr, &sub, tx, cy + 24.0, 9.5, false, DIM, a, Some(r - tx - 130.0), Align::Left);
            self.bars(cr, tx + 1.0, cy + 44.0, 10.0, a * 0.9, GREEN);
            let bcy = cy + 22.0;
            self.icon_button(cr, "media-skip-backward-symbolic", r - 104.0, bcy, 20, a,
                Action::Media("Previous"), info.can.contains("CanGoPrevious"));
            let pp = if info.playing { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" };
            self.icon_button(cr, pp, r - 60.0, bcy, 26, a, Action::Media("PlayPause"), true);
            self.icon_button(cr, "media-skip-forward-symbolic", r - 16.0, bcy, 20, a,
                Action::Media("Next"), info.can.contains("CanGoNext"));
            let py = cy + 68.0;
            if info.length != 0.0 {
                text(cr, &mmss(info.pos), l, py - 6.0, 8.5, false, DIM, a, None, Align::Left);
                text(cr, &format!("-{}", mmss(info.length - info.pos)), r, py - 6.0, 8.5, false, DIM, a, None, Align::Right);
                let (bx, bw) = (l + 40.0, r - l - 84.0);
                rounded(cr, bx, py + 1.0, bw, 4.0, 2.0);
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.2 * a);
                let _ = cr.fill();
                rounded(cr, bx, py + 1.0, (bw * info.pos / info.length).max(4.0), 4.0, 2.0);
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.85 * a);
                let _ = cr.fill();
            }
            cy += 92.0;
        }
        if let Some(e) = self.next_meeting(t) {
            rounded(cr, l, cy + 2.0, 4.0, 32.0, 2.0);
            let c = hex_rgb(&e.color);
            cr.set_source_rgba(c.0, c.1, c.2, a);
            let _ = cr.fill();
            text(cr, &e.title, l + 14.0, cy + 1.0, 10.5, true, WHITE, a, Some(r - l - 110.0), Align::Left);
            let when = if e.start <= t {
                format!("Now · until {}", draw::local_time(e.end, "%-I:%M %p"))
            } else {
                let mins = ((e.start - t) / 60.0).ceil() as i64;
                let rel = if mins < 60 {
                    format!("in {mins} min")
                } else if mins % 60 != 0 {
                    format!("in {} h {} min", mins / 60, mins % 60)
                } else {
                    format!("in {} h", mins / 60)
                };
                format!("{} – {} · {}", draw::local_time(e.start, "%-I:%M"), draw::local_time(e.end, "%-I:%M %p"), rel)
            };
            text(cr, &when, l + 14.0, cy + 19.0, 9.0, false, DIM, a, Some(r - l - 110.0), Align::Left);
            if !e.link.is_empty() && e.start - MEETING_JOIN <= t && t < e.end {
                self.button(cr, "Join", r - 64.0, cy + 5.0, 64.0, 26.0, GREEN, WHITE, a, Action::Join(e.link.clone()));
            }
            cy += 46.0;
        }
        // timer
        paint_icon(cr, "alarm-symbolic", l, cy + 8.0, 16, ORANGE, a);
        let (timer_end, timer_len, timer_done) = {
            let st = self.st.borrow();
            (st.timer_end, st.timer_len, st.timer_done)
        };
        if let Some(end) = timer_end {
            let left = end - now();
            text(cr, &mmss(left + 0.99), l + 26.0, cy + 4.0, 13.0, true, ORANGE, a, None, Align::Left);
            let bx = l + 26.0 + 70.0;
            let bw = r - 90.0 - bx;
            rounded(cr, bx, cy + 14.0, bw, 4.0, 2.0);
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.18 * a);
            let _ = cr.fill();
            let frac = (left / timer_len.max(1.0)).clamp(0.0, 1.0);
            rounded(cr, bx, cy + 14.0, (bw * frac).max(4.0), 4.0, 2.0);
            cr.set_source_rgba(ORANGE.0, ORANGE.1, ORANGE.2, a);
            let _ = cr.fill();
            self.button(cr, "Cancel", r - 74.0, cy + 3.0, 74.0, 26.0, GREY, WHITE, a, Action::CancelTimer);
        } else if timer_done {
            text(cr, "Timer done", l + 26.0, cy + 6.0, 11.0, true, ORANGE, a, None, Align::Left);
            self.button(cr, "OK", r - 60.0, cy + 3.0, 60.0, 26.0, ORANGE, BLACK, a, Action::DismissDone);
        } else {
            text(cr, "Timer", l + 26.0, cy + 6.0, 11.0, true, WHITE, a, None, Align::Left);
            let mut bx = r;
            for mins in [25, 10, 5, 1] {
                let lab = format!("{mins} min");
                let bw = text_width(&lab, 9.5, true) + 22.0;
                bx -= bw;
                self.button(cr, &lab, bx, cy + 3.0, bw, 26.0, GREY, WHITE, a, Action::StartTimer(mins as f64 * 60.0));
                bx -= 8.0;
            }
        }
    }

    // -- pointer and touch ------------------------------------------------

    fn inside(&self, ex: f64, ey: f64) -> bool {
        let (x, y, w, h, _) = self.pill_rect();
        x <= ex && ex <= x + w && y <= ey && ey <= y + h
    }

    fn is_touch(ev: &gdk::Event) -> bool {
        ev.source_device().is_some_and(|d| d.source() == gdk::InputSource::Touchscreen)
    }

    fn on_enter(&self, ev: &gdk::EventCrossing) {
        let mut st = self.st.borrow_mut();
        remove(&mut st.leave_timer);
        if matches!(st.mode, Some(Mode::Idle) | Some(Mode::Live)) && st.hover_timer.is_none() && !Self::is_touch(ev) {
            let w = self.me.clone();
            st.hover_timer = Some(glib::timeout_add_local_once(Duration::from_millis(220), move || {
                if let Some(i) = w.upgrade() {
                    i.st.borrow_mut().hover_timer = None;
                    i.set_expanded(true);
                }
            }));
        }
    }

    fn on_leave(&self, ev: &gdk::EventCrossing) {
        if ev.detail() == gdk::NotifyType::Inferior {
            return;
        }
        let mut st = self.st.borrow_mut();
        remove(&mut st.hover_timer);
        if st.expanded && st.leave_timer.is_none() {
            let w = self.me.clone();
            st.leave_timer = Some(glib::timeout_add_local_once(Duration::from_millis(450), move || {
                if let Some(i) = w.upgrade() {
                    i.st.borrow_mut().leave_timer = None;
                    i.set_expanded(false);
                }
            }));
        }
    }

    fn set_expanded(&self, on: bool) {
        let was = self.st.borrow().expanded;
        if on && !was {
            if let Some(m) = self.media() {
                m.read_position();
            }
        }
        self.st.borrow_mut().expanded = on;
        self.soon();
    }

    fn on_click(&self, ev: &gdk::EventButton) -> bool {
        if ev.button() != 1 {
            return false;
        }
        let (ex, ey) = ev.position();
        let content = self.st.borrow().content;
        if content == Some(Mode::Open) {
            let hit = self.st.borrow().hits.iter()
                .find(|((x, y, w, h), _)| *x <= ex && ex <= x + w && *y <= ey && ey <= y + h)
                .map(|(_, a)| a.clone());
            if let Some(action) = hit {
                self.act(action);
                self.soon();
                return true;
            }
            if !self.inside(ex, ey) || Self::is_touch(ev) {
                self.set_expanded(false); // a tap on an empty spot closes it again
            }
            return true;
        }
        if content == Some(Mode::Event) {
            self.st.borrow_mut().event = None;
            self.soon();
            return true;
        }
        if self.st.borrow().timer_done {
            self.dismiss_done();
            return true;
        }
        remove(&mut self.st.borrow_mut().hover_timer);
        self.set_expanded(true);
        true
    }

    fn act(&self, action: Action) {
        match action {
            Action::Media(m) => {
                if let Some(media) = self.media() {
                    media.command(m)
                }
            }
            Action::Join(url) => self.join(&url),
            Action::StartTimer(s) => self.start_timer(s),
            Action::CancelTimer => self.cancel_timer(),
            Action::DismissDone => self.dismiss_done(),
        }
    }

    fn join(&self, url: &str) {
        self.set_expanded(false);
        if gio::AppInfo::launch_default_for_uri(url, gio::AppLaunchContext::NONE).is_err() {
            let _ = std::process::Command::new("xdg-open").arg(url).spawn();
        }
    }

    // -- the timer --------------------------------------------------------

    pub fn start_timer(&self, seconds: f64) {
        {
            let mut st = self.st.borrow_mut();
            st.timer_len = seconds;
            st.timer_end = Some(now() + seconds);
            st.timer_done = false;
        }
        self.soon();
    }

    pub fn cancel_timer(&self) {
        self.st.borrow_mut().timer_end = None;
        self.soon();
    }

    fn dismiss_done(&self) {
        self.st.borrow_mut().timer_done = false;
        self.soon();
    }

    fn ring(&self) {
        {
            let mut st = self.st.borrow_mut();
            st.timer_end = None;
            st.timer_done = true;
        }
        let _ = std::process::Command::new("paplay").arg(CHIME).stderr(std::process::Stdio::null()).spawn();
        self.soon();
        let w = self.me.clone();
        glib::timeout_add_seconds_local_once(60, move || {
            if let Some(i) = w.upgrade() {
                if i.st.borrow().timer_done {
                    i.dismiss_done();
                }
            }
        });
    }

    // -- what the volume popup and the notifications hand over ------------

    /// The volume or brightness keys: shown in the pill. True when shown here.
    pub fn level(&self, kind: &str, value: f64, icon_name: Option<&str>) -> bool {
        if !self.alive.get() {
            return false;
        }
        let icon = match icon_name.filter(|s| !s.is_empty()) {
            Some(n) => n.to_string(),
            None if kind == "brightness" => "display-brightness-symbolic".into(),
            None => if value <= 0.0 {
                "audio-volume-muted-symbolic"
            } else if value > 66.0 {
                "audio-volume-high-symbolic"
            } else if value > 33.0 {
                "audio-volume-medium-symbolic"
            } else {
                "audio-volume-low-symbolic"
            }
            .into(),
        };
        self.st.borrow_mut().hud = Some(Hud { level: value, icon, until: now() + HUD_MS as f64 / 1000.0 });
        self.timeout_refresh(HUD_MS);
        self.soon();
        true
    }

    /// Charger, Bluetooth, Wi-Fi: a short message in the pill instead of a banner.
    pub fn announce(&self, icon_name: &str, colour: &str, title: &str, body: &str) -> bool {
        if !self.alive.get() {
            return false;
        }
        self.st.borrow_mut().event = Some(Announcement {
            icon: icon_name.into(),
            rgb: hex_rgb(colour),
            title: title.into(),
            body: body.into(),
            until: now() + EVENT_MS as f64 / 1000.0,
        });
        self.timeout_refresh(EVENT_MS);
        self.soon();
        true
    }

    fn timeout_refresh(&self, ms: u64) {
        let mut st = self.st.borrow_mut();
        remove(&mut st.hud_timer);
        let w = self.me.clone();
        st.hud_timer = Some(glib::timeout_add_local_once(Duration::from_millis(ms + 20), move || {
            if let Some(i) = w.upgrade() {
                i.st.borrow_mut().hud_timer = None;
                i.soon();
            }
        }));
    }

    // -- command line -----------------------------------------------------

    /// mac-island [--timer MINUTES | --cancel-timer | --quit]
    pub fn command_line(&self, cl: &gio::ApplicationCommandLine) -> i32 {
        let args: Vec<String> = cl.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
        if args.iter().any(|a| a == "--quit") {
            self.quit();
        } else if let Some(i) = args.iter().position(|a| a == "--timer") {
            match args.get(i + 1).and_then(|m| m.trim().parse::<f64>().ok()).filter(|m| m.is_finite()) {
                Some(m) => self.start_timer(((m * 60.0) as i64).max(1) as f64),
                None => {
                    printerr(cl, "mac-island: --timer needs minutes, e.g. --timer 5\n");
                    return 1;
                }
            }
        } else if args.iter().any(|a| a == "--cancel-timer") {
            self.cancel_timer();
        }
        0
    }

    fn quit(&self) {
        self.alive.set(false);
        unsafe { self.win.destroy() };
        if let Some(f) = self.on_quit.borrow_mut().take() {
            f();
        }
    }
}

/// Print on the stderr of the program that sent the command line.
fn printerr(cl: &gio::ApplicationCommandLine, msg: &str) {
    use glib::translate::ToGlibPtr;
    let Ok(msg) = std::ffi::CString::new(msg) else { return };
    unsafe {
        gio::ffi::g_application_command_line_printerr(cl.to_glib_none().0, c"%s".as_ptr(), msg.as_ptr());
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
        None => String::new(),
    }
}

/// The D-Bus actions "level" and "announce" (see the top of this file).
fn add_actions(app: &impl IsA<gio::ActionMap>, island: Rc<RefCell<Option<Rc<Island>>>>) {
    let level = gio::SimpleAction::new("level", Some(glib::VariantTy::new("(sds)").unwrap()));
    let i = island.clone();
    level.connect_activate(move |_, v| {
        let Some((kind, value, name)) = v.and_then(|v| v.get::<(String, f64, String)>()) else { return };
        if let Some(i) = i.borrow().as_ref() {
            i.level(&kind, value, Some(&name));
        }
    });
    let announce = gio::SimpleAction::new("announce", Some(glib::VariantTy::new("(ssss)").unwrap()));
    announce.connect_activate(move |_, v| {
        let Some((icon, colour, title, body)) = v.and_then(|v| v.get::<(String, String, String, String)>()) else { return };
        if let Some(i) = island.borrow().as_ref() {
            i.announce(&icon, &colour, &title, &body);
        }
    });
    app.add_action(&level);
    app.add_action(&announce);
}

/// Switched on: ~/.config/autostart/mac-island.desktop is there with no `Hidden=true` line.
pub fn enabled() -> bool {
    let path = paths::home().join(".config/autostart/mac-island.desktop");
    let Ok(text) = std::fs::read_to_string(path) else { return false };
    !text.lines().any(|l| {
        let l = l.to_lowercase();
        let Some(rest) = l.strip_prefix("hidden") else { return false };
        let Some(rest) = rest.trim_start().strip_prefix('=') else { return false };
        rest.trim_start().starts_with("true")
    })
}

/// Hosted in another program (cc-tray). None when it is switched off or a separate
/// mac-island already runs.
pub struct Hosted {
    pub app: gio::Application,
    pub island: Rc<Island>,
}

pub fn host() -> Option<Hosted> {
    if !enabled() {
        return None;
    }
    let app = gio::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    let holder: Rc<RefCell<Option<Rc<Island>>>> = Rc::default();
    let h = holder.clone();
    app.connect_command_line(move |_, cl| match h.borrow().clone() {
        Some(i) => i.command_line(cl),
        None => 0,
    });
    add_actions(&app, holder.clone());
    if let Err(e) = app.register(gio::Cancellable::NONE) {
        crate::warn!("could not host the island: {e}");
        return None;
    }
    if app.is_remote() {
        return None;
    }
    let guard = app.hold();
    let island = Island::new();
    *island.on_quit.borrow_mut() = Some(Box::new(move || drop(guard)));
    *holder.borrow_mut() = Some(island.clone());
    Some(Hosted { app, island })
}

/// On its own (`mac-island [--timer MINUTES | --cancel-timer | --quit]`). Returns the exit status.
pub fn run_standalone() -> i32 {
    glib::set_prgname(Some("mac-island"));
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    let holder: Rc<RefCell<Option<Rc<Island>>>> = Rc::default();
    add_actions(&app, holder.clone());
    let h = holder.clone();
    app.connect_startup(move |app| {
        let guard = app.hold();
        let island = Island::new();
        let a = app.clone();
        *island.on_quit.borrow_mut() = Some(Box::new(move || {
            drop(guard);
            a.quit();
        }));
        *h.borrow_mut() = Some(island);
    });
    app.connect_command_line(move |_, cl| match holder.borrow().clone() {
        Some(i) => i.command_line(cl),
        None => 0,
    });
    app.run().into()
}
