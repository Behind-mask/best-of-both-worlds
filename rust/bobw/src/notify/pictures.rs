//! Pictures and text for the banners.

use gdk::gdk_pixbuf::{Colorspace, InterpType, Pixbuf};
use gdk::prelude::*;
use gtk::cairo;
use gtk::prelude::*;

pub fn rounded(ctx: &cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    ctx.new_sub_path();
    ctx.arc(x + w - r, y + r, r, -1.5708, 0.0);
    ctx.arc(x + w - r, y + h - r, r, 0.0, 1.5708);
    ctx.arc(x + r, y + h - r, r, 1.5708, 3.1416);
    ctx.arc(x + r, y + r, r, 3.1416, 4.7124);
    ctx.close_path();
}

fn round_half_even(v: f64) -> i32 {
    v.round_ties_even() as i32
}

/// Pixbuf fitted into a size x size square with rounded corners.
pub fn picture(pixbuf: &Pixbuf, size: i32, radius: f64) -> gtk::Image {
    let s = size as f64;
    let scale = (s / pixbuf.width() as f64).max(s / pixbuf.height() as f64);
    let w = round_half_even(pixbuf.width() as f64 * scale).max(1);
    let h = round_half_even(pixbuf.height() as f64 * scale).max(1);
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size).expect("surface");
    if let (Ok(ctx), Some(scaled)) = (cairo::Context::new(&surface), pixbuf.scale_simple(w, h, InterpType::Hyper)) {
        rounded(&ctx, 0.0, 0.0, s, s, radius);
        ctx.clip();
        ctx.set_source_pixbuf(&scaled, (size - w) as f64 / 2.0, (size - h) as f64 / 2.0);
        let _ = ctx.paint();
    }
    gtk::Image::from_surface(Some(&surface))
}

/// White symbolic icon on a coloured rounded square, like a macOS app icon.
pub fn tile(icon_name: &str, colour: &str, size: i32) -> gtk::Image {
    let s = size as f64;
    let surface = cairo::ImageSurface::create(cairo::Format::ARgb32, size, size).expect("surface");
    if let Ok(ctx) = cairo::Context::new(&surface) {
        let c = gdk::RGBA::parse(colour).unwrap_or(gdk::RGBA::BLACK);
        rounded(&ctx, 0.0, 0.0, s, s, s * 0.24);
        ctx.set_source_rgb(c.red(), c.green(), c.blue());
        let _ = ctx.fill();
        let inner = (s * 0.6) as i32;
        // the first of the two the theme has (gtk_icon_theme_choose_icon)
        let info = gtk::IconTheme::default().and_then(|t| {
            [icon_name, "dialog-information-symbolic"]
                .iter()
                .find_map(|n| t.lookup_icon(n, inner, gtk::IconLookupFlags::FORCE_SIZE))
        });
        if let Some(info) = info {
            let white = gdk::RGBA::WHITE;
            if let Ok((pb, _)) = info.load_symbolic(&white, Some(&white), Some(&white), Some(&white)) {
                ctx.set_source_pixbuf(&pb, (size - pb.width()) as f64 / 2.0, (size - pb.height()) as f64 / 2.0);
                let _ = ctx.paint();
            }
        }
    }
    gtk::Image::from_surface(Some(&surface))
}

/// A pixbuf from a path, file:// URI or icon-theme name; None if not found.
pub fn load_pixbuf(name: &str) -> Option<Pixbuf> {
    if name.is_empty() {
        return None;
    }
    let name = if name.starts_with("file://") {
        glib::filename_from_uri(name).ok()?.0.to_string_lossy().into_owned()
    } else {
        name.to_string()
    };
    if name.starts_with('/') {
        return Pixbuf::from_file_at_size(&name, 128, 128).ok();
    }
    let theme = gtk::IconTheme::default()?;
    if theme.has_icon(&name) {
        return theme.load_icon(&name, 64, gtk::IconLookupFlags::FORCE_SIZE).ok().flatten();
    }
    None
}

/// The image-data hint: (width, height, rowstride, has alpha, bits, channels, data).
pub fn hint_pixbuf(data: &glib::Variant) -> Option<Pixbuf> {
    let parsed = data.get::<(i32, i32, i32, bool, i32, i32, Vec<u8>)>();
    let Some((w, h, stride, alpha, bits, _channels, raw)) = parsed else {
        crate::notify::log("bad image-data");
        return None;
    };
    let needed = (h.max(1) as usize - 1) * stride.max(0) as usize
        + w.max(0) as usize * ((if alpha { 4 } else { 3 }) * bits.max(0) as usize).div_ceil(8);
    if w <= 0 || h <= 0 || bits != 8 || raw.len() < needed {
        crate::notify::log("bad image-data");
        return None;
    }
    Some(Pixbuf::from_bytes(&glib::Bytes::from_owned(raw), Colorspace::Rgb, alpha, bits, w, h, stride))
}

/// The app's own icon, from its .desktop file or its name.
pub fn app_pixbuf(desktop_entry: &str, app_name: &str) -> Option<Pixbuf> {
    let lowered = app_name.to_lowercase().replace(' ', "-");
    for key in [desktop_entry, app_name, lowered.as_str()] {
        if key.is_empty() {
            continue;
        }
        if let Some(info) = gio::DesktopAppInfo::new(&format!("{key}.desktop")) {
            if let Some(icon) = info.icon() {
                if let Some(found) = gtk::IconTheme::default()
                    .and_then(|t| t.lookup_by_gicon(&icon, 64, gtk::IconLookupFlags::FORCE_SIZE))
                {
                    if let Ok(pb) = found.load_icon() {
                        return Some(pb);
                    }
                }
            }
        }
        if let Some(pb) = load_pixbuf(key) {
            return Some(pb);
        }
    }
    None
}

/// Browsers put the website address as the first line; take it off.
pub fn split_origin(body: &str) -> (Option<String>, String) {
    thread_local! {
        static ORIGIN: regex::Regex = regex::Regex::new(
            r#"\A\s*(?:<a href="https?://([^/"]+)[^"]*">[^<]*</a>|((?:[\w-]+\.)+[a-z]{2,}(?::\d+)?|localhost:\d+))[ \t]*(?:\n+|\z)"#,
        ).unwrap();
    }
    ORIGIN.with(|re| match re.captures(body) {
        Some(c) => {
            let host = c.get(1).or_else(|| c.get(2)).map(|m| m.as_str().to_string());
            (host, body[c.get(0).unwrap().end()..].to_string())
        }
        None => (None, body.to_string()),
    })
}

/// The body as Pango markup: links and images out, <br> as new lines; plain text when the
/// app's markup can't be read.
pub fn markup(text: &str) -> String {
    thread_local! {
        static IMG: regex::Regex = regex::Regex::new(r"<img[^>]*>").unwrap();
        static A: regex::Regex = regex::Regex::new(r"</?a\b[^>]*>").unwrap();
    }
    let t = IMG.with(|re| re.replace_all(text, "").into_owned());
    let t = A.with(|re| re.replace_all(&t, "").into_owned());
    let t = t.replace("<br>", "\n").replace("<br/>", "\n");
    let t = t.trim().to_string();
    if pango::parse_markup(&t, '\0').is_ok() {
        t
    } else {
        glib::markup_escape_text(&html_escape::decode_html_entities(&t)).to_string()
    }
}

/// A label like the Python one: left aligned, ellipsized, `chars` wide, up to `lines` lines.
pub fn label(text: &str, css: &str, lines: i32, use_markup: bool, chars: i32) -> gtk::Label {
    let w = gtk::Label::new(None);
    w.set_xalign(0.0);
    if use_markup {
        w.set_markup(text);
    } else {
        w.set_text(text);
    }
    w.style_context().add_class(css);
    w.set_ellipsize(pango::EllipsizeMode::End);
    w.set_width_chars(chars);
    w.set_max_width_chars(chars);
    if lines > 1 {
        w.set_line_wrap(true);
        w.set_line_wrap_mode(pango::WrapMode::WordChar);
        w.set_lines(lines);
    }
    w
}

pub fn play(name: &str) {
    let path = format!("/usr/share/sounds/freedesktop/stereo/{name}.oga");
    if let Err(e) = gio::Subprocess::newv(
        &[std::ffi::OsStr::new("paplay"), std::ffi::OsStr::new(&path)],
        gio::SubprocessFlags::STDERR_SILENCE,
    ) {
        crate::notify::log(&format!("no sound {e}"));
    }
}
