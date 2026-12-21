//! Link to the top-bar island (mac-island) in another process.
//!
//! Same as `Link` in mac-island: org.gtk.Actions `Activate` on /local/bobw/Island with the
//! actions "level" (sds: kind, value, icon) and "announce" (ssss: icon, colour, title, body).
//! `level` and `announce` say false when no island runs (show it yourself then).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use glib::{ToVariant, Variant};

use crate::paths;

pub const APP_ID: &str = "local.bobw.Island";
pub const PATH: &str = "/local/bobw/Island";

pub struct Link {
    up: Arc<AtomicBool>,
    bus: gio::DBusConnection,
}

impl Link {
    /// None when mac-island is not installed, or there is no session bus.
    pub fn new() -> Option<Link> {
        if !paths::helper("mac-island").exists() {
            return None;
        }
        let bus = match gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
            Ok(b) => b,
            Err(e) => {
                crate::warn!("no island link: {e}");
                return None;
            }
        };
        let up = Arc::new(AtomicBool::new(false));
        let (a, v) = (up.clone(), up.clone());
        // watched for the life of the program, as in Python
        gio::bus_watch_name_on_connection(
            &bus,
            APP_ID,
            gio::BusNameWatcherFlags::NONE,
            move |_, _, _| a.store(true, Ordering::SeqCst),
            move |_, _| v.store(false, Ordering::SeqCst),
        );
        Some(Link { up, bus })
    }

    fn call(&self, action: &str, param: Variant) -> bool {
        if !self.up.load(Ordering::SeqCst) {
            return false;
        }
        let args = (action, vec![param], HashMap::<String, Variant>::new()).to_variant();
        self.bus.call(
            Some(APP_ID),
            PATH,
            "org.gtk.Actions",
            "Activate",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
            |_| {},
        );
        true
    }

    pub fn level(&self, kind: &str, value: f64, icon_name: Option<&str>) -> bool {
        self.call("level", (kind, value, icon_name.unwrap_or("")).to_variant())
    }

    pub fn announce(&self, icon_name: &str, colour: &str, title: &str, body: &str) -> bool {
        self.call("announce", (icon_name, colour, title, body).to_variant())
    }
}
