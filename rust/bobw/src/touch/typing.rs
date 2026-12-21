//! Swipe typing on Onboard's keyboard: where its letters are (KeyMap, learnt from the
//! keyboard on the screen while nothing touches it), the trail under the finger, typing the
//! word (with a space before it when the last thing was also a swiped word, as on phones),
//! and a bar of other likely words to swap it for.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk::cairo;
use glib::translate::*;
use gtk::prelude::*;

use super::swipe::{self, KeyMap, ProbeKey};
use super::x::Screen;
use super::{log, now};
use crate::paths;

type Rect = (i32, i32, i32, i32);

const CSS: &str = "
    .swipe-bar { background: rgba(30, 32, 38, 0.94); border-radius: 12px; }
    .swipe-bar button { background: rgba(255, 255, 255, 0.10); color: #f2f2f2;
        border: none; border-radius: 8px; padding: 6px 18px; font-size: 15px;
        box-shadow: none; text-shadow: none; }
    .swipe-bar button:hover, .swipe-bar button:active { background: rgba(10, 132, 255, 0.85); }";

pub struct Typing {
    scr: Rc<RefCell<Screen>>,
    km: KeyMap,
    dec: Option<swipe::Decoder>,
    win: Option<u32>,
    searched: f64,
    busy: bool,
    geom: Option<Rect>,
    stable: u32,
    tried: f64,
    path: Rc<RefCell<Vec<(f64, f64)>>>,
    origin: (i32, i32),
    last: Option<&'static str>,
    prev: Option<&'static str>,
    typed: String,
    bar_timer: Option<glib::SourceId>,
    trail: gtk::Window,
    bar: gtk::Window,
    bbox: gtk::Box,
    css: gtk::CssProvider,
}

/// A grayscale copy of a piece of the screen, as Pillow's convert("L") makes it.
fn gray(x: i32, y: i32, w: i32, h: i32) -> Option<Vec<u8>> {
    extern "C" {
        fn gdk_pixbuf_get_from_window(
            w: *mut gdk::ffi::GdkWindow,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
        ) -> *mut gdk::gdk_pixbuf::ffi::GdkPixbuf;
    }
    let root = gdk::Window::default_root_window();
    let p = unsafe { gdk_pixbuf_get_from_window(root.to_glib_none().0, x, y, w, h) };
    if p.is_null() {
        return None;
    }
    let pb: gdk::gdk_pixbuf::Pixbuf = unsafe { from_glib_full(p) };
    let (n, stride) = (pb.n_channels() as usize, pb.rowstride() as usize);
    let bytes = pb.read_pixel_bytes();
    let (w, h) = (pb.width() as usize, pb.height() as usize);
    let mut out = Vec::with_capacity(w * h);
    for row in 0..h {
        let line = &bytes[row * stride..];
        for col in 0..w {
            let p = &line[col * n..col * n + 3];
            let l = (p[0] as u32 * 19595 + p[1] as u32 * 38470 + p[2] as u32 * 7471 + 0x8000) >> 16;
            out.push(l as u8);
        }
    }
    Some(out)
}

fn popup() -> gtk::Window {
    let w = gtk::Window::new(gtk::WindowType::Popup);
    w.set_app_paintable(true);
    if let Some(v) = WidgetExt::screen(&w).and_then(|s| s.rgba_visual()) {
        w.set_visual(Some(&v));
    }
    w
}

impl Typing {
    pub fn new(scr: Rc<RefCell<Screen>>) -> Rc<RefCell<Typing>> {
        let path: Rc<RefCell<Vec<(f64, f64)>>> = Rc::default();
        let trail = popup();
        trail.realize();
        trail.input_shape_combine_region(Some(&cairo::Region::create())); // touches go through it
        let p = path.clone();
        trail.connect_draw(move |_, cr| {
            cr.set_operator(cairo::Operator::Source);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.0);
            let _ = cr.paint();
            let path = p.borrow();
            if path.len() > 1 {
                cr.set_operator(cairo::Operator::Over);
                cr.set_line_cap(cairo::LineCap::Round);
                cr.set_line_join(cairo::LineJoin::Round);
                cr.move_to(path[0].0, path[0].1);
                for q in &path[1..] {
                    cr.line_to(q.0, q.1);
                }
                cr.set_source_rgba(0.04, 0.52, 1.0, 0.75); // macOS accent blue
                cr.set_line_width(9.0);
                let _ = cr.stroke();
            }
            glib::Propagation::Stop
        });

        let bar = popup();
        let bbox = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bbox.set_border_width(6);
        bar.add(&bbox);
        let css = gtk::CssProvider::new();
        let _ = css.load_from_data(CSS.as_bytes());
        bar.style_context().add_provider(&css, 800);
        bar.style_context().add_class("swipe-bar");

        Rc::new(RefCell::new(Typing {
            scr,
            km: KeyMap::default(),
            dec: None,
            win: None,
            searched: f64::NEG_INFINITY,
            busy: false,
            geom: None,
            stable: 0,
            tried: f64::NEG_INFINITY,
            path,
            origin: (0, 0),
            last: None,
            prev: None,
            typed: String::new(),
            bar_timer: None,
            trail,
            bar,
            bbox,
            css,
        }))
    }

    // -- where the keyboard and its letters are
    /// (x, y, w, h) of the keyboard while it is shown, else None.
    fn keyboard(&mut self) -> Option<Rect> {
        let mut g = self.win.and_then(|w| self.scr.borrow().geometry(w));
        if g.is_none() {
            let t = now();
            if t - self.searched < 2.0 {
                return None;
            }
            self.searched = t;
            self.win = self.scr.borrow_mut().keyboard_window();
            g = self.win.and_then(|w| self.scr.borrow().geometry(w));
        }
        g
    }

    /// Regularly with no finger down: keep the key map up to date. Returns true while the
    /// keyboard is up (then it wants to be asked four times a second).
    pub fn idle(this: &Rc<RefCell<Typing>>) -> bool {
        let mut t = this.borrow_mut();
        let g = t.keyboard();
        t.stable = if g.is_some() && g == t.geom { t.stable + 1 } else { 0 };
        t.geom = g;
        let Some((x, y, w, h)) = g else { return false };
        if t.stable < 2 || t.busy {
            return true; // still sliding in, or probing
        }
        if t.km.need_probe(w, h) {
            t.busy = true;
            let probe = paths::home().join(".local/share/touch-gestures/onboard-keys");
            let me = Rc::downgrade(this);
            let done = move |keys: Vec<ProbeKey>| {
                if let Some(me) = me.upgrade() {
                    let mut t = me.borrow_mut();
                    t.km.set_probe((w, h), keys);
                    t.busy = false;
                }
            };
            // slow (Onboard's code loads in about a second): off the main loop
            match gio::Subprocess::newv(
                &[probe.as_os_str(), w.to_string().as_ref(), h.to_string().as_ref()],
                gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
            ) {
                Ok(p) => p.communicate_utf8_async(None, gio::Cancellable::NONE, move |r| {
                    let out = r.ok().and_then(|(o, _)| o).map(|s| s.to_string()).unwrap_or_default();
                    done(out.lines().filter(|l| l.starts_with('[')).filter_map(ProbeKey::parse).collect());
                }),
                Err(_) => done(Vec::new()),
            }
            return true;
        }
        if t.dec.is_none() {
            t.dec = Some(swipe::Decoder::new(swipe::load_words()));
        }
        // time first: looking at the letters means reading the screen, at most every 3 s
        // (a touch checks the letters again for itself, so every few seconds is enough here)
        let n = now();
        if n - t.tried > 3.0 {
            t.tried = n;
            if t.km.ready() && t.letters_shown((x, y, w, h)) {
                return true;
            }
            if let Some(g) = gray(x, y, w, h) {
                if t.km.calibrate(&g, w as usize, h as usize) {
                    log(&format!("swipe typing: keys found ({} letters)", t.km.letters.len()));
                }
            }
        }
        true
    }

    fn letters_shown(&self, g: Rect) -> bool {
        let (x, y, w, _h) = g;
        let mut lines = Vec::new();
        for &m in &self.km.mids {
            match gray(x, y + m as i32, w, 1) {
                Some(l) => lines.push(l),
                None => return false,
            }
        }
        self.km.showing_letters(&lines)
    }

    /// Whether a touch at x, y starts on the keyboard: "letter", "key" or None.
    pub fn at(&mut self, x: f64, y: f64) -> Option<&'static str> {
        let (kx, ky, w, h) = self.keyboard()?;
        if !((kx as f64) <= x && x < (kx + w) as f64 && (ky as f64) <= y && y < (ky + h) as f64) {
            return None;
        }
        self.prev = self.last;
        self.last = Some("tap");
        self.hide_bar();
        if self.dec.is_none()
            || !self.km.ready()
            || self.km.size != Some((w, h))
            || !self.letters_shown((kx, ky, w, h))
        {
            return Some("key");
        }
        self.origin = (kx, ky);
        Some(if self.km.letter_at(x - kx as f64, y - ky as f64).is_some() { "letter" } else { "key" })
    }

    // -- a swipe
    pub fn start(&mut self, x: f64, y: f64) {
        let g = self.geom.or_else(|| self.keyboard());
        *self.path.borrow_mut() = vec![(x - self.origin.0 as f64, y - self.origin.1 as f64)];
        if let Some(g) = g {
            self.trail.resize(g.2, g.3);
            self.trail.move_(g.0, g.1);
        }
        self.trail.show();
    }

    pub fn point(&mut self, x: f64, y: f64) {
        self.path.borrow_mut().push((x - self.origin.0 as f64, y - self.origin.1 as f64));
        self.trail.queue_draw();
    }

    pub fn end(this: &Rc<RefCell<Typing>>) {
        let mut t = this.borrow_mut();
        let trail = t.trail.clone();
        glib::timeout_add_local_once(Duration::from_millis(120), move || trail.hide());
        let path = t.path.borrow().clone();
        let words = {
            let Typing { dec, km, .. } = &mut *t;
            dec.as_mut().map(|d| d.decode(&path, km, 4)).unwrap_or_default()
        };
        log(&format!(
            "swipe typing: {} points -> {}",
            path.len(),
            if words.is_empty() { "nothing".to_string() } else { words.join(" / ") }
        ));
        if words.is_empty() {
            t.last = t.prev;
            return;
        }
        let word = fix(&words[0]);
        let text = format!("{}{word}", if t.prev == Some("swipe") { " " } else { "" });
        t.scr.borrow().type_text(&text);
        t.typed = word;
        t.last = Some("swipe");
        let others: Vec<String> = words[1..words.len().min(4)].iter().map(|w| fix(w)).collect();
        drop(t);
        Typing::show_bar(this, others);
    }

    // -- other words to swap the last one for
    fn show_bar(this: &Rc<RefCell<Typing>>, words: Vec<String>) {
        let mut t = this.borrow_mut();
        t.hide_bar();
        let Some((x, y, w, _h)) = t.geom else { return };
        if words.is_empty() {
            return;
        }
        for word in words {
            let b = gtk::Button::with_label(&word);
            let me = Rc::downgrade(this);
            b.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.borrow_mut().swap(&word);
                }
            });
            t.bbox.pack_start(&b, false, false, 0);
            b.style_context().add_provider(&t.css, 800);
        }
        t.bbox.show_all();
        let (_min, nat) = t.bar.preferred_size();
        let (bw, bh): (i32, i32) = (nat.width, nat.height);
        t.bar.move_(x + (w - bw).div_euclid(2), y - bh - 8);
        t.bar.show_all();
        let me = Rc::downgrade(this);
        t.bar_timer = Some(glib::timeout_add_seconds_local_once(6, move || {
            if let Some(me) = me.upgrade() {
                let mut t = me.borrow_mut();
                t.bar_timer = None;
                t.hide_bar();
            }
        }));
    }

    fn hide_bar(&mut self) {
        if let Some(id) = self.bar_timer.take() {
            id.remove();
        }
        for c in self.bbox.children() {
            self.bbox.remove(&c);
        }
        self.bar.hide();
        self.bar.resize(1, 1);
    }

    fn swap(&mut self, word: &str) {
        if self.last == Some("swipe") && !self.typed.is_empty() {
            let text = format!("{}{word}", "\u{8}".repeat(self.typed.chars().count()));
            self.scr.borrow().type_text(&text);
            self.typed = word.to_string();
        }
        self.hide_bar();
    }
}

fn fix(word: &str) -> String {
    match word {
        "i" => "I",
        "im" => "I'm",
        "ive" => "I've",
        "ill" => "I'll",
        "id" => "I'd",
        w => w,
    }
    .to_string()
}
