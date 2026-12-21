//! Timed events from the Calendar widget's calendars.
//!
//! The Calendar widget (desktop-widgets) writes the timed events of the next two days to
//! ~/.cache/desktop-widgets/upcoming.json each time it reads its calendars, and touches it
//! every 15 minutes. When that file is older than that, the widget is not running here: then
//! `desktop-widgets --upcoming` reads the calendars once and writes it (at most every 15
//! minutes), as the Python island read the calendars itself.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gio::prelude::*;

use crate::paths;

const STALE: Duration = Duration::from_secs(16 * 60);
const RETRY: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Debug)]
pub struct Event {
    pub title: String,
    pub start: f64, // Unix time
    pub end: f64,
    pub link: String,
    pub color: String,
}

pub struct Meetings {
    events: RefCell<Vec<Event>>,
    last_run: Cell<Option<SystemTime>>,
    running: Rc<Cell<bool>>,
    _monitor: Option<gio::FileMonitor>,
}

fn file() -> PathBuf {
    glib::user_cache_dir().join("desktop-widgets/upcoming.json")
}

fn read() -> Vec<Event> {
    let Ok(text) = std::fs::read_to_string(file()) else { return vec![] };
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str(&text) else { return vec![] };
    let mut out: Vec<Event> = items
        .iter()
        .filter_map(|e| {
            Some(Event {
                title: e.get("title")?.as_str().unwrap_or("").to_string(),
                start: e.get("start")?.as_f64()?,
                end: e.get("end")?.as_f64()?,
                link: e.get("link").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                color: e.get("color").and_then(|v| v.as_str()).unwrap_or("#0A84FF").to_string(),
            })
        })
        .collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    out
}

impl Meetings {
    /// `changed` is called when the list changes on disk.
    pub fn new(changed: Rc<dyn Fn()>) -> Rc<Meetings> {
        let f = gio::File::for_path(file());
        let monitor = f.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE).ok();
        let m = Rc::new(Meetings {
            events: RefCell::new(read()),
            last_run: Cell::new(None),
            running: Rc::new(Cell::new(false)),
            _monitor: monitor,
        });
        if let Some(mon) = &m._monitor {
            let w = Rc::downgrade(&m);
            mon.connect_changed(move |_, _, _, ev| {
                if matches!(ev, gio::FileMonitorEvent::ChangesDoneHint | gio::FileMonitorEvent::Created
                    | gio::FileMonitorEvent::Deleted | gio::FileMonitorEvent::MovedIn | gio::FileMonitorEvent::Renamed)
                {
                    if let Some(m) = w.upgrade() {
                        *m.events.borrow_mut() = read();
                        changed();
                    }
                }
            });
        }
        m
    }

    /// Called now and then (every 20 s): when nobody keeps the file fresh, read the calendars.
    pub fn check(&self) {
        let age = std::fs::metadata(file())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok());
        if age.is_some_and(|a| a < STALE) || self.running.get() {
            return;
        }
        if self.last_run.get().and_then(|t| t.elapsed().ok()).is_some_and(|a| a < RETRY) {
            return;
        }
        let dw = paths::helper("desktop-widgets");
        if !dw.exists() {
            return;
        }
        self.last_run.set(Some(SystemTime::now()));
        match std::process::Command::new(dw).arg("--upcoming").spawn() {
            Ok(child) => {
                self.running.set(true);
                let running = self.running.clone();
                glib::child_watch_add_local(glib::Pid(child.id() as i32), move |_, _| running.set(false));
            }
            Err(e) => crate::warn!("no calendars: {e}"),
        }
    }

    /// The next (or current) timed event in the coming 12 hours.
    pub fn next(&self, now: f64) -> Option<Event> {
        for e in self.events.borrow().iter() {
            if e.end <= now {
                continue;
            }
            if e.start > now + 12.0 * 3600.0 {
                break;
            }
            return Some(e.clone());
        }
        None
    }
}
