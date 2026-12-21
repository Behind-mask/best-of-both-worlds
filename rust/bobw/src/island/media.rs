//! What is playing: players that show media controls (MPRIS): browsers, Spotify, VLC, mpv,
//! Rhythmbox...

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::{Rc, Weak};
use std::time::Instant;

use gdk::gdk_pixbuf::prelude::*;
use gdk::gdk_pixbuf::{InterpType, Pixbuf, PixbufLoader};
use glib::{Variant, VariantTy};

const MPRIS: &str = "org.mpris.MediaPlayer2";
const MPATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";

#[derive(Default, Clone)]
struct Meta {
    title: String,
    artist: Vec<String>,
    album: String,
    length: i64, // µs
    art_url: Option<String>,
}

struct Player {
    owner: String,
    status: String,
    meta: Meta,
    since: f64, // seconds on a monotonic clock
    can: HashSet<String>,
}

/// What the island draws about the current player.
pub struct Info {
    pub title: String,
    pub artist: String,
    pub art: Option<Pixbuf>,
    pub playing: bool,
    pub length: f64, // s
    pub pos: f64,    // s
    pub can: HashSet<String>,
    pub app: String,
}

struct State {
    players: Vec<(String, Player)>, // well-known name -> player, in the order they came
    art: HashMap<String, Option<Pixbuf>>,
    position: (i64, f64), // (µs, when read)
}

pub struct Media {
    bus: gio::DBusConnection,
    st: RefCell<State>,
    changed: Box<dyn Fn()>,
    me: Weak<Media>,
}

thread_local! {
    static EPOCH: Instant = Instant::now();
}

fn monotonic() -> f64 {
    EPOCH.with(|e| e.elapsed().as_secs_f64())
}

/// One entry of an a{sv} dictionary, unboxed.
pub(crate) fn lookup(dict: &Variant, key: &str) -> Option<Variant> {
    use glib::translate::*;
    if !dict.type_().as_str().starts_with("a{") {
        return None;
    }
    unsafe {
        from_glib_full(glib::ffi::g_variant_lookup_value(
            dict.to_glib_none().0,
            key.to_glib_none().0,
            std::ptr::null(),
        ))
    }
}

fn as_i64(v: &Variant) -> Option<i64> {
    v.get::<i64>()
        .or_else(|| v.get::<u64>().map(|x| x as i64))
        .or_else(|| v.get::<i32>().map(i64::from))
        .or_else(|| v.get::<u32>().map(i64::from))
        .or_else(|| v.get::<f64>().map(|x| x as i64))
}

fn parse_meta(m: &Variant) -> Meta {
    let s = |k: &str| lookup(m, k).and_then(|v| v.str().map(String::from)).unwrap_or_default();
    let artist = match lookup(m, "xesam:artist") {
        Some(v) if v.type_().as_str() == "as" => v.get::<Vec<String>>().unwrap_or_default(),
        Some(v) => v.str().map(|s| vec![s.to_string()]).unwrap_or_default(),
        None => vec![],
    };
    Meta {
        title: s("xesam:title"),
        artist,
        album: s("xesam:album"),
        length: lookup(m, "mpris:length").and_then(|v| as_i64(&v)).unwrap_or(0),
        art_url: lookup(m, "mpris:artUrl").and_then(|v| v.str().map(String::from)).filter(|u| !u.is_empty()),
    }
}

impl Media {
    pub fn new(changed: Box<dyn Fn()>) -> Option<Rc<Media>> {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
        let media = Rc::new_cyclic(|me| Media {
            bus: bus.clone(),
            st: RefCell::new(State { players: Vec::new(), art: HashMap::new(), position: (0, 0.0) }),
            changed,
            me: me.clone(),
        });
        let w = Rc::downgrade(&media);
        bus.signal_subscribe(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            Some(MPRIS),
            gio::DBusSignalFlags::MATCH_ARG0_NAMESPACE,
            move |_, _, _, _, _, params| {
                if let Some(m) = w.upgrade() {
                    m.owner_changed(params)
                }
            },
        );
        let w = Rc::downgrade(&media);
        bus.signal_subscribe(None, Some("org.freedesktop.DBus.Properties"), Some("PropertiesChanged"),
            Some(MPATH), Some(PLAYER), gio::DBusSignalFlags::NONE, move |_, sender, _, _, _, params| {
                if let Some(m) = w.upgrade() {
                    m.props_changed(sender, params)
                }
            });
        let w = Rc::downgrade(&media);
        bus.signal_subscribe(None, Some(PLAYER), Some("Seeked"), Some(MPATH), None,
            gio::DBusSignalFlags::NONE, move |_, sender, _, _, _, params| {
                if let Some(m) = w.upgrade() {
                    m.seeked(sender, params)
                }
            });
        let w = Rc::downgrade(&media);
        bus.call(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "ListNames", None, Some(VariantTy::new("(as)").unwrap()), gio::DBusCallFlags::NONE,
            2000, gio::Cancellable::NONE, move |res| {
                let (Some(m), Ok(v)) = (w.upgrade(), res) else { return };
                for n in v.child_value(0).get::<Vec<String>>().unwrap_or_default() {
                    if n.starts_with(&format!("{MPRIS}.")) {
                        m.add(&n);
                    }
                }
            });
        Some(media)
    }

    fn owner_changed(&self, params: &Variant) {
        let Some((name, _old, new)) = params.get::<(String, String, String)>() else { return };
        if !name.starts_with(&format!("{MPRIS}.")) {
            return;
        }
        if !new.is_empty() {
            self.add(&name);
        } else {
            let removed = {
                let mut st = self.st.borrow_mut();
                let before = st.players.len();
                st.players.retain(|(n, _)| *n != name);
                st.players.len() != before
            };
            if removed {
                (self.changed)();
            }
        }
    }

    fn add(&self, name: &str) {
        let w = self.me.clone();
        let name = name.to_string();
        self.bus.call(Some("org.freedesktop.DBus"), "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "GetNameOwner", Some(&(name.as_str(),).into()), Some(VariantTy::new("(s)").unwrap()),
            gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE, move |res| {
                let (Some(m), Ok(v)) = (w.upgrade(), res) else { return };
                let owner = v.child_value(0).str().unwrap_or_default().to_string();
                let p = Player { owner, status: "Stopped".into(), meta: Meta::default(), since: 0.0, can: HashSet::new() };
                {
                    let mut st = m.st.borrow_mut();
                    match st.players.iter_mut().find(|(n, _)| *n == name) {
                        Some(slot) => slot.1 = p,
                        None => st.players.push((name.clone(), p)),
                    }
                }
                let w = m.me.clone();
                let dest = name.clone();
                m.bus.call(Some(&dest), MPATH, "org.freedesktop.DBus.Properties", "GetAll",
                    Some(&(PLAYER,).into()), Some(VariantTy::new("(a{sv})").unwrap()),
                    gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE, move |res| {
                        if let (Some(m), Ok(v)) = (w.upgrade(), res) {
                            m.update(&name, &v.child_value(0));
                        }
                    });
            });
    }

    fn props_changed(&self, sender: &str, params: &Variant) {
        let changed = params.child_value(1);
        let names: Vec<String> = self.st.borrow().players.iter()
            .filter(|(_, p)| p.owner == sender).map(|(n, _)| n.clone()).collect();
        for n in names {
            self.update(&n, &changed);
        }
    }

    fn seeked(&self, sender: &str, params: &Variant) {
        let Some(cur) = self.current() else { return };
        let mut st = self.st.borrow_mut();
        let is_cur = st.players.iter().any(|(n, p)| *n == cur && p.owner == sender);
        if is_cur {
            if let Some(us) = as_i64(&params.child_value(0)) {
                st.position = (us, monotonic());
            }
        }
    }

    fn update(&self, name: &str, props: &Variant) {
        let art_url;
        {
            let mut st = self.st.borrow_mut();
            let Some((_, p)) = st.players.iter_mut().find(|(n, _)| n == name) else { return };
            if let Some(status) = lookup(props, "PlaybackStatus").and_then(|v| v.str().map(String::from)) {
                if status == "Playing" && p.status != "Playing" {
                    p.since = monotonic();
                }
                p.status = status;
            }
            art_url = lookup(props, "Metadata").map(|m| {
                p.meta = parse_meta(&m);
                p.meta.art_url.clone()
            });
            for cap in ["CanGoNext", "CanGoPrevious", "CanPlay", "CanPause", "CanSeek"] {
                if let Some(v) = lookup(props, cap).and_then(|v| v.get::<bool>()) {
                    if v {
                        p.can.insert(cap.to_string());
                    } else {
                        p.can.remove(cap);
                    }
                }
            }
        }
        if let Some(url) = art_url {
            self.load_art(url.as_deref());
        }
        if self.current().as_deref() == Some(name) {
            self.read_position();
        }
        (self.changed)();
    }

    /// The player that started playing last; if none plays, the one paused last.
    pub fn current(&self) -> Option<String> {
        let st = self.st.borrow();
        let mut best: Option<((bool, f64), &str)> = None;
        for (name, p) in &st.players {
            if p.status == "Stopped" || p.meta.title.is_empty() {
                continue;
            }
            let key = (p.status == "Playing", p.since);
            if best.map_or(true, |(b, _)| key > b) {
                best = Some((key, name));
            }
        }
        best.map(|(_, n)| n.to_string())
    }

    pub fn playing(&self) -> bool {
        let Some(c) = self.current() else { return false };
        self.st.borrow().players.iter().any(|(n, p)| *n == c && p.status == "Playing")
    }

    pub fn info(&self) -> Option<Info> {
        let c = self.current()?;
        let st = self.st.borrow();
        let (_, p) = st.players.iter().find(|(n, _)| *n == c)?;
        let m = &p.meta;
        let (pos, when) = st.position;
        let mut pos = pos as f64;
        let playing = p.status == "Playing";
        if playing {
            pos += (monotonic() - when) * 1e6;
        }
        let length = m.length as f64;
        let artist = if !m.artist.is_empty() && !m.artist.join(", ").is_empty() {
            m.artist.join(", ")
        } else {
            m.album.clone()
        };
        Some(Info {
            title: m.title.clone(),
            artist,
            art: m.art_url.as_ref().and_then(|u| st.art.get(u).cloned().flatten()),
            playing,
            length: length / 1e6,
            pos: if m.length != 0 { pos.min(length) / 1e6 } else { 0.0 },
            can: p.can.clone(),
            app: c[MPRIS.len() + 1..].split('.').next().unwrap_or("").to_string(),
        })
    }

    pub fn read_position(&self) {
        let Some(c) = self.current() else { return };
        let w = self.me.clone();
        self.bus.call(Some(&c), MPATH, "org.freedesktop.DBus.Properties", "Get",
            Some(&(PLAYER, "Position").into()), Some(VariantTy::new("(v)").unwrap()),
            gio::DBusCallFlags::NONE, 1000, gio::Cancellable::NONE, move |res| {
                let (Some(m), Ok(v)) = (w.upgrade(), res) else { return };
                if let Some(us) = v.child_value(0).as_variant().and_then(|v| as_i64(&v)) {
                    m.st.borrow_mut().position = (us, monotonic());
                }
            });
    }

    pub fn command(&self, method: &str) {
        if let Some(c) = self.current() {
            self.bus.call(Some(&c), MPATH, PLAYER, method, None, None, gio::DBusCallFlags::NONE,
                2000, gio::Cancellable::NONE, |_| {});
        }
    }

    fn load_art(&self, url: Option<&str>) {
        let Some(url) = url else { return };
        {
            let mut st = self.st.borrow_mut();
            if st.art.contains_key(url) {
                return;
            }
            if st.art.len() > 12 {
                st.art.clear();
            }
            st.art.insert(url.to_string(), None);
        }
        let w = self.me.clone();
        let url_s = url.to_string();
        let done = move |pb: Option<Pixbuf>| {
            let (Some(m), Some(pb)) = (w.upgrade(), pb) else { return };
            let s = pb.width().min(pb.height());
            // square, from the middle
            let sq = pb.new_subpixbuf((pb.width() - s) / 2, (pb.height() - s) / 2, s, s);
            if let Some(scaled) = sq.scale_simple(112, 112, InterpType::Bilinear) {
                m.st.borrow_mut().art.insert(url_s.clone(), Some(scaled));
                (m.changed)();
            }
        };
        if url.starts_with("file://") {
            let pb = glib::filename_from_uri(url).ok().and_then(|(p, _)| Pixbuf::from_file(p).ok());
            done(pb);
        } else if url.starts_with("http://") || url.starts_with("https://") {
            gio::File::for_uri(url).load_contents_async(gio::Cancellable::NONE, move |res| {
                let pb = res.ok().and_then(|(data, _)| {
                    let loader = PixbufLoader::new();
                    loader.write(&data[..data.len().min(5_000_000)]).ok()?;
                    loader.close().ok()?;
                    loader.pixbuf()
                });
                done(pb);
            });
        }
    }
}
