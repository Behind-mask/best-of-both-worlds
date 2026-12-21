//! Deciding what a touch is: pure logic, no X. Fed touches, it calls `Out::own` / `Out::give`
//! to keep or hand back touches, and the other `Out` calls for actions. The same decisions,
//! in the same order, as the Python touch-gestures' Recognizer (checked by feeding both the
//! same touches: see the tests).

/// A finger moving less than this is "still" (screen pixels; this screen: about 6.4 per mm).
pub const SLOP: f64 = 16.0;
/// ...with two fingers down (they wobble while the third comes)
pub const SLOP_TWO: f64 = 24.0;
/// Press and hold this long: right-click.
pub const HOLD: f64 = 0.6;
/// The ring starts filling after this.
pub const RING_AFTER: f64 = 0.18;
/// Two fingers and no third this long: it's the app's (pinch, scroll).
pub const TWO_WAIT: f64 = 0.22;
/// A touch starting this close to the screen edge may be an edge swipe...
pub const EDGE: f64 = 30.0;
/// ...once it has come this far in...
pub const EDGE_SWIPE: f64 = 45.0;
/// ...within this time.
pub const EDGE_TIME: f64 = 0.5;
/// Right edge: lifted at least this far in goes Back.
pub const BACK: f64 = 80.0;
/// Bottom edge: up this share of the screen height opens Task View.
pub const TASK_VIEW_UP: f64 = 0.33;
/// Top edge: a swipe starting right of this share opens Control Center.
pub const CONTROL_TOP: f64 = 0.75;
/// A second tap within this time...
pub const DOUBLE_TAP: f64 = 0.35;
/// ...and this distance of the last one is a double tap.
pub const DOUBLE_NEAR: f64 = 90.0;
/// 3/4 finger swipes: sideways travel before it counts...
pub const SIDE: f64 = 70.0;
/// ...up or down...
pub const UPDOWN: f64 = 90.0;
/// ...further sideways travel per app in the switcher.
pub const STEP: f64 = 120.0;
/// On the touch keyboard: a finger sliding this far from a letter swipe-types...
pub const SWIPE_TYPE: f64 = 40.0;
/// ...still after this long: a held key, Onboard's (accents, key repeat).
pub const KEY_WAIT: f64 = 0.3;

/// (x, y, width, height) of the monitor a touch session started on.
pub type Rect = (i32, i32, i32, i32);

/// Python's sum() of floats (3.12 and later): Neumaier's compensated sum, so the
/// results are the same to the last bit.
pub fn pysum<I: IntoIterator<Item = f64>>(items: I) -> f64 {
    let (mut s, mut c) = (0.0f64, 0.0f64);
    for x in items {
        let t = s + x;
        if s.abs() >= x.abs() {
            c += (s - t) + x;
        } else {
            c += (x - t) + s;
        }
        s = t;
    }
    if c != 0.0 && c.is_finite() {
        s += c;
    }
    s
}

pub trait Out {
    fn own(&mut self, ids: &[u32]);
    fn give(&mut self, ids: &[u32]);
    /// The press-and-hold ring at (x, y) filled this far, or None to hide it.
    fn ring(&mut self, at: Option<(f64, f64, f64)>);
    fn right_click(&mut self, x: f64, y: f64);
    /// Whether a touch starts on the touch keyboard: "letter", "key" (any other key) or None.
    fn keyboard(&mut self, x: f64, y: f64) -> Option<&'static str>;
    /// In a video player: "back" / "forward" for a double tap here, else None.
    fn seek_side(&mut self, x: f64, y: f64) -> Option<&'static str>;
    fn seek(&mut self, way: &str, x: f64, y: f64);
    /// The arrow following a Back swipe (y None: take it away).
    fn back_arrow(&mut self, y: Option<f64>, inward: f64, edge: &str, screen: Rect);
    fn tablet(&mut self) -> bool;
    fn swipe(&mut self, way: &str, fingers: usize);
    fn step(&mut self, way: i32);
    fn done(&mut self);
    fn edge(&mut self, action: &str, x: f64, y: f64, screen: Rect);
    fn type_start(&mut self, x: f64, y: f64);
    fn type_point(&mut self, x: f64, y: f64);
    fn type_end(&mut self);
    /// A line for the log.
    fn note(&mut self, msg: &str);
}

#[derive(Clone, Debug)]
pub struct Touch {
    pub x0: f64,
    pub y0: f64,
    pub x: f64,
    pub y: f64,
    pub t0: f64,
    pub seen: f64,
    pub decided: bool,
}

impl Touch {
    fn new(x: f64, y: f64, now: f64) -> Touch {
        Touch { x0: x, y0: y, x, y, t0: now, seen: now, decided: false }
    }
    pub fn moved(&self) -> f64 {
        (self.x - self.x0).hypot(self.y - self.y0)
    }
}

pub struct Recognizer<O: Out> {
    pub out: O,
    /// Like a Python dict: in the order the fingers came.
    pub touches: Vec<(u32, Touch)>,
    /// (x, y, time) of the last tap, for double taps.
    last_tap: Option<(f64, f64, f64)>,
    /// None: deciding; pass, gesture, hold, edge, type, seek: decided.
    pub mode: Option<&'static str>,
    /// Most fingers down at once in this touch session.
    fingers: usize,
    edge: Option<&'static str>,
    pub screen: Option<Rect>,
    t2: Option<f64>,
    fired: Option<&'static str>,
    /// "letter" / "key": this session started on the touch keyboard.
    kbd: Option<&'static str>,
    /// "forward" / "back": a double tap here skips in a video player.
    seek: Option<&'static str>,
    mark: f64,
    /// --log: also note the touches given back.
    logging: bool,
}

impl<O: Out> Recognizer<O> {
    pub fn new(out: O, logging: bool) -> Self {
        let mut r = Recognizer {
            out,
            touches: Vec::new(),
            last_tap: None,
            mode: None,
            fingers: 0,
            edge: None,
            screen: None,
            t2: None,
            fired: None,
            kbd: None,
            seek: None,
            mark: 0.0,
            logging,
        };
        r.reset();
        r
    }

    pub fn reset(&mut self) {
        self.mode = None;
        self.fingers = 0;
        self.edge = None;
        self.screen = None;
        self.t2 = None;
        self.fired = None;
        self.kbd = None;
        self.seek = None;
        self.mark = 0.0;
    }

    fn get(&self, tid: u32) -> Option<usize> {
        self.touches.iter().position(|(i, _)| *i == tid)
    }

    fn scr(&self) -> Rect {
        self.screen.unwrap_or((0, 0, 1 << 15, 1 << 15))
    }

    // -- helpers
    pub fn decide(&mut self, mode: &'static str) {
        self.mode = Some(mode);
        let mut ids = Vec::new();
        for (i, t) in self.touches.iter_mut() {
            if !t.decided {
                t.decided = true;
                ids.push(*i);
            }
        }
        if !ids.is_empty() {
            if mode == "pass" {
                self.out.give(&ids);
            } else {
                self.out.own(&ids);
            }
        }
        self.out.ring(None);
    }

    fn edge_of(&self, x: f64, y: f64) -> Option<&'static str> {
        let (sx, sy, sw, sh) = self.scr();
        let (sx, sy, sw, sh) = (sx as f64, sy as f64, sw as f64, sh as f64);
        if x - sx < EDGE {
            Some("left")
        } else if sx + sw - 1.0 - x < EDGE {
            Some("right")
        } else if y - sy < EDGE {
            Some("top")
        } else if sy + sh - 1.0 - y < EDGE {
            Some("bottom")
        } else {
            None
        }
    }

    /// (distance moved away from the edge, distance moved along it)
    fn inward(&self, t: &Touch) -> (f64, f64) {
        let (dx, dy) = (t.x - t.x0, t.y - t.y0);
        match self.edge {
            Some("left") => (dx, dy),
            Some("right") => (-dx, dy),
            Some("top") => (dy, dx),
            _ => (-dy, dx),
        }
    }

    fn mean_move(&self) -> (f64, f64) {
        let n = self.touches.len() as f64;
        (
            pysum(self.touches.iter().map(|(_, t)| t.x - t.x0)) / n,
            pysum(self.touches.iter().map(|(_, t)| t.y - t.y0)) / n,
        )
    }

    // -- events
    pub fn begin(&mut self, tid: u32, x: f64, y: f64, now: f64, screen: Rect) {
        self.touches.retain(|(_, t)| !(t.decided && now - t.seen > 20.0)); // its end never came
        if self.touches.is_empty() {
            self.reset();
            self.screen = Some(screen);
            self.kbd = self.out.keyboard(x, y);
            if let Some(last) = self.last_tap {
                if self.kbd.is_none()
                    && now - last.2 < DOUBLE_TAP
                    && (x - last.0).hypot(y - last.1) < DOUBLE_NEAR
                {
                    self.seek = self.out.seek_side(x, y);
                }
            }
            self.edge = if self.kbd.is_some() || self.seek.is_some() { None } else { self.edge_of(x, y) };
        }
        if let Some(i) = self.get(tid) {
            self.touches[i].1 = Touch::new(x, y, now); // the same id again: Python replaced it in place
        } else {
            self.touches.push((tid, Touch::new(x, y, now)));
        }
        let n = self.touches.len();
        self.fingers = self.fingers.max(n);
        let mark = |s: &mut Self| {
            let i = s.get(tid).unwrap();
            s.touches[i].1.decided = true;
        };
        if self.kbd.is_some() && self.mode.is_none() && (self.kbd == Some("key") || n > 1) {
            self.decide("pass"); // the keyboard's own: no right-click, no delay
        } else if self.mode == Some("pass") {
            mark(self);
            self.out.give(&[tid]);
        } else if self.mode.is_some() {
            mark(self);
            self.out.own(&[tid]);
        } else if n >= 3 {
            self.decide("gesture");
        } else if n == 2 {
            self.edge = None;
            self.seek = None;
            self.t2 = Some(now);
            self.out.ring(None);
        }
    }

    pub fn update(&mut self, tid: u32, x: f64, y: f64, now: f64) {
        let Some(i) = self.get(tid) else { return };
        {
            let t = &mut self.touches[i].1;
            t.x = x;
            t.y = y;
            t.seen = now;
        }
        let t = self.touches[i].1.clone();
        if self.mode == Some("type") {
            self.out.type_point(x, y);
        } else if self.mode.is_none() && self.kbd.is_some() {
            if t.moved() > SWIPE_TYPE {
                self.decide("type");
                self.out.type_start(t.x0, t.y0);
                self.out.type_point(x, y);
            }
        } else if self.mode.is_none() {
            let n = self.touches.len();
            if n == 1 && self.edge.is_some() {
                let (inward, along) = self.inward(&t);
                if inward >= EDGE_SWIPE && inward > along.abs() {
                    self.decide("edge");
                    self.edge_start(&t);
                } else if t.moved() > SLOP && inward <= 0.8 * along.abs() {
                    self.decide("pass"); // along the edge: a scrollbar, a menu...
                }
            } else {
                let most = self.touches.iter().map(|(_, u)| u.moved()).fold(f64::NEG_INFINITY, f64::max);
                if most > (if n == 1 { SLOP } else { SLOP_TWO }) {
                    self.decide("pass");
                }
            }
        } else if self.mode == Some("gesture") {
            self.track();
        } else if self.mode == Some("edge") {
            self.edge_track(&t);
        }
    }

    /// Back from this edge: the right one, and in tablet mode the left one too.
    fn back_edge(&mut self) -> bool {
        self.edge == Some("right") || (self.edge == Some("left") && self.out.tablet())
    }

    fn edge_start(&mut self, t: &Touch) {
        let screen = self.scr();
        let (sx, _sy, sw, _sh) = screen;
        if self.back_edge() {
            let inward = self.inward(t).0;
            self.out.back_arrow(Some(t.y), inward, self.edge.unwrap(), screen); // Back when the finger lifts
            return;
        }
        if self.edge == Some("top") && (t.x0 - sx as f64 >= CONTROL_TOP * sw as f64 || self.out.tablet()) {
            self.fired = Some("control");
        } else {
            self.fired = Some(match self.edge {
                Some("left") => "control",
                Some("top") => "topbar",
                _ => "dock",
            });
        }
        self.out.edge(self.fired.unwrap(), t.x, t.y, screen);
    }

    fn edge_track(&mut self, t: &Touch) {
        let inward = self.inward(t).0;
        let screen = self.scr();
        if self.back_edge() {
            self.out.back_arrow(Some(t.y), inward, self.edge.unwrap(), screen);
        } else if self.edge == Some("bottom")
            && self.fired == Some("dock")
            && inward >= TASK_VIEW_UP * screen.3 as f64
        {
            self.fired = Some("taskview");
            self.out.edge("taskview", t.x, t.y, screen);
        }
    }

    fn track(&mut self) {
        let (dx, dy) = self.mean_move();
        if self.fired.is_none() {
            if dx.abs() >= SIDE && dx.abs() > 1.5 * dy.abs() {
                self.fired = Some(if dx < 0.0 { "left" } else { "right" });
                self.mark = dx;
                self.out.swipe(self.fired.unwrap(), self.fingers);
            } else if dy.abs() >= UPDOWN && dy.abs() > dx.abs() {
                self.fired = Some(if dy < 0.0 { "up" } else { "down" });
                self.out.swipe(self.fired.unwrap(), self.fingers);
            }
        } else if matches!(self.fired, Some("left" | "right")) && self.fingers == 3 {
            while (dx - self.mark).abs() >= STEP {
                let way = if dx > self.mark { 1 } else { -1 };
                self.mark += way as f64 * STEP;
                self.out.step(way);
            }
        }
    }

    pub fn end(&mut self, tid: u32, now: f64) {
        let Some(i) = self.get(tid) else { return };
        let t = self.touches[i].1.clone();
        let tap = self.fingers == 1 && t.moved() <= SLOP && now - t.t0 < HOLD && self.kbd.is_none();
        if self.mode.is_none() {
            if tap && self.seek.is_some() {
                self.decide("seek"); // the second tap is ours: the player never sees it
                self.fired = self.seek;
                self.out.seek(self.seek.unwrap(), t.x, t.y);
            } else {
                self.decide("pass"); // lifted before anything else: a tap
            }
        }
        if self.mode == Some("edge") && self.back_edge() {
            let screen = self.scr();
            self.out.back_arrow(None, 0.0, self.edge.unwrap(), screen);
            if self.inward(&t).0 >= BACK {
                self.fired = Some("back");
                self.out.edge("back", t.x, t.y, screen);
            }
        } else if self.mode == Some("edge") && self.fired == Some("dock") && self.out.tablet() {
            self.fired = Some("home"); // Android: a short swipe up is Home
            let screen = self.scr();
            self.out.edge("home", t.x, t.y, screen);
        }
        if self.fingers == 1 {
            self.last_tap = if tap && matches!(self.mode, Some("pass" | "seek")) { Some((t.x, t.y, now)) } else { None };
        }
        if let Some(i) = self.get(tid) {
            self.touches.remove(i);
        }
        if self.mode == Some("type") && self.touches.is_empty() {
            self.out.type_end();
        }
        if self.touches.is_empty() {
            if self.mode == Some("gesture") && matches!(self.fired, Some("left" | "right")) && self.fingers == 3 {
                self.out.done();
            }
            if self.mode != Some("pass") || self.logging {
                let msg = format!(
                    "touch: {} finger(s) -> {}{}{}",
                    self.fingers,
                    self.mode.unwrap_or("None"),
                    if self.mode == Some("edge") { format!(" {}", self.edge.unwrap_or("None")) } else { String::new() },
                    self.fired.map(|f| format!(" {f}")).unwrap_or_default()
                );
                self.out.note(&msg);
            }
            self.reset();
        }
    }

    /// Time-based decisions. Returns seconds until it wants to be called again.
    pub fn tick(&mut self, now: f64) -> Option<f64> {
        if self.mode.is_some() || self.touches.is_empty() {
            return None;
        }
        if self.touches.len() == 1 {
            let t = self.touches[0].1.clone();
            let held = now - t.t0;
            if self.kbd.is_some() {
                if held >= KEY_WAIT {
                    self.decide("pass"); // a held key: Onboard's
                    return None;
                }
                return Some(KEY_WAIT - held);
            }
            if t.moved() <= SLOP {
                if held >= HOLD {
                    self.decide("hold");
                    self.out.right_click(t.x, t.y);
                    return None;
                }
                if held >= RING_AFTER {
                    self.out.ring(Some((t.x, t.y, (held - RING_AFTER) / (HOLD - RING_AFTER))));
                }
                return Some(0.016);
            }
            if held >= EDGE_TIME {
                self.decide("pass"); // started an edge swipe but never finished it
                return None;
            }
            return Some(0.03);
        }
        let t2 = self.t2.unwrap_or(now);
        if now - t2 >= TWO_WAIT {
            self.decide("pass");
            return None;
        }
        Some((t2 + TWO_WAIT - now).max(0.005))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt::Write;

    /// Records every call, in the format the Python side of the comparison prints.
    struct Rec {
        log: String,
        tablet: bool,
    }

    fn f(v: f64) -> String {
        crate::pyjson::float(v)
    }

    impl Out for Rec {
        fn own(&mut self, ids: &[u32]) {
            let _ = writeln!(self.log, "own {ids:?}");
        }
        fn give(&mut self, ids: &[u32]) {
            let _ = writeln!(self.log, "give {ids:?}");
        }
        fn ring(&mut self, at: Option<(f64, f64, f64)>) {
            match at {
                None => self.log.push_str("ring None\n"),
                Some((x, y, p)) => {
                    let _ = writeln!(self.log, "ring {} {} {}", f(x), f(y), f(p));
                }
            }
        }
        fn right_click(&mut self, x: f64, y: f64) {
            let _ = writeln!(self.log, "right_click {} {}", f(x), f(y));
        }
        fn keyboard(&mut self, x: f64, y: f64) -> Option<&'static str> {
            if (600.0..850.0).contains(&y) && (500.0..1500.0).contains(&x) {
                Some(if x < 1000.0 { "letter" } else { "key" })
            } else {
                None
            }
        }
        fn seek_side(&mut self, x: f64, y: f64) -> Option<&'static str> {
            if y < 300.0 && x < 400.0 {
                Some("back")
            } else if y < 300.0 && x > 1500.0 {
                Some("forward")
            } else {
                None
            }
        }
        fn seek(&mut self, way: &str, x: f64, y: f64) {
            let _ = writeln!(self.log, "seek {way} {} {}", f(x), f(y));
        }
        fn back_arrow(&mut self, y: Option<f64>, inward: f64, edge: &str, _s: Rect) {
            let _ = writeln!(self.log, "back_arrow {} {} {edge}", y.map(f).unwrap_or("None".into()), f(inward));
        }
        fn tablet(&mut self) -> bool {
            self.tablet
        }
        fn swipe(&mut self, way: &str, fingers: usize) {
            let _ = writeln!(self.log, "swipe {way} {fingers}");
        }
        fn step(&mut self, way: i32) {
            let _ = writeln!(self.log, "step {way}");
        }
        fn done(&mut self) {
            self.log.push_str("done\n");
        }
        fn edge(&mut self, action: &str, x: f64, y: f64, s: Rect) {
            let _ = writeln!(self.log, "edge {action} {} {} {} {} {} {}", f(x), f(y), s.0, s.1, s.2, s.3);
        }
        fn type_start(&mut self, x: f64, y: f64) {
            let _ = writeln!(self.log, "type_start {} {}", f(x), f(y));
        }
        fn type_point(&mut self, x: f64, y: f64) {
            let _ = writeln!(self.log, "type_point {} {}", f(x), f(y));
        }
        fn type_end(&mut self) {
            self.log.push_str("type_end\n");
        }
        fn note(&mut self, msg: &str) {
            let _ = writeln!(self.log, "log {msg}");
        }
    }

    /// Plays a script of touches (the lines `tablet 0|1`, `b id x y t`, `u id x y t`,
    /// `e id t`, `k t`, one per line) and returns what came out. With BOBW_TOUCH_CASES set
    /// to a file of scripts separated by lines of `---`, it writes the results next to it
    /// (`.rs.out`), for comparing with the Python Recognizer's.
    fn play(script: &str) -> String {
        let mut r = Recognizer::new(Rec { log: String::new(), tablet: false }, false);
        let screen = (0, 0, 1920, 1080);
        for line in script.lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            let n = |i: usize| w[i].parse::<f64>().unwrap();
            match w.first().copied() {
                Some("tablet") => r.out.tablet = w[1] == "1",
                Some("b") => r.begin(w[1].parse().unwrap(), n(2), n(3), n(4), screen),
                Some("u") => r.update(w[1].parse().unwrap(), n(2), n(3), n(4)),
                Some("e") => r.end(w[1].parse().unwrap(), n(2)),
                Some("k") => {
                    let wait = r.tick(n(1));
                    let _ = writeln!(r.out.log, "tick {}", wait.map(f).unwrap_or("None".into()));
                }
                _ => {}
            }
        }
        r.out.log
    }

    #[test]
    fn same_as_python() {
        let Ok(file) = std::env::var("BOBW_TOUCH_CASES") else {
            // a few by hand: a press and hold, and a right edge Back
            let out = play("b 1 500 500 0\nk 0.2\nk 0.61\ne 1 0.9\n");
            assert!(out.contains("right_click 500.0 500.0"), "{out}");
            let out = play("b 1 1915 500 0\nu 1 1860 502 0.1\nu 1 1800 502 0.2\ne 1 0.3\n");
            assert!(out.contains("edge back"), "{out}");
            return;
        };
        let text = std::fs::read_to_string(&file).unwrap();
        let mut out = String::new();
        for case in text.split("---\n") {
            out.push_str(&play(case));
            out.push_str("---\n");
        }
        std::fs::write(format!("{file}.rs.out"), out).unwrap();
    }

    #[test]
    fn sums_like_python() {
        assert_eq!(pysum([1e16, 1.0, -1e16]), 1.0);
        assert_eq!(pysum([0.1, 0.2, 0.3]), 0.6);
    }
}
