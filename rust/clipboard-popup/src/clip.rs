//! The clipboard itself: notices what is copied, keeps it when the program it came from
//! closes, and pastes into the window you were in.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use glib::prelude::*;
use gtk::gdk;

use crate::store::Item;
use crate::x;

/// Everything the clipboard offered: (format name, type, bits, data).
type Saved = Vec<(String, gdk::Atom, i32, Vec<u8>)>;

/// What the clipboard gets back after an emoji went through it.
enum Before {
    Saved(Saved),
    Plain(Item),
}

pub enum Copied {
    Text(String),
    Png(Vec<u8>),
}

pub struct Clip {
    cb: gtk::Clipboard,
    /// Our own clipboard window: changes made by it are not new copies.
    ours: Cell<u32>,
    /// What is on the clipboard now, to keep it when its program closes.
    current: RefCell<Option<Item>>,
    before: RefCell<Option<Before>>,
    turn: Cell<u32>,
    /// Counts clipboard changes, so a slow answer about an older one is dropped.
    change: Cell<u32>,
    on_copy: Box<dyn Fn(Copied) -> Option<Item>>,
}

fn atom(name: &str) -> gdk::Atom {
    gdk::Atom::intern(name)
}

fn later(ms: u64, f: impl FnOnce() + 'static) {
    glib::timeout_add_local_once(Duration::from_millis(ms), f);
}

impl Clip {
    /// `on_copy` gets each new copy and returns the item it was kept as.
    pub fn new(on_copy: impl Fn(Copied) -> Option<Item> + 'static) -> Rc<Clip> {
        let cb = gtk::Clipboard::get(&atom("CLIPBOARD"));
        let me = Rc::new(Clip {
            cb: cb.clone(),
            ours: Cell::new(0),
            current: RefCell::default(),
            before: RefCell::default(),
            turn: Cell::new(0),
            change: Cell::new(0),
            on_copy: Box::new(on_copy),
        });
        let c = me.clone();
        cb.connect_local("owner-change", false, move |v| {
            let reason = v[1]
                .get::<gdk::Event>()
                .ok()
                .and_then(|e| e.downcast::<gdk::EventOwnerChange>().ok())
                .map(|e| e.reason());
            match reason {
                Some(gdk::OwnerChange::Destroy | gdk::OwnerChange::Close) => c.owner_gone(),
                _ => c.changed(),
            }
            None
        });
        me.changed(); // what was copied before this started
        me
    }

    fn changed(self: &Rc<Self>) {
        let owner = x::clipboard_owner();
        if owner == 0 || owner == self.ours.get() {
            return;
        }
        let n = self.change.get().wrapping_add(1);
        self.change.set(n);
        let me = self.clone();
        self.cb.request_contents(&atom("TARGETS"), move |cb, sel| {
            if me.change.get() != n {
                return;
            }
            let targets = sel.targets().unwrap_or_default();
            let has = |t: &str| targets.iter().any(|a| a.name() == t);
            // Password managers mark what they copy: never keep those.
            if has("x-kde-passwordManagerHint") {
                me.current.replace(None);
                return;
            }
            let keep = {
                let me = me.clone();
                move |c: Copied| {
                    if me.change.get() == n {
                        let item = (me.on_copy)(c);
                        me.current.replace(item);
                    }
                }
            };
            if sel.targets_include_text() {
                cb.request_text(move |_, t| {
                    if let Some(t) = t {
                        keep(Copied::Text(t.into()));
                    }
                });
            } else if has("image/png") {
                cb.request_contents(&atom("image/png"), move |_, s| {
                    if s.length() > 0 {
                        keep(Copied::Png(s.data()));
                    }
                });
            } else if sel.targets_include_image(false) {
                cb.request_image(move |_, p| {
                    if let Some(png) = p.and_then(|p| p.save_to_bufferv("png", &[]).ok()) {
                        keep(Copied::Png(png));
                    }
                });
            } else {
                me.current.replace(None);
            }
        });
    }

    /// The program that was copied from closed: put its copy back, unless something else did.
    fn owner_gone(self: &Rc<Self>) {
        let me = self.clone();
        later(300, move || {
            if x::clipboard_owner() == 0 {
                let item = me.current.borrow().clone();
                if let Some(i) = item {
                    me.set(&i);
                }
            }
        });
    }

    fn now_ours(&self) {
        if let Some(d) = gdk::Display::default() {
            d.sync();
        }
        self.ours.set(x::clipboard_owner());
        self.change.set(self.change.get().wrapping_add(1));
    }

    /// Put an item on the clipboard.
    pub fn set(&self, item: &Item) {
        match item {
            Item::Text(t) => self.cb.set_text(t),
            Item::Image(p) => match gtk::gdk_pixbuf::Pixbuf::from_file(p) {
                Ok(pb) => self.cb.set_image(&pb),
                Err(_) => return,
            },
        }
        self.now_ours();
        self.current.replace(Some(item.clone()));
    }

    fn offer(&self, data: Saved, served: Rc<Cell<bool>>) {
        let targets: Vec<gtk::TargetEntry> = data
            .iter()
            .enumerate()
            .map(|(i, d)| gtk::TargetEntry::new(&d.0, gtk::TargetFlags::empty(), i as u32))
            .collect();
        self.cb.set_with_data(&targets, move |_, sel, i| {
            if let Some((_, kind, bits, bytes)) = data.get(i as usize) {
                sel.set(kind, *bits, bytes);
                served.set(true);
            }
        });
        self.now_ours();
    }

    /// Paste an item from the history into `win`; it stays on the clipboard.
    pub fn paste(self: &Rc<Self>, item: &Item, win: Option<u32>) {
        self.turn.set(self.turn.get().wrapping_add(1));
        self.before.replace(None);
        self.set(item);
        press_in(win);
    }

    /// Paste an emoji into `win`, then put back what was on the clipboard. If nothing takes
    /// the emoji (no text box there), it stays on the clipboard for you to paste yourself.
    pub fn insert(self: &Rc<Self>, emoji: String, win: Option<u32>) {
        let turn = self.turn.get().wrapping_add(1);
        self.turn.set(turn);
        let me = self.clone();
        let go = move || {
            if me.turn.get() != turn {
                return;
            }
            let served = Rc::new(Cell::new(false));
            let bytes = emoji.into_bytes();
            let formats = ["UTF8_STRING", "text/plain;charset=utf-8", "text/plain"];
            let data = formats.iter().map(|f| (f.to_string(), atom(f), 8, bytes.clone())).collect();
            me.offer(data, served.clone());
            press_in(win);
            me.give_back(turn, served, 30);
        };
        if self.before.borrow().is_some() {
            go(); // the last emoji is still on the clipboard: what was before it is saved
        } else {
            let me = self.clone();
            self.save_all(move |b| {
                if me.turn.get() == turn {
                    me.before.replace(b);
                }
                go()
            });
        }
    }

    fn give_back(self: &Rc<Self>, turn: u32, served: Rc<Cell<bool>>, tries: u32) {
        let me = self.clone();
        later(100, move || {
            if me.turn.get() != turn {
                return;
            }
            if !served.get() && tries > 0 {
                return me.give_back(turn, served, tries - 1);
            }
            later(if served.get() { 400 } else { 0 }, move || {
                if me.turn.get() != turn {
                    return;
                }
                let before = me.before.replace(None);
                if !served.get() || x::clipboard_owner() != me.ours.get() {
                    return;
                }
                match before {
                    Some(Before::Saved(s)) => me.offer(s, Rc::default()),
                    Some(Before::Plain(i)) => me.set(&i),
                    None => {}
                }
            });
        });
    }

    /// Fetch every format on the clipboard (copied files, formatted text...), giving a
    /// program that doesn't answer half a second.
    fn save_all(self: &Rc<Self>, done: impl FnOnce(Option<Before>) + 'static) {
        if x::clipboard_owner() == 0 {
            return done(None);
        }
        let done = Rc::new(RefCell::new(Some(done)));
        let (d, me) = (done.clone(), self.clone());
        let finish = Rc::new(move |s: Option<Saved>| {
            let f = d.borrow_mut().take();
            if let Some(f) = f {
                f(match s {
                    Some(s) if !s.is_empty() => Some(Before::Saved(s)),
                    _ => me.current.borrow().clone().map(Before::Plain),
                });
            }
        });
        let f = finish.clone();
        later(500, move || f(None));
        self.cb.request_contents(&atom("TARGETS"), move |cb, sel| {
            let all: Vec<String> = sel.targets().unwrap_or_default().iter().map(|a| a.name().into()).collect();
            let png = all.iter().any(|t| t == "image/png");
            let todo = all
                .into_iter()
                .filter(|t| {
                    !["TARGETS", "MULTIPLE", "TIMESTAMP", "SAVE_TARGETS", "DELETE"].contains(&t.as_str())
                        && !(png && t.starts_with("image/") && t != "image/png")
                })
                .collect();
            fetch(cb, todo, Vec::new(), finish);
        });
    }
}

fn fetch(cb: &gtk::Clipboard, mut todo: Vec<String>, mut got: Saved, finish: Rc<dyn Fn(Option<Saved>)>) {
    let Some(t) = todo.pop() else {
        got.reverse(); // back in the order the program offered them
        return finish(Some(got));
    };
    cb.request_contents(&atom(&t), move |cb, s| {
        if s.length() >= 0 {
            got.push((t, s.data_type(), s.format(), s.data()));
        }
        fetch(cb, todo, got, finish);
    });
}

/// Give `win` the focus back, and press its paste keys once it has it.
fn press_in(win: Option<u32>) {
    let Some(win) = win else { return };
    x::activate(win);
    fn wait(win: u32, tries: u32) {
        later(20, move || {
            if x::active_window() == Some(win) && !x::modifier_held() {
                // the window manager has switched; the program needs a moment to notice
                later(40, move || x::press_paste(x::is_terminal(win)));
            } else if tries > 0 {
                wait(win, tries - 1);
            }
        });
    }
    wait(win, 50);
}
