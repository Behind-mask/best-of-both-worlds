//! Drawing helpers for the island: rounded shapes, one-colour icons, text.

use std::cell::RefCell;
use std::collections::HashMap;
use std::f64::consts::PI;

use gdk::gdk_pixbuf::Pixbuf;
use gdk::prelude::*;
use gtk::cairo;
use gtk::prelude::*;

pub type Rgb = (f64, f64, f64);

pub const FONT: &str = "Inter, Roboto, sans-serif";
pub const WHITE: Rgb = (1.0, 1.0, 1.0);
pub const DIM: Rgb = (0.63, 0.63, 0.65);
pub const ORANGE: Rgb = (1.0, 0.62, 0.04);
pub const GREEN: Rgb = (0.19, 0.82, 0.35);
pub const GREY: Rgb = (0.25, 0.25, 0.27);
pub const BLACK: Rgb = (0.0, 0.0, 0.0);

pub fn rounded(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

/// "#rrggbb" as 0..1 values (blue when it can't be read).
pub fn hex_rgb(s: &str) -> Rgb {
    let s = if s.is_empty() { "#0a84ff" } else { s };
    let s = s.trim_start_matches('#');
    let part = |i: usize| s.get(i..i + 2).and_then(|p| u8::from_str_radix(p, 16).ok());
    match (part(0), part(2), part(4)) {
        (Some(r), Some(g), Some(b)) => (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0),
        _ => (0x0a as f64 / 255.0, 0x84 as f64 / 255.0, 1.0),
    }
}

thread_local! {
    static ICONS: RefCell<HashMap<(String, i32, [u64; 3]), Option<Pixbuf>>> = RefCell::new(HashMap::new());
}

/// A symbolic icon drawn in one colour (None when the theme has nothing by that name).
pub fn icon(name: &str, size: i32, rgb: Rgb) -> Option<Pixbuf> {
    let key = (name.to_string(), size, [rgb.0.to_bits(), rgb.1.to_bits(), rgb.2.to_bits()]);
    if let Some(pb) = ICONS.with(|c| c.borrow().get(&key).cloned()) {
        return pb;
    }
    let theme = gtk::IconTheme::default();
    let info = theme.and_then(|t| {
        [name.to_string(), name.replace("-symbolic", "")]
            .iter()
            .find_map(|n| t.lookup_icon(n, size, gtk::IconLookupFlags::FORCE_SIZE))
    });
    let pb = info.and_then(|info| {
        let fg = gdk::RGBA::new(rgb.0, rgb.1, rgb.2, 1.0);
        match info.load_symbolic(&fg, None, None, None) {
            Ok((pb, _)) => Some(pb),
            Err(_) => info.load_icon().ok(),
        }
    });
    ICONS.with(|c| c.borrow_mut().insert(key, pb.clone()));
    pb
}

pub fn paint_icon(cr: &cairo::Context, name: &str, x: f64, y: f64, size: i32, rgb: Rgb, alpha: f64) {
    if let Some(pb) = icon(name, size, rgb) {
        cr.set_source_pixbuf(&pb, x, y);
        let _ = cr.paint_with_alpha(alpha);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Align {
    Left,
    Right,
    Center,
}

/// Draw one line of text with its top at y. Returns its width.
#[allow(clippy::too_many_arguments)]
pub fn text(cr: &cairo::Context, s: &str, x: f64, y: f64, size: f64, bold: bool, rgb: Rgb, alpha: f64,
            width: Option<f64>, align: Align) -> f64 {
    let layout = pangocairo::functions::create_layout(cr);
    let mut fd = pango::FontDescription::from_string(FONT);
    fd.set_absolute_size(size * pango::SCALE as f64 * 96.0 / 72.0);
    fd.set_weight(if bold { pango::Weight::Semibold } else { pango::Weight::Normal });
    layout.set_font_description(Some(&fd));
    layout.set_text(s);
    if let Some(w) = width.filter(|w| *w != 0.0) {
        layout.set_width((w * pango::SCALE as f64) as i32);
        layout.set_ellipsize(pango::EllipsizeMode::End);
    }
    let (w, _h) = layout.pixel_size();
    let x = match align {
        Align::Right => x - w as f64,
        Align::Center => x - w as f64 / 2.0,
        Align::Left => x,
    };
    cr.move_to(x, y);
    cr.set_source_rgba(rgb.0, rgb.1, rgb.2, alpha);
    pangocairo::functions::show_layout(cr, &layout);
    w as f64
}

pub fn text_width(s: &str, size: f64, bold: bool) -> f64 {
    let Ok(surf) = cairo::ImageSurface::create(cairo::Format::ARgb32, 1, 1) else { return 0.0 };
    let Ok(cr) = cairo::Context::new(&surf) else { return 0.0 };
    text(&cr, s, 0.0, 0.0, size, bold, WHITE, 0.0, None, Align::Left)
}

pub fn mmss(seconds: f64) -> String {
    let s = seconds.max(0.0) as i64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Local time of a Unix time, in a strftime-style format.
pub fn local_time(t: f64, fmt: &str) -> String {
    glib::DateTime::from_unix_local(t.floor() as i64)
        .ok()
        .and_then(|d| d.format(fmt).ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}
