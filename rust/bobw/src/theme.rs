//! Light and dark mode, and symbolic icons drawn in the colour the top bar wants.

use std::cell::RefCell;
use std::collections::HashMap;

use gtk::prelude::*;

/// Dark mode is on when the GTK theme's name has "Dark" in it (WhiteSur-Dark).
pub fn is_dark() -> bool {
    gtk::Settings::default()
        .and_then(|s| s.gtk_theme_name())
        .map(|n| n.contains("Dark"))
        .unwrap_or(false)
}

thread_local! {
    static PIXBUFS: RefCell<HashMap<(String, i32, bool), Option<gdk::gdk_pixbuf::Pixbuf>>> =
        RefCell::new(HashMap::new());
}

/// A symbolic icon at `size` pixels, white in dark mode and #1d1d1f in light mode
/// (cached per name, size and mode, as cc-tray did).
pub fn symbolic_pixbuf(name: &str, size: i32) -> Option<gdk::gdk_pixbuf::Pixbuf> {
    let dark = is_dark();
    let key = (name.to_string(), size, dark);
    if let Some(pb) = PIXBUFS.with(|c| c.borrow().get(&key).cloned()) {
        return pb;
    }
    let theme = gtk::IconTheme::default()?;
    let info = theme
        .lookup_icon(name, size, gtk::IconLookupFlags::FORCE_SIZE)
        .or_else(|| theme.lookup_icon("image-missing", size, gtk::IconLookupFlags::empty()));
    let pb = info.and_then(|info| {
        let fg = gdk::RGBA::parse(if dark { "#ffffff" } else { "#1d1d1f" }).ok()?;
        match info.load_symbolic(&fg, None, None, None) {
            Ok((pb, _)) => Some(pb),
            Err(_) => info.load_icon().ok(),
        }
    });
    PIXBUFS.with(|c| c.borrow_mut().insert(key, pb.clone()));
    pb
}
