//! The Calendar widget: today, your next meetings (with a Join button) and the month, from
//! the iCal links you subscribe to and the events you add here. Reminds you 10 minutes
//! before a meeting and when it starts. Also writes the island's upcoming.json.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::process::{Command, Stdio};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use serde_json::{json, Value};

use super::card::{Card, MenuItems};
use super::ics::{self, Event, T};
use super::when;
use super::{add_class, app, bg, cache_dir, conf_path, events_path, label, log, margins, open_uri, redact, rgba,
            rounded, save_json, truthy, upcoming_path, BLUE, CAL_COLORS, FEED_REFRESH_S, RED};

const REMIND_BEFORE: i64 = 10 * 60;
const REMIND_LATE: i64 = 5 * 60; // still say "starting now" this long after (e.g. after sleep)
const CHIME: &str = "/usr/share/sounds/freedesktop/stereo/message-new-instant.oga";
const NOTIFY: (&str, &str, &str) =
    ("org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications");

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// The timed events from an hour ago to two days ahead, for the top-bar island: a list of
/// {title, start, end (Unix time), link, color}, sorted by start.
fn write_upcoming(events: &[Event]) {
    let now = when::now();
    let mut out: Vec<(i64, Value)> = events
        .iter()
        .filter(|e| !e.all_day() && e.end_ts() as f64 > now - 3600.0 && (e.start_ts() as f64) < now + 2.0 * 86400.0)
        .map(|e| {
            (e.start_ts(), json!({"title": e.title, "start": e.start_ts() as f64, "end": e.end_ts() as f64,
                                  "link": e.link, "color": if e.color.is_empty() { BLUE } else { &e.color }}))
        })
        .collect();
    out.sort_by_key(|(s, _)| *s);
    let list = Value::Array(out.into_iter().map(|(_, v)| v).collect());
    if let Err(e) = save_json(&upcoming_path(), &list) {
        log(&format!("could not write the upcoming events: {e}"));
    }
}

/// desktop-widgets --upcoming: what the island runs when the Calendar widget is not running:
/// read the calendars (the saved copies, then fresh ones), write the upcoming events, and quit.
pub fn write_upcoming_once() -> i32 {
    let conf = Rc::new(RefCell::new(crate::pyjson::load(&conf_path(), json!({}))));
    if !conf.borrow().is_object() {
        *conf.borrow_mut() = json!({});
    }
    let main = glib::MainLoop::new(None, false);
    let cals = Calendars::new(conf, Box::new(|| {}));
    cals.rebuild();
    let left = Rc::new(Cell::new(cals.feeds().len()));
    let (m, l) = (main.clone(), left.clone());
    *cals.changed.borrow_mut() = Box::new(move || {
        l.set(l.get().saturating_sub(1));
        if l.get() == 0 {
            m.quit();
        }
    });
    if left.get() > 0 {
        cals.refresh(None);
        let m = main.clone();
        glib::timeout_add_seconds_local_once(60, move || m.quit());
        main.run();
    }
    0
}

// ---------------------------------------------------------------- the calendars

#[derive(Clone)]
pub struct Feed {
    pub url: String,
    pub name: String,
    pub color: String,
}

/// Subscribed iCal links (fetched every 15 minutes, kept on disk for offline use) and the
/// events added in the widget itself.
pub struct Calendars {
    conf: Rc<RefCell<Value>>,
    pub changed: RefCell<Box<dyn Fn()>>,
    texts: RefCell<HashMap<String, String>>,
    pub errors: RefCell<HashMap<String, String>>,
    pub events: RefCell<Vec<Event>>,
    timer: RefCell<Option<glib::SourceId>>,
}

fn cache_path(url: &str) -> std::path::PathBuf {
    let h = super::sha1(&url).map(|g| g.to_string()).unwrap_or_default();
    cache_dir().join(format!("cal-{h}.ics"))
}

/// The text of an iCal link, or why it could not be had. Blocks: run it in `bg`.
pub fn fetch(url: &str) -> Result<String, String> {
    let u = regex::Regex::new("^webcals?://").unwrap().replace(url.trim(), "https://").into_owned();
    let child = Command::new("curl")
        .args(["-sS", "-L", "--connect-timeout", "20", "--speed-time", "20", "--speed-limit", "1",
               "-A", "desktop-widgets/1.0", "-w", "%{stderr}\nHTTP %{http_code}\n", "--", &u])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            log(&format!("calendar link failed: {e} ({})", redact(&u)));
            return Err(format!("could not reach it ({e}). Are you online?"));
        }
    };
    let mut data = Vec::new();
    let _ = child.stdout.take().unwrap().take(20_000_000).read_to_end(&mut data);
    let _ = child.kill();
    let mut err = String::new();
    let _ = child.stderr.take().unwrap().read_to_string(&mut err);
    let _ = child.wait();
    let code: u32 = err.lines().rev().find_map(|l| l.strip_prefix("HTTP ")).and_then(|c| c.trim().parse().ok()).unwrap_or(0);
    if code == 0 {
        let reason = err
            .lines()
            .find_map(|l| l.strip_prefix("curl: (").and_then(|r| r.split_once(") ")).map(|(_, m)| m.to_string()))
            .unwrap_or_else(|| "no answer".into());
        log(&format!("calendar link failed: {reason} ({})", redact(&u)));
        return Err(format!("could not reach it ({reason}). Are you online?"));
    }
    if code >= 400 {
        log(&format!("calendar link failed: HTTP {code} ({})", redact(&u)));
        if code == 404 && u.contains("/public/") {
            return Err("this is the calendar's Public address, which only works for public calendars. \
                        Use the \"Secret address in iCal format\" instead.".into());
        }
        if [401, 403, 404].contains(&code) {
            return Err(format!("the server refused it (error {code}). The link may be wrong, reset, \
                                or turned off by your organisation."));
        }
        return Err(format!("the server answered with error {code}"));
    }
    let text = String::from_utf8_lossy(&data).into_owned();
    if !text.contains("BEGIN:VCALENDAR") {
        log(&format!("calendar link is not iCal ({})", redact(&u)));
        return Err("that link is a web page, not an iCal (.ics) calendar".into());
    }
    Ok(text)
}

impl Calendars {
    pub fn new(conf: Rc<RefCell<Value>>, changed: Box<dyn Fn()>) -> Rc<Calendars> {
        let me = Rc::new(Calendars {
            conf,
            changed: RefCell::new(changed),
            texts: RefCell::default(),
            errors: RefCell::default(),
            events: RefCell::default(),
            timer: RefCell::default(),
        });
        for c in me.feeds() {
            if let Ok(t) = std::fs::read(cache_path(&c.url)) {
                me.texts.borrow_mut().insert(c.url.clone(), String::from_utf8_lossy(&t).into_owned());
            }
        }
        // every 15 minutes: fetch the calendars again; also tells the island (through the
        // date of the upcoming file) that the calendar is still kept up to date here
        let w = Rc::downgrade(&me);
        let id = glib::timeout_add_seconds_local(FEED_REFRESH_S, move || match w.upgrade() {
            Some(me) => {
                write_upcoming(&me.events.borrow());
                me.refresh(None);
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        me.timer.replace(Some(id));
        me
    }

    pub fn stop(&self) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
    }

    /// conf['calendars'] (made when missing).
    fn feeds_value(&self) -> Vec<Value> {
        let mut conf = self.conf.borrow_mut();
        let o = conf.as_object_mut().expect("the settings are an object");
        o.entry("calendars").or_insert_with(|| json!([])).as_array().cloned().unwrap_or_default()
    }

    pub fn feeds(&self) -> Vec<Feed> {
        self.feeds_value()
            .iter()
            .map(|c| Feed {
                url: str_of(c, "url").to_string(),
                name: str_of(c, "name").to_string(),
                color: c.get("color").and_then(Value::as_str).unwrap_or(BLUE).to_string(),
            })
            .collect()
    }

    pub fn add_feed(&self, url: &str, name: &str) {
        let n = self.feeds_value().len();
        let color = CAL_COLORS[n % CAL_COLORS.len()];
        let name = if name.is_empty() { format!("Calendar {}", n + 1) } else { name.to_string() };
        let mut conf = self.conf.borrow_mut();
        if let Some(a) = conf["calendars"].as_array_mut() {
            a.push(json!({"url": url, "name": name, "color": color}));
        }
    }

    pub fn remove_feed(&self, url: &str) {
        let mut conf = self.conf.borrow_mut();
        if let Some(a) = conf["calendars"].as_array_mut() {
            if let Some(i) = a.iter().position(|c| str_of(c, "url") == url) {
                a.remove(i);
            }
        }
        drop(conf);
        self.texts.borrow_mut().remove(url);
    }

    pub fn refresh(self: &Rc<Self>, only: Option<&str>) {
        for c in self.feeds() {
            if only.is_some_and(|o| o != c.url) {
                continue;
            }
            let url = c.url.clone();
            let w = Rc::downgrade(self);
            let u = url.clone();
            bg(move || fetch(&u), move |r| {
                let Some(me) = w.upgrade() else { return };
                match r {
                    Err(e) => {
                        me.errors.borrow_mut().insert(url.clone(), e);
                    }
                    Ok(data) => {
                        me.errors.borrow_mut().remove(&url);
                        let p = cache_path(&url);
                        let tmp = p.with_extension("ics.tmp");
                        let _ = std::fs::create_dir_all(cache_dir())
                            .and_then(|_| std::fs::write(&tmp, &data))
                            .and_then(|_| std::fs::rename(&tmp, &p));
                        me.texts.borrow_mut().insert(url.clone(), data);
                    }
                }
                me.rebuild();
            });
        }
    }

    pub fn set_text(&self, url: &str, text: String) {
        self.texts.borrow_mut().insert(url.to_string(), text);
    }

    pub fn rebuild(&self) {
        let today = when::today();
        let (lo, hi) = (today - 45, today + 75);
        let mut evs = Vec::new();
        for c in self.feeds() {
            let text = self.texts.borrow().get(&c.url).cloned();
            if let Some(text) = text.filter(|t| !t.is_empty()) {
                match ics::events_from_ics(&text, &c.name, &c.color, lo, hi) {
                    Ok(v) => evs.extend(v),
                    Err(e) => {
                        self.errors.borrow_mut().insert(c.url.clone(), format!("could not be read: {e}"));
                    }
                }
            }
        }
        if let Value::Array(local) = crate::pyjson::load(&events_path(), json!([])) {
            for le in &local {
                if let Some(e) = local_event(le) {
                    evs.push(e);
                }
            }
        }
        evs.sort_by_key(|e| e.start_ts());
        write_upcoming(&evs);
        *self.events.borrow_mut() = evs;
        (self.changed.borrow())();
    }

    pub fn on_day(&self, day: i32) -> Vec<Event> {
        self.events
            .borrow()
            .iter()
            .filter(|e| {
                let (s, en) = e.day_span();
                s <= day && day <= en
            })
            .cloned()
            .collect()
    }

    pub fn days_with_events(&self) -> HashMap<i32, String> {
        let mut days = HashMap::new();
        for e in self.events.borrow().iter() {
            let (s, en) = e.day_span();
            let mut d = s;
            while d <= en && d - s < 60 {
                days.entry(d).or_insert_with(|| e.color.clone());
                d += 1;
            }
        }
        days
    }
}

/// An event added here (events.json), or None when it cannot be read.
fn local_event(le: &Value) -> Option<Event> {
    let all_day = le.get("all_day").is_some_and(truthy);
    let (s, e) = if all_day {
        let start = le.get("start")?.as_str()?;
        let s = when::parse_iso_day(start.get(..10).unwrap_or(start))?;
        (T::Day(s), T::Day(s + 1))
    } else {
        (T::At(when::parse_iso_moment(le.get("start")?.as_str()?)?),
         T::At(when::parse_iso_moment(le.get("end")?.as_str()?)?))
    };
    let location = str_of(le, "location").to_string();
    let mut link = str_of(le, "link").to_string();
    if link.is_empty() {
        link = ics::link_in(&location);
    }
    let title = str_of(le, "title");
    Some(Event {
        title: if title.is_empty() { "(No title)".into() } else { title.to_string() },
        start: s,
        end: e,
        location,
        desc: String::new(),
        link,
        color: RED.into(),
        cal: "My events".into(),
        local_id: le.get("id").and_then(|v| v.as_str().map(String::from)),
    })
}

// ---------------------------------------------------------------- reminders

/// A banner 10 minutes before each timed event and another when it starts, staying until
/// dismissed. Clicking it (or Join) opens the meeting.
struct Reminders {
    sent: RefCell<HashSet<(String, bool)>>,
    ids: RefCell<HashMap<String, u32>>,    // event -> its banner, so "starting now" replaces "in 10 minutes"
    links: Rc<RefCell<HashMap<u32, String>>>, // banner -> meeting link
    bus: Option<gio::DBusConnection>,
    sub: RefCell<Option<gio::SignalSubscriptionId>>,
}

impl Reminders {
    fn new() -> Reminders {
        let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok();
        let links: Rc<RefCell<HashMap<u32, String>>> = Rc::default();
        let sub = bus.as_ref().map(|b| {
            let l = links.clone();
            b.signal_subscribe(Some(NOTIFY.0), Some(NOTIFY.2), Some("ActionInvoked"), Some(NOTIFY.1), None,
                gio::DBusSignalFlags::NONE, move |_, _, _, _, _, params| {
                    let nid = params.try_child_value(0).and_then(|v| v.get::<u32>()).unwrap_or(0);
                    let link = l.borrow().get(&nid).cloned().unwrap_or_default();
                    if !link.is_empty() {
                        open_uri(&link);
                    }
                })
        });
        Reminders { sent: RefCell::default(), ids: RefCell::default(), links, bus, sub: RefCell::new(sub) }
    }

    fn close(&self) {
        if let (Some(b), Some(s)) = (&self.bus, self.sub.take()) {
            b.signal_unsubscribe(s);
        }
    }

    /// The reminders to show now, each only once: (event, its key, the text).
    fn due(&self, events: &[Event], now: f64) -> Vec<(Event, String, String)> {
        let mut out = Vec::new();
        for e in events {
            if e.all_day() {
                continue;
            }
            let start = e.start_ts() as f64;
            if !(start - REMIND_BEFORE as f64 <= now && now < start + REMIND_LATE as f64) {
                continue;
            }
            let key = format!("{}\u{0}{}\u{0}{}", e.cal, e.title, e.start_ts());
            let started = now >= start;
            if !self.sent.borrow_mut().insert((key.clone(), started)) {
                continue;
            }
            let text = if started {
                "Starting now".to_string()
            } else {
                let mins = -((now - start) / 60.0).floor() as i64; // rounded up
                format!("In {mins} minute{}", if mins != 1 { "s" } else { "" })
            };
            out.push((e.clone(), key, format!("{text} \u{b7} {}", when::fmt_ts("%-I:%M %p", e.start_ts()))));
        }
        out
    }

    fn check(&self, events: &[Event], now: f64) {
        let due = self.due(events, now);
        let Some(bus) = &self.bus else { return };
        for (e, key, mut text) in due.iter().cloned() {
            if !e.location.is_empty() && !e.location.starts_with("http") {
                text += "\n";
                text += &e.location.chars().take(80).collect::<String>();
            }
            let actions: Vec<String> = if e.link.is_empty() {
                vec![]
            } else {
                ["default", "Join", "join", "Join"].map(String::from).to_vec()
            };
            let replaces = self.ids.borrow().get(&key).copied().unwrap_or(0);
            let args = ("Calendar", replaces, "x-office-calendar", e.title.as_str(),
                        glib::markup_escape_text(&text).as_str(), actions, HashMap::<String, glib::Variant>::new(), 0i32)
                .to_variant();
            match bus.call_sync(Some(NOTIFY.0), NOTIFY.1, NOTIFY.2, "Notify", Some(&args),
                Some(glib::VariantTy::new("(u)").unwrap()), gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE)
            {
                Ok(r) => {
                    let nid = r.child_value(0).get::<u32>().unwrap_or(0);
                    self.ids.borrow_mut().insert(key, nid);
                    self.links.borrow_mut().insert(nid, e.link.clone());
                }
                Err(err) => log(&format!("reminder failed: {}", err.message())),
            }
        }
        if !due.is_empty() {
            self.chime(bus);
        }
    }

    fn chime(&self, bus: &gio::DBusConnection) {
        let dnd = bus
            .call_sync(Some("org.xfce.Xfconf"), "/org/xfce/Xfconf", "org.xfce.Xfconf", "GetProperty",
                Some(&("xfce4-notifyd", "/do-not-disturb").to_variant()), None, gio::DBusCallFlags::NONE, 500,
                gio::Cancellable::NONE)
            .ok()
            .and_then(|r| r.child_value(0).as_variant())
            .is_some_and(|v| v.get::<bool>().unwrap_or(false)); // never set: not on
        if dnd {
            return;
        }
        let _ = Command::new("paplay").arg(CHIME).stderr(Stdio::null()).spawn();
    }
}

// ---------------------------------------------------------------- the widget

pub struct CalendarWidget {
    card: Weak<Card>,
    picked: Cell<Option<i32>>,
    picked_timer: RefCell<Option<glib::SourceId>>,
    weekday: gtk::Label,
    bigday: gtk::Label,
    evbox: gtk::Box,
    month: gtk::Label,
    grid: gtk::Grid,
    cals: Rc<Calendars>,
    last_minute: Cell<Option<(i32, i64)>>,
    reminders: Reminders,
}

fn red_markup(text: &str) -> String {
    format!("<span foreground=\"#FF3B30\">{text}</span>")
}

pub fn build(card: &Rc<Card>) {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    card.body.pack_start(&row, true, true, 0);

    let left = gtk::Box::new(gtk::Orientation::Vertical, 0);
    left.set_size_request(150, -1);
    let weekday = label("", Some(0.0), &["weekday"]);
    let bigday = label("", Some(0.0), &["bigday"]);
    left.pack_start(&weekday, false, false, 0);
    left.pack_start(&bigday, false, false, 0);
    let evbox = gtk::Box::new(gtk::Orientation::Vertical, 5);
    evbox.set_margin_top(2);
    left.pack_start(&evbox, true, true, 0);
    row.pack_start(&left, false, false, 0);

    let right = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let month = label("", Some(0.0), &["month"]);
    month.set_margin_start(4);
    right.pack_start(&month, false, false, 0);
    let grid = gtk::Grid::new();
    grid.set_row_spacing(1);
    grid.set_column_spacing(2);
    grid.set_column_homogeneous(true);
    right.pack_start(&grid, true, true, 0);
    row.pack_start(&right, true, true, 0);

    let me = Rc::new_cyclic(|w: &Weak<CalendarWidget>| {
        let w = w.clone();
        CalendarWidget {
            card: Rc::downgrade(card),
            picked: Cell::new(None),
            picked_timer: RefCell::default(),
            weekday,
            bigday,
            evbox,
            month,
            grid,
            cals: Calendars::new(app().conf.clone(), Box::new(move || {
                if let Some(me) = w.upgrade() {
                    me.refresh();
                }
            })),
            last_minute: Cell::new(None),
            reminders: Reminders::new(),
        }
    });
    me.cals.rebuild();
    me.refresh();
    me.cals.refresh(None);
    me.last_minute.set(None);
    let w = Rc::downgrade(&me);
    let timer = glib::timeout_add_seconds_local(20, move || match w.upgrade() {
        Some(me) => {
            me.tick();
            glib::ControlFlow::Continue
        }
        None => glib::ControlFlow::Break,
    });
    // a hidden widget stops reminding (and a new one does not remind twice)
    let w = Rc::downgrade(&me);
    let timer = RefCell::new(Some(timer));
    card.win.connect_destroy(move |_| {
        if let Some(t) = timer.take() {
            t.remove();
        }
        if let Some(me) = w.upgrade() {
            me.reminders.close();
            me.cals.stop();
        }
    });
    let w = Rc::downgrade(&me);
    *card.menu.borrow_mut() = Some(Box::new(move || -> MenuItems {
        let item = |f: fn(&Rc<CalendarWidget>)| -> Rc<dyn Fn()> {
            let w = w.clone();
            Rc::new(move || {
                if let Some(me) = w.upgrade() {
                    f(&me)
                }
            })
        };
        vec![
            ("New Event…".into(), item(|me| me.new_event())),
            ("Add Calendar…".into(), item(|me| me.add_calendar())),
            ("Manage Calendars…".into(), item(|me| me.manage())),
            ("Refresh".into(), item(|me| me.cals.refresh(None))),
        ]
    }));
    *card.inner.borrow_mut() = Some(me);
}

fn minute_of(now: f64) -> (i32, i64) {
    let (day, secs, _) = when::local(now as i64);
    (day, secs as i64 / 60)
}

impl CalendarWidget {
    fn tick(&self) {
        let now = when::now();
        self.reminders.check(&self.cals.events.borrow(), now);
        if self.last_minute.get() != Some(minute_of(now)) {
            self.refresh();
        }
    }

    fn refresh(&self) {
        let now = when::now();
        let today = when::local_day(now as i64);
        self.last_minute.set(Some(minute_of(now)));
        let day = self.picked.get().unwrap_or(today);
        self.weekday.set_text(&if day == today { when::fmt_day("%A", day) } else { when::fmt_day("%a %b", day) }.to_uppercase());
        self.bigday.set_text(&when::ymd(day).2.to_string());
        self.fill_events(day, now, today);
        self.fill_month(today);
    }

    fn fill_events(&self, day: i32, now: f64, today: i32) {
        for c in self.evbox.children() {
            unsafe { c.destroy() };
        }
        let mut evs = self.cals.on_day(day);
        if day == today {
            evs.retain(|e| e.all_day() || e.end_ts() as f64 > now);
        }
        let mut shown: Vec<Event> = evs.iter().take(3).cloned().collect();
        let mut heading = None;
        if shown.is_empty() && day == today {
            let all = self.cals.events.borrow();
            let mut nxt: Vec<&Event> = all.iter().filter(|e| !e.all_day() && e.start_ts() as f64 > now).collect();
            nxt.extend(all.iter().filter(|e| matches!(e.start, T::Day(d) if d > today)));
            nxt.sort_by_key(|e| e.start_ts());
            if let Some(e) = nxt.first() {
                let d = match e.start {
                    T::Day(d) => d,
                    T::At(t) => when::local_day(t),
                };
                heading = Some(if d == today + 1 { "Tomorrow".to_string() } else { when::fmt_day("%a %-d %b", d) });
                shown = vec![(*e).clone()];
            }
        }
        if self.cals.feeds().is_empty() && self.cals.events.borrow().is_empty() {
            self.add_note("No calendars yet.\nRight-click › Add Calendar…", false);
            self.evbox.show_all();
            return;
        }
        if let Some(h) = &heading {
            self.add_note("No more events today", true);
            let l = label(&h.to_uppercase(), Some(0.0), &["tiny", "dim"]);
            l.set_margin_top(2);
            self.evbox.pack_start(&l, false, false, 0);
        } else if shown.is_empty() {
            self.add_note(if day != today { "No events" } else { "No more events today" }, true);
        }
        for e in &shown {
            let r = self.event_row(e, now);
            self.evbox.pack_start(&r, false, false, 0);
        }
        let more = evs.len() as i64 - shown.len() as i64;
        if more > 0 {
            let m = label(&format!("{more} more event{}", if more > 1 { "s" } else { "" }), Some(0.0), &["tiny", "dim"]);
            self.evbox.pack_start(&m, false, false, 0);
        }
        self.evbox.show_all();
    }

    fn add_note(&self, text: &str, dim: bool) {
        let l = label(text, Some(0.0), &["small"]);
        if dim {
            add_class(&l, &["dim"]);
        }
        l.set_line_wrap(true);
        self.evbox.pack_start(&l, false, false, 0);
    }

    fn event_row(&self, e: &Event, now: f64) -> gtk::EventBox {
        let eb = gtk::EventBox::new();
        eb.set_visible_window(false);
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let bar = gtk::DrawingArea::new();
        bar.set_size_request(3, -1);
        let (r, g, b) = rgba(&e.color);
        bar.connect_draw(move |w, cr| {
            rounded(cr, 0.0, 0.0, w.allocated_width() as f64, w.allocated_height() as f64, 1.5);
            cr.set_source_rgba(r, g, b, 1.0);
            let _ = cr.fill();
            glib::Propagation::Proceed
        });
        bx.pack_start(&bar, false, false, 0);
        let texts = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let t = label(&e.title, Some(0.0), &["ev-title"]);
        t.set_ellipsize(pango::EllipsizeMode::End);
        t.set_max_width_chars(16);
        texts.pack_start(&t, false, false, 0);
        let (s, en) = (e.start_ts(), e.end_ts());
        let when_text = if e.all_day() {
            "All day".to_string()
        } else if s as f64 <= now && now < en as f64 {
            format!("Now · until {}", when::fmt_ts("%-I:%M %p", en))
        } else if when::local_day(s) == when::local_day(en) {
            format!("{} – {}", when::fmt_ts("%-I:%M", s), when::fmt_ts("%-I:%M %p", en))
        } else {
            when::fmt_ts("%-I:%M %p", s)
        };
        let tl = label(&when_text, Some(0.0), &["ev-time"]);
        texts.pack_start(&tl, false, false, 0);
        bx.pack_start(&texts, true, true, 0);
        if !e.link.is_empty() && !e.all_day() && (s - 15 * 60) as f64 <= now && now < en as f64 {
            let j = gtk::Button::with_label("Join");
            add_class(&j, &["join"]);
            j.set_valign(gtk::Align::Center);
            j.set_focus_on_click(false);
            let link = e.link.clone();
            j.connect_clicked(move |_| open_uri(&link));
            bx.pack_end(&j, false, false, 0);
        }
        eb.add(&bx);
        let mut tip = vec![e.title.clone(), if e.all_day() {
            "All day".to_string()
        } else {
            format!("{} – {}", when::fmt_ts("%a %-d %b, %-I:%M %p", s), when::fmt_ts("%-I:%M %p", en))
        }];
        if !e.location.is_empty() {
            tip.push(e.location.chars().take(120).collect());
        }
        if !e.cal.is_empty() {
            tip.push(e.cal.clone());
        }
        if !e.link.is_empty() {
            tip.push("Click to join the meeting".into());
        }
        eb.set_tooltip_text(Some(&tip.join("\n")));
        let card = self.card.clone();
        let e = e.clone();
        let cals = Rc::downgrade(&self.cals);
        eb.connect_button_release_event(move |_, ev| {
            let Some(card) = card.upgrade() else { return glib::Propagation::Proceed };
            if !card.clicked() {
                return glib::Propagation::Proceed;
            }
            if ev.button() == 1 && !e.link.is_empty() {
                open_uri(&e.link);
                return glib::Propagation::Stop;
            }
            if let (3, Some(id)) = (ev.button(), &e.local_id) {
                let menu = gtk::Menu::new();
                let mi = gtk::MenuItem::with_label(&format!("Delete \"{}\"", e.title));
                let (id, cals) = (id.clone(), cals.clone());
                mi.connect_activate(move |_| {
                    if let Some(c) = cals.upgrade() {
                        delete_local(&c, &id);
                    }
                });
                menu.append(&mi);
                menu.show_all();
                super::attach_menu(&menu, &card.win);
                menu.popup_at_pointer(Some(ev));
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        eb
    }

    fn fill_month(&self, today: i32) {
        for c in self.grid.children() {
            unsafe { c.destroy() };
        }
        self.month.set_text(&when::fmt_day("%B", today).to_uppercase());
        for (i, n) in ["S", "M", "T", "W", "T", "F", "S"].iter().enumerate() {
            let l = label(n, None, &["dow"]);
            self.grid.attach(&l, i as i32, 0, 1, 1);
        }
        let marks = self.cals.days_with_events();
        // weeks start on Sunday, as in macOS (US)
        let (y, m, _) = when::ymd(today);
        let first = when::days(y, m, 1);
        let last = first + when::month_len(y, m) as i32 - 1;
        let start = first - ((when::weekday(first) + 1) % 7) as i32;
        let end = last + (6 - (when::weekday(last) + 1) % 7) as i32;
        let picked = self.picked.get();
        for d in start..=end {
            let (r, ci) = ((d - start) / 7, (d - start) % 7);
            let eb = gtk::EventBox::new();
            eb.set_visible_window(false);
            let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
            let l = gtk::Label::new(Some(&when::ymd(d).2.to_string()));
            l.set_halign(gtk::Align::Center);
            add_class(&l, &["day"]);
            if when::ymd(d).1 != m {
                add_class(&l, &["other"]);
            }
            if d == today {
                add_class(&l, &["today"]);
            } else if Some(d) == picked {
                add_class(&l, &["picked"]);
            }
            bx.pack_start(&l, false, false, 0);
            let dot = gtk::DrawingArea::new();
            dot.set_size_request(-1, 4);
            if let (Some(c), false) = (marks.get(&d), d == today) {
                let (r, g, b) = rgba(c);
                dot.connect_draw(move |w, cr| {
                    cr.arc(w.allocated_width() as f64 / 2.0, 2.0, 1.6, 0.0, 6.3);
                    cr.set_source_rgba(r, g, b, 1.0);
                    let _ = cr.fill();
                    glib::Propagation::Proceed
                });
            }
            bx.pack_start(&dot, false, false, 0);
            eb.add(&bx);
            let card = self.card.clone();
            eb.connect_button_release_event(move |_, ev| {
                if ev.button() == 1 && card.upgrade().is_some_and(|c| c.clicked()) {
                    if let Some(me) = widget_of(&card) {
                        me.pick(d);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            self.grid.attach(&eb, ci, r + 1, 1, 1);
        }
        self.grid.show_all();
    }

    /// Show a day's events for a while; click it again (or today) to go back.
    fn pick(self: &Rc<Self>, d: i32) {
        let today = when::today();
        self.picked.set(if Some(d) == self.picked.get() || d == today { None } else { Some(d) });
        if let Some(id) = self.picked_timer.take() {
            id.remove();
        }
        if self.picked.get().is_some() {
            let w = Rc::downgrade(self);
            let id = glib::timeout_add_seconds_local_once(20, move || {
                if let Some(me) = w.upgrade() {
                    me.picked_timer.replace(None);
                    me.picked.set(None);
                    me.refresh();
                }
            });
            self.picked_timer.replace(Some(id));
        }
        self.refresh();
    }

    // menu and dialogs
    fn dialog(title: &str, buttons: &[(&str, gtk::ResponseType)]) -> (gtk::Dialog, gtk::Box) {
        let d = gtk::Dialog::new();
        d.set_title(title);
        add_class(&d, &["dw"]);
        d.set_icon_name(Some("x-office-calendar"));
        for (text, r) in buttons {
            d.add_button(text, *r);
        }
        let bx = d.content_area();
        (d, bx)
    }

    fn add_calendar(self: &Rc<Self>) {
        use gtk::ResponseType as R;
        let (d, bx) = Self::dialog("Add Calendar", &[("Cancel", R::Cancel), ("Add", R::Ok)]);
        d.set_modal(false);
        d.set_default_response(R::Ok);
        bx.set_spacing(8);
        margins(&bx, 16);
        let info = label("", Some(0.0), &[]);
        info.set_line_wrap(true);
        info.set_max_width_chars(60);
        info.set_markup(
            "Paste the calendar's <b>iCal (.ics) link</b>. Your meetings then show in the widget, \
             refreshed every 15 minutes.\n\n\
             <b>Outlook / Microsoft 365 / Teams:</b> outlook.office.com › Settings › Calendar › \
             Shared calendars › Publish a calendar › choose \"Can view all details\" › copy the <i>ICS</i> link.\n\
             <b>Google Calendar:</b> calendar.google.com › Settings › your calendar › \
             \"Secret address in iCal format\".\n\
             <b>Apple iCloud:</b> Calendar › share the calendar as Public Calendar › copy the link.\n\n\
             Keep these links private: anyone who has one can read that calendar.");
        bx.pack_start(&info, false, false, 0);
        let url = gtk::Entry::new();
        url.set_placeholder_text(Some("https://… .ics  or  webcal://…"));
        url.set_activates_default(true);
        let name = gtk::Entry::new();
        name.set_placeholder_text(Some("Name (e.g. Work)"));
        name.set_activates_default(true);
        bx.pack_start(&url, false, false, 0);
        bx.pack_start(&name, false, false, 0);
        let status = label("", Some(0.0), &[]);
        bx.pack_start(&status, false, false, 0);
        d.show_all();

        let w = Rc::downgrade(self);
        d.connect_response(move |dlg, r| {
            if r != R::Ok {
                unsafe { dlg.destroy() };
                return;
            }
            let link = url.text().trim().to_string();
            if !regex::Regex::new("^(https?|webcals?)://").unwrap().is_match(&link) {
                status.set_markup(&red_markup("That is not a web link."));
                return;
            }
            status.set_text("Checking the link…");
            dlg.set_response_sensitive(R::Ok, false);
            let (dlg, status, name, w) = (dlg.clone(), status.clone(), name.clone(), w.clone());
            let l = link.clone();
            bg(move || fetch(&l), move |res| {
                dlg.set_response_sensitive(R::Ok, true);
                let text = match res {
                    Ok(t) => t,
                    Err(e) => {
                        status.set_markup(&red_markup(&format!("Could not load it: {}", glib::markup_escape_text(&e))));
                        return;
                    }
                };
                if let Some(me) = w.upgrade() {
                    me.cals.add_feed(&link, name.text().trim());
                    app().save_conf();
                    me.cals.set_text(&link, text);
                    me.cals.refresh(Some(&link));
                }
                unsafe { dlg.destroy() };
            });
        });
    }

    fn manage(self: &Rc<Self>) {
        let (d, bx) = Self::dialog("Calendars", &[("Close", gtk::ResponseType::Close)]);
        d.set_default_size(460, -1);
        margins(&bx, 14);
        bx.set_spacing(6);
        let lb = gtk::ListBox::new();
        lb.set_selection_mode(gtk::SelectionMode::None);
        bx.pack_start(&lb, true, true, 0);
        fill_manage(&lb, &self.cals);
        let add = gtk::Button::with_label("Add Calendar…");
        let w = Rc::downgrade(self);
        let dd = d.clone();
        add.connect_clicked(move |_| {
            unsafe { dd.destroy() };
            if let Some(me) = w.upgrade() {
                me.add_calendar();
            }
        });
        bx.pack_start(&add, false, false, 0);
        d.connect_response(|dlg, _| unsafe { dlg.destroy() });
        d.show_all();
    }

    fn new_event(self: &Rc<Self>) {
        use gtk::ResponseType as R;
        let (d, bx) = Self::dialog("New Event", &[("Cancel", R::Cancel), ("Add", R::Ok)]);
        d.set_default_response(R::Ok);
        margins(&bx, 16);
        let g = gtk::Grid::new();
        g.set_row_spacing(8);
        g.set_column_spacing(10);
        bx.pack_start(&g, true, true, 0);
        let entry = |text: &str, placeholder: &str| {
            let e = gtk::Entry::new();
            if !text.is_empty() {
                e.set_text(text);
            }
            if !placeholder.is_empty() {
                e.set_placeholder_text(Some(placeholder));
            }
            e.set_activates_default(true);
            e
        };
        let title = entry("", "Title");
        title.set_hexpand(true);
        let day = self.picked.get().unwrap_or_else(when::today);
        let date = entry(&when::iso_day(day), "");
        let next = when::now() as i64 + 3600;
        let next = next - (when::local(next).1 as i64 % 3600); // the hour after this one
        let start = entry(&when::fmt_ts("%H:%M", next), "");
        start.set_width_chars(6);
        let end = entry(&when::fmt_ts("%H:%M", next + 3600), "");
        end.set_width_chars(6);
        let allday = gtk::CheckButton::with_label("All day");
        let loc = entry("", "Location or meeting link (optional)");
        let times = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        times.pack_start(&start, false, false, 0);
        times.pack_start(&gtk::Label::new(Some("to")), false, false, 0);
        times.pack_start(&end, false, false, 0);
        times.pack_start(&allday, false, false, 6);
        let (s2, e2) = (start.clone(), end.clone());
        allday.connect_toggled(move |b| {
            s2.set_sensitive(!b.is_active());
            e2.set_sensitive(!b.is_active());
        });
        let rows: [(&str, gtk::Widget); 4] = [("Title", title.clone().upcast()), ("Date", date.clone().upcast()),
                                              ("Time", times.upcast()), ("Where", loc.clone().upcast())];
        for (r, (lbl, w)) in rows.iter().enumerate() {
            g.attach(&label(lbl, Some(1.0), &[]), 0, r as i32, 1, 1);
            g.attach(w, 1, r as i32, 1, 1);
        }
        let msg = label("", Some(0.0), &[]);
        bx.pack_start(&msg, false, false, 6);
        d.show_all();

        let cals = Rc::downgrade(&self.cals);
        d.connect_response(move |dlg, r| {
            if r != R::Ok {
                unsafe { dlg.destroy() };
                return;
            }
            let zfill = |s: String| if s.chars().count() < 5 { format!("{}{s}", "0".repeat(5 - s.chars().count())) } else { s };
            let parsed = (|| -> Option<(i64, i64)> {
                let day = when::parse_iso_day(date.text().trim())?;
                if allday.is_active() {
                    let s = when::local_ts(day, 0);
                    Some((s, s))
                } else {
                    let st = when::parse_iso_time(&zfill(start.text().trim().to_string()))?;
                    let et = when::parse_iso_time(&zfill(end.text().trim().to_string()))?;
                    let s = when::local_ts(day, st);
                    let mut e = when::local_ts(day, et);
                    if et <= st {
                        e = when::local_ts(day + 1, et);
                    }
                    Some((s, e))
                }
            })();
            let Some((s, e)) = parsed else {
                msg.set_markup(&red_markup("Date is YYYY-MM-DD, times are HH:MM."));
                return;
            };
            let mut evs = match crate::pyjson::load(&events_path(), json!([])) {
                Value::Array(a) => a,
                _ => vec![],
            };
            let id = super::sha1(&crate::pyjson::float(when::now()))
                .map(|g| g.to_string())
                .unwrap_or_default();
            evs.push(json!({"id": &id[..12.min(id.len())], "title": title.text().trim(), "all_day": allday.is_active(),
                            "start": when::iso_local(s), "end": when::iso_local(e), "location": loc.text().trim()}));
            if let Err(err) = save_json(&events_path(), &Value::Array(evs)) {
                eprintln!("desktop-widgets: could not save the event: {err}");
            }
            if let Some(c) = cals.upgrade() {
                c.rebuild();
            }
            unsafe { dlg.destroy() };
        });
    }
}

fn widget_of(card: &Weak<Card>) -> Option<Rc<CalendarWidget>> {
    let card = card.upgrade()?;
    let inner = card.inner.borrow().clone()?;
    inner.downcast::<CalendarWidget>().ok()
}

fn fill_manage(lb: &gtk::ListBox, cals: &Rc<Calendars>) {
    for c in lb.children() {
        unsafe { c.destroy() };
    }
    let feeds = cals.feeds();
    if feeds.is_empty() {
        let l = gtk::Label::new(Some("No calendars added yet."));
        margins(&l, 10);
        lb.add(&l);
    }
    for c in feeds {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        margins(&row, 6);
        let dot = gtk::Label::new(None);
        dot.set_markup(&format!("<span foreground=\"{}\">●</span>", c.color));
        row.pack_start(&dot, false, false, 0);
        let err = cals.errors.borrow().get(&c.url).cloned();
        let l = label("", Some(0.0), &[]);
        let mut m = format!("<b>{}</b>", glib::markup_escape_text(&c.name));
        if let Some(err) = err {
            m += &format!("\n<span size=\"small\" foreground=\"#FF3B30\">{}</span>", glib::markup_escape_text(&err));
        }
        l.set_markup(&m);
        row.pack_start(&l, true, true, 0);
        let rm = gtk::Button::from_icon_name(Some("user-trash-symbolic"), gtk::IconSize::Button);
        rm.set_tooltip_text(Some("Remove this calendar"));
        let (lb2, cals2, url) = (lb.clone(), Rc::downgrade(cals), c.url.clone());
        rm.connect_clicked(move |_| {
            if let Some(cals) = cals2.upgrade() {
                cals.remove_feed(&url);
                app().save_conf();
                cals.rebuild();
                fill_manage(&lb2, &cals);
            }
        });
        row.pack_end(&rm, false, false, 0);
        lb.add(&row);
    }
    lb.show_all();
}

fn delete_local(cals: &Calendars, id: &str) {
    let evs = match crate::pyjson::load(&events_path(), json!([])) {
        Value::Array(a) => a,
        _ => vec![],
    };
    let keep: Vec<Value> = evs.into_iter().filter(|e| e.get("id").and_then(Value::as_str) != Some(id)).collect();
    if let Err(e) = save_json(&events_path(), &Value::Array(keep)) {
        eprintln!("desktop-widgets: could not save the events: {e}");
    }
    cals.rebuild();
}
