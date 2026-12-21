//! What is around the island on the screen: the top bars (shown, or tucked above the screen)
//! and whether the active window is full screen. Read with EWMH over its own X connection
//! (what libwnck did for the Python island), with change events on the GLib main loop.

use std::cell::RefCell;
use std::collections::HashSet;
use std::os::unix::io::AsRawFd;
use std::rc::Rc;

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, EventMask, Window,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

/// A window's place: x, y, width, height on the screen.
pub type Rect = (i32, i32, i32, i32);

struct Atoms {
    client_list: Atom,
    active: Atom,
    wm_type: Atom,
    dock: Atom,
    state: Atom,
    fullscreen: Atom,
}

pub struct Screen {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
    watched: RefCell<HashSet<Window>>,
    changed: Rc<dyn Fn()>,
}

fn atom(conn: &RustConnection, name: &str) -> Option<Atom> {
    Some(conn.intern_atom(false, name.as_bytes()).ok()?.reply().ok()?.atom)
}

impl Screen {
    /// `changed` is called when a top bar moves, windows come and go, the active window
    /// changes, or it goes in or out of full screen.
    pub fn new(changed: Rc<dyn Fn()>) -> Option<Rc<Screen>> {
        let (conn, n) = x11rb::connect(None).ok()?;
        let root = conn.setup().roots[n].root;
        let atoms = Atoms {
            client_list: atom(&conn, "_NET_CLIENT_LIST")?,
            active: atom(&conn, "_NET_ACTIVE_WINDOW")?,
            wm_type: atom(&conn, "_NET_WM_WINDOW_TYPE")?,
            dock: atom(&conn, "_NET_WM_WINDOW_TYPE_DOCK")?,
            state: atom(&conn, "_NET_WM_STATE")?,
            fullscreen: atom(&conn, "_NET_WM_STATE_FULLSCREEN")?,
        };
        conn.change_window_attributes(root, &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE))
            .ok()?;
        conn.flush().ok()?;
        let fd = conn.stream().as_raw_fd();
        let s = Rc::new(Screen { conn, root, atoms, watched: RefCell::new(HashSet::new()), changed });
        let w = Rc::downgrade(&s);
        glib::source::unix_fd_add_local(fd, glib::IOCondition::IN, move |_, _| {
            match w.upgrade() {
                Some(s) => {
                    s.pump();
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            }
        });
        s.rewatch();
        Some(s)
    }

    fn windows(&self, prop: Atom) -> Vec<Window> {
        self.conn
            .get_property(false, self.root, prop, AtomEnum::WINDOW, 0, 4096)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default()
    }

    fn atoms_of(&self, win: Window, prop: Atom) -> Vec<Atom> {
        self.conn
            .get_property(false, win, prop, AtomEnum::ATOM, 0, 64)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(|v| v.collect()))
            .unwrap_or_default()
    }

    fn is_dock(&self, win: Window) -> bool {
        self.atoms_of(win, self.atoms.wm_type).contains(&self.atoms.dock)
    }

    fn active(&self) -> Option<Window> {
        self.windows(self.atoms.active).first().copied().filter(|w| *w != 0)
    }

    /// The window's place on the screen.
    fn geometry(&self, win: Window) -> Option<Rect> {
        let g = self.conn.get_geometry(win).ok()?.reply().ok()?;
        let t = self.conn.translate_coordinates(win, self.root, 0, 0).ok()?.reply().ok()?;
        Some((t.dst_x as i32, t.dst_y as i32, g.width as i32, g.height as i32))
    }

    fn select(&self, win: Window, mask: EventMask) {
        let _ = self.conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().event_mask(mask));
    }

    /// Follow the top bars (they slide in and out) and the active window (full screen on/off).
    fn rewatch(&self) {
        let clients: HashSet<Window> = self.windows(self.atoms.client_list).into_iter().collect();
        let active = self.active();
        {
            let mut watched = self.watched.borrow_mut();
            for &w in &clients {
                if watched.contains(&w) {
                    continue;
                }
                if self.is_dock(w) {
                    self.select(w, EventMask::STRUCTURE_NOTIFY);
                    watched.insert(w);
                } else if Some(w) == active {
                    self.select(w, EventMask::PROPERTY_CHANGE);
                    watched.insert(w);
                }
            }
            watched.retain(|w| clients.contains(w));
        }
        let _ = self.conn.flush();
    }

    /// Handle what the X server sent.
    pub fn pump(&self) {
        let mut changed = false;
        let mut rewatch = false;
        while let Ok(Some(ev)) = self.conn.poll_for_event() {
            match ev {
                Event::PropertyNotify(e) if e.window == self.root => {
                    if e.atom == self.atoms.client_list || e.atom == self.atoms.active {
                        rewatch = true;
                    }
                }
                Event::PropertyNotify(e) if e.atom == self.atoms.state => changed = true,
                Event::ConfigureNotify(_) | Event::DestroyNotify(_) | Event::UnmapNotify(_)
                | Event::MapNotify(_) => changed = true,
                _ => {}
            }
        }
        if rewatch {
            self.rewatch();
        }
        if changed || rewatch {
            (self.changed)();
        }
    }

    /// The top bars (dock windows) and their places.
    pub fn docks(&self) -> Vec<Rect> {
        let docks = self
            .windows(self.atoms.client_list)
            .into_iter()
            .filter(|w| self.is_dock(*w))
            .filter_map(|w| self.geometry(w))
            .collect();
        self.pump();
        docks
    }

    /// The active window's place, when it is full screen.
    pub fn fullscreen_active(&self) -> Option<Rect> {
        let w = self.active()?;
        let full = self.atoms_of(w, self.atoms.state).contains(&self.atoms.fullscreen);
        let r = if full { self.geometry(w) } else { None };
        self.pump();
        r
    }
}
