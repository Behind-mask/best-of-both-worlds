//! Small widgets the pages share: labels, the rounded groups of rows, the round badges.

use gtk::prelude::*;
use gtk::{gdk, glib};

/// A label aligned left with one style class
pub fn label(text: &str, cls: &str) -> gtk::Label {
    let lb = gtk::Label::new(Some(text));
    lb.set_xalign(0.0);
    lb.style_context().add_class(cls);
    lb
}

/// A rounded box of rows with thin lines between them (macOS grouped list).
pub fn group(rows: &[gtk::Widget], cls: &str, sep_cls: &str) -> gtk::Box {
    let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
    bx.style_context().add_class(cls);
    for (i, r) in rows.iter().enumerate() {
        if i > 0 {
            let sep = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            sep.style_context().add_class(sep_cls);
            bx.pack_start(&sep, false, false, 0);
        }
        bx.pack_start(r, false, false, 0);
    }
    bx
}

pub fn rgba(colour: &str) -> gdk::RGBA {
    gdk::RGBA::parse(colour).unwrap_or(gdk::RGBA::BLACK)
}

/// A small round dot of one colour.
pub fn dot(colour: &str, size: i32) -> gtk::DrawingArea {
    let d = gtk::DrawingArea::new();
    let c = rgba(colour);
    d.set_size_request(size, size);
    d.set_valign(gtk::Align::Center);
    d.connect_draw(move |_, cr| {
        let r = size as f64 / 2.0;
        cr.arc(r, r, r, 0.0, 6.2832);
        cr.set_source_rgba(c.red(), c.green(), c.blue(), c.alpha());
        let _ = cr.fill();
        glib::Propagation::Proceed
    });
    d
}

/// A round coloured icon with a white symbol, like macOS uses for services.
pub fn badge(icon: &str, fallback: &str, colour: &str, size: i32) -> gtk::DrawingArea {
    let d = gtk::DrawingArea::new();
    let bg = rgba(colour);
    d.set_size_request(size, size);
    d.set_valign(gtk::Align::Center);
    let px = (size as f64 * 0.55) as i32;
    let pb = gtk::IconTheme::default().and_then(|theme| {
        let info = theme
            .lookup_icon(icon, px, gtk::IconLookupFlags::FORCE_SIZE)
            .or_else(|| theme.lookup_icon(fallback, px, gtk::IconLookupFlags::FORCE_SIZE))?;
        info.load_symbolic(&rgba("#ffffff"), None, None, None).ok().map(|(pb, _)| pb)
    });
    d.connect_draw(move |_, cr| {
        let r = size as f64 / 2.0;
        cr.arc(r, r, r, 0.0, 6.2832);
        cr.set_source_rgba(bg.red(), bg.green(), bg.blue(), bg.alpha());
        let _ = cr.fill();
        if let Some(pb) = &pb {
            cr.set_source_pixbuf(pb, (size - pb.width()) as f64 / 2.0, (size - pb.height()) as f64 / 2.0);
            let _ = cr.paint();
        }
        glib::Propagation::Proceed
    });
    d
}

/// A CSS provider for the whole screen
pub fn add_css(css: &str) {
    let prov = gtk::CssProvider::new();
    let _ = prov.load_from_data(css.as_bytes());
    if let Some(screen) = gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(&screen, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

/// Runs a command without blocking the window, its output thrown away.
pub fn run(cmd: &[&str], what: &str) {
    let args: Vec<&std::ffi::OsStr> = cmd.iter().map(std::ffi::OsStr::new).collect();
    if let Err(e) = gio::Subprocess::newv(&args, gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_SILENCE) {
        eprintln!("settings: {what}: {}", e.message());
    }
}

/// The page title row of a page with sub-pages: a back button (hidden at first) and the title.
pub fn head(back_tip: &str, title: &str, back_cls: &str, title_cls: &str) -> (gtk::Box, gtk::Button, gtk::Label) {
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let back = gtk::Button::from_icon_name(Some("go-previous-symbolic"), gtk::IconSize::Button);
    back.style_context().add_class(back_cls);
    back.set_tooltip_text(Some(back_tip));
    back.set_no_show_all(true);
    head.pack_start(&back, false, false, 0);
    let t = label(title, title_cls);
    head.pack_start(&t, false, false, 0);
    (head, back, t)
}

pub fn margins(w: &impl IsA<gtk::Widget>, tb: i32, se: i32) {
    w.set_margin_top(tb);
    w.set_margin_bottom(tb);
    w.set_margin_start(se);
    w.set_margin_end(se);
}
