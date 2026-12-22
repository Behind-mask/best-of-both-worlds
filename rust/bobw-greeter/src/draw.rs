//! The drawn parts: wallpaper, round user pictures, battery and Wi-Fi.

use crate::py;
use gtk::gdk_pixbuf::{InterpType, Pixbuf};
use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::f64::consts::PI;
use std::rc::Rc;

pub const FONT: &str = "Ubuntu Sans";

fn round(x: f64) -> i32 {
    x.round_ties_even() as i32
}

/// Wallpaper scaled to fill w x h (cropped, never stretched).
fn cover_pixbuf(path: &str, w: i32, h: i32) -> Option<Pixbuf> {
    let pb = Pixbuf::from_file(path).ok()?;
    let s = (w as f64 / pb.width() as f64).max(h as f64 / pb.height() as f64);
    let (sw, sh) = (w.max(round(pb.width() as f64 * s)), h.max(round(pb.height() as f64 * s)));
    let pb = pb.scale_simple(sw, sh, InterpType::Bilinear)?;
    Some(pb.new_subpixbuf((sw - w).div_euclid(2), (sh - h).div_euclid(2), w, h))
}

/// The lock screen picture is chosen in the Wallpaper settings (wallpaper-settings), which
/// writes it to /var/lib/bobw-greeter (owned by the user, readable by the login screen).
pub fn wallpapers() -> Vec<String> {
    let here = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_default();
    vec![
        std::env::var_os("BOBW_GREETER_WALLPAPER").map(|v| v.to_string_lossy().into_owned()).unwrap_or_default(),
        "/var/lib/bobw-greeter/wallpaper.jpg".into(),
        here.join("wallpaper.jpg").to_string_lossy().into_owned(),
        "/usr/share/backgrounds/xfce/xfce-shapes.svg".into(),
    ]
}

pub fn load_wallpaper(w: i32, h: i32) -> Option<Pixbuf> {
    wallpapers().iter().filter(|p| !p.is_empty() && std::path::Path::new(p).exists()).find_map(|p| cover_pixbuf(p, w, h))
}

pub fn symbolic(name: &str, size: i32) -> Option<Pixbuf> {
    let theme = gtk::IconTheme::default()?;
    let info = theme.lookup_icon(name, size, gtk::IconLookupFlags::FORCE_SIZE)?;
    info.load_symbolic(&gdk::RGBA::new(1.0, 1.0, 1.0, 1.0), None, None, None).ok().map(|(pb, _)| pb)
}

pub fn rounded_rect(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

/// Round user picture, or a grey monogram like macOS.
pub fn avatar(size: i32, name: &str, image: Option<&str>) -> gtk::DrawingArea {
    let da = gtk::DrawingArea::new();
    let name = if name.is_empty() { "?".to_string() } else { name.to_string() };
    da.set_size_request(size, size);
    da.set_halign(gtk::Align::Center);
    let pb = image.filter(|i| !i.is_empty() && std::path::Path::new(i).is_file()).and_then(|i| {
        let pb = Pixbuf::from_file(i).ok()?;
        let s = size as f64 / pb.width().min(pb.height()) as f64;
        pb.scale_simple(size.max(round(pb.width() as f64 * s)), size.max(round(pb.height() as f64 * s)), InterpType::Bilinear)
    });
    da.connect_draw(move |_, cr| {
        let s = size as f64;
        cr.arc(s / 2.0, s / 2.0, s / 2.0, 0.0, 2.0 * PI);
        cr.clip();
        if let Some(pb) = &pb {
            cr.set_source_pixbuf(pb, (s - pb.width() as f64) / 2.0, (s - pb.height() as f64) / 2.0);
            let _ = cr.paint();
            return glib::Propagation::Proceed;
        }
        let g = cairo::LinearGradient::new(0.0, 0.0, 0.0, s);
        g.add_color_stop_rgb(0.0, 0.66, 0.68, 0.72);
        g.add_color_stop_rgb(1.0, 0.46, 0.48, 0.53);
        let _ = cr.set_source(&g);
        let _ = cr.paint();
        let mut initials: String = py::split(&name).iter().take(2).filter_map(|p| p.chars().next()).collect::<String>().to_uppercase();
        if initials.is_empty() {
            initials = "?".into();
        }
        let lay = pangocairo::functions::create_layout(cr);
        lay.set_font_description(Some(&pango::FontDescription::from_string(&format!("{FONT} Medium {}px", (s * 0.40) as i32))));
        lay.set_text(&initials);
        let (_ink, log) = lay.pixel_extents();
        cr.set_source_rgb(1.0, 1.0, 1.0);
        cr.move_to((size - log.width()) as f64 / 2.0 - log.x() as f64, (size - log.height()) as f64 / 2.0 - log.y() as f64);
        pangocairo::functions::show_layout(cr, &lay);
        glib::Propagation::Proceed
    });
    da
}

/// Battery and Wi-Fi, top right (read from UPower / NetworkManager).
pub fn status_icons() -> gtk::DrawingArea {
    let da = gtk::DrawingArea::new();
    da.set_size_request(120, 24);
    let battery: Rc<Cell<Option<(f64, bool)>>> = Rc::default(); // (percent, charging)
    let wifi: Rc<Cell<Option<bool>>> = Rc::default(); // connected / not / no Wi-Fi
    let refresh = {
        let (da, battery, wifi) = (da.clone(), battery.clone(), wifi.clone());
        move || {
            let Ok(bus) = gio::bus_get_sync(gio::BusType::System, None::<&gio::Cancellable>) else { return };
            let prop = |name: &str, path: &str, iface: &str, prop: &str| -> Option<glib::Variant> {
                let v = bus
                    .call_sync(Some(name), path, "org.freedesktop.DBus.Properties", "Get", Some(&(iface, prop).to_variant()),
                               Some(glib::VariantTy::new("(v)").unwrap()), gio::DBusCallFlags::NONE, 800, None::<&gio::Cancellable>)
                    .ok()?;
                v.child_value(0).as_variant()
            };
            let up = ("org.freedesktop.UPower", "/org/freedesktop/UPower/devices/DisplayDevice", "org.freedesktop.UPower.Device");
            if prop(up.0, up.1, up.2, "IsPresent").is_some_and(|v| truthy(&v)) {
                let pct = prop(up.0, up.1, up.2, "Percentage").filter(truthy).and_then(|v| number(&v)).unwrap_or(0.0);
                let state = prop(up.0, up.1, up.2, "State").and_then(|v| number(&v));
                battery.set(Some((pct, matches!(state, Some(s) if s == 1.0 || s == 4.0))));
            }
            let nm = ("org.freedesktop.NetworkManager", "/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager");
            if prop(nm.0, nm.1, nm.2, "WirelessHardwareEnabled").is_some() {
                let on = prop(nm.0, nm.1, nm.2, "WirelessEnabled").is_some_and(|v| truthy(&v));
                let ctype = prop(nm.0, nm.1, nm.2, "PrimaryConnectionType").and_then(|v| v.str().map(|s| s.to_string())).unwrap_or_default();
                wifi.set(Some(on && ctype == "802-11-wireless"));
            }
            da.queue_draw();
        }
    };
    {
        let (battery, wifi) = (battery.clone(), wifi.clone());
        da.connect_draw(move |w, cr| {
            draw_status(w, cr, battery.get(), wifi.get());
            glib::Propagation::Proceed
        });
    }
    refresh();
    glib::timeout_add_seconds_local(30, move || {
        refresh();
        glib::ControlFlow::Continue
    });
    da
}

fn truthy(v: &glib::Variant) -> bool {
    if let Some(b) = v.get::<bool>() {
        return b;
    }
    if let Some(s) = v.str() {
        return !s.is_empty();
    }
    number(v).is_none_or(|n| n != 0.0)
}

fn number(v: &glib::Variant) -> Option<f64> {
    v.get::<f64>()
        .or_else(|| v.get::<u32>().map(|n| n as f64))
        .or_else(|| v.get::<i32>().map(|n| n as f64))
        .or_else(|| v.get::<u64>().map(|n| n as f64))
        .or_else(|| v.get::<i64>().map(|n| n as f64))
        .or_else(|| v.get::<u8>().map(|n| n as f64))
        .or_else(|| v.get::<bool>().map(|n| n as u8 as f64))
}

fn draw_status(w: &gtk::DrawingArea, cr: &cairo::Context, battery: Option<(f64, bool)>, wifi: Option<bool>) {
    let (width, h) = (w.allocated_width(), w.allocated_height());
    let hf = h as f64;
    let mut x = width as f64;
    cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
    if let Some((pct, charging)) = battery {
        let (bw, bh) = (25.0, 12.0);
        x -= bw + 3.0;
        let y = (hf - bh) / 2.0;
        rounded_rect(cr, x + 0.5, y + 0.5, bw - 1.0, bh - 1.0, 3.5);
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.55);
        cr.set_line_width(1.0);
        let _ = cr.stroke();
        cr.rectangle(x + bw + 0.5, y + 4.0, 1.6, bh - 8.0);
        let _ = cr.fill();
        let fill = f64::max(1.5, (bw - 4.0) * pct.min(100.0) / 100.0);
        rounded_rect(cr, x + 2.0, y + 2.0, fill, bh - 4.0, 1.8);
        if pct <= 10.0 && !charging {
            cr.set_source_rgba(1.0, 0.27, 0.23, 1.0);
        } else {
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        }
        let _ = cr.fill();
        if charging {
            // little bolt
            let (cx, cy) = (x + bw / 2.0, hf / 2.0);
            cr.move_to(cx + 1.5, cy - 6.0);
            cr.line_to(cx - 3.0, cy + 1.0);
            cr.line_to(cx, cy + 1.0);
            cr.line_to(cx - 1.5, cy + 6.0);
            cr.line_to(cx + 3.0, cy - 1.0);
            cr.line_to(cx, cy - 1.0);
            cr.close_path();
            cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
            cr.set_line_width(0.8);
            let _ = cr.stroke();
        }
        let lay = pangocairo::functions::create_layout(cr);
        lay.set_font_description(Some(&pango::FontDescription::from_string(&format!("{FONT} Semi-Bold 13px"))));
        lay.set_text(&format!("{}%", pct.round_ties_even() as i64));
        let (_i, log) = lay.pixel_extents();
        x -= log.width() as f64 + 6.0;
        cr.set_source_rgba(1.0, 1.0, 1.0, 1.0);
        cr.move_to(x, (h - log.height()) as f64 / 2.0);
        pangocairo::functions::show_layout(cr, &lay);
    }
    if let Some(on) = wifi {
        x -= 26.0;
        let (cx, cy) = (x + 10.0, hf / 2.0 + 6.0);
        cr.set_line_width(2.2);
        cr.set_line_cap(cairo::LineCap::Round);
        let a = if on { 1.0 } else { 0.35 };
        for (i, r) in [4.5, 8.5, 12.5].into_iter().enumerate() {
            if i == 0 {
                cr.move_to(cx, cy);
                cr.arc(cx, cy, r + 0.6, 225f64.to_radians(), 315f64.to_radians());
                cr.close_path();
                cr.set_source_rgba(1.0, 1.0, 1.0, a);
                let _ = cr.fill();
                continue;
            }
            cr.arc(cx, cy, r, 225f64.to_radians(), 315f64.to_radians());
            cr.set_source_rgba(1.0, 1.0, 1.0, a);
            let _ = cr.stroke();
        }
    }
}

pub fn background(w: i32, h: i32) -> gtk::DrawingArea {
    let da = gtk::DrawingArea::new();
    let pb = RefCell::new(load_wallpaper(w, h));
    da.connect_draw(move |w, cr| {
        let h = w.allocated_height() as f64;
        match &*pb.borrow() {
            Some(pb) => cr.set_source_pixbuf(pb, 0.0, 0.0),
            None => cr.set_source_rgb(0.16, 0.20, 0.30),
        }
        let _ = cr.paint();
        // soft shade at top and bottom so the white text reads on any picture
        for (y0, y1, a) in [(0.0, h * 0.42, 0.28), (h, h * 0.55, 0.38)] {
            let g = cairo::LinearGradient::new(0.0, y0, 0.0, y1);
            g.add_color_stop_rgba(0.0, 0.0, 0.0, 0.0, a);
            g.add_color_stop_rgba(1.0, 0.0, 0.0, 0.0, 0.0);
            let _ = cr.set_source(&g);
            let _ = cr.paint();
        }
        glib::Propagation::Proceed
    });
    da
}
