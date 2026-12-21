//! Now Playing: the MPRIS player to show, its song, the cover picture and a blurred copy of it.

use std::path::{Path, PathBuf};

use gdk::gdk_pixbuf::{InterpType, Pixbuf};
use gio::prelude::*;
use glib::{ToVariant, Variant};

use super::system::run;
use crate::island::lookup_value as lookup;

fn cache_dir() -> PathBuf {
    match std::env::var_os("XDG_CACHE_HOME") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => crate::paths::home().join(".cache"),
    }
    .join("control-center")
}

fn art_dir() -> PathBuf {
    cache_dir().join("art")
}

fn last_player_file() -> PathBuf {
    cache_dir().join("last-player")
}

pub struct Info {
    pub name: String,
    pub title: String,
    pub artist: String,
    pub art: String,
    pub playing: bool,
}

pub struct Media {
    bus: Option<gio::DBusConnection>,
}

impl Media {
    pub fn new() -> Media {
        Media { bus: gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok() }
    }

    fn call(&self, dest: &str, path: &str, iface: &str, method: &str, args: Option<Variant>, timeout: i32)
        -> Option<Variant> {
        self.bus.as_ref()?.call_sync(Some(dest), path, iface, method, args.as_ref(), None,
            gio::DBusCallFlags::NONE, timeout, gio::Cancellable::NONE).ok()
    }

    fn prop(&self, name: &str, prop: &str) -> Option<Variant> {
        // a busy browser can be slow to answer
        self.call(name, "/org/mpris/MediaPlayer2", "org.freedesktop.DBus.Properties", "Get",
            Some(("org.mpris.MediaPlayer2.Player", prop).to_variant()), 1500)
            .and_then(|v| v.child_value(0).as_variant())
    }

    fn status(&self, name: &str) -> Option<String> {
        self.prop(name, "PlaybackStatus").and_then(|v| v.str().map(String::from))
    }

    fn last_player(&self) -> Option<String> {
        std::fs::read_to_string(last_player_file()).ok().map(|s| s.trim().to_string())
    }

    /// The player to show: one that is playing, else the one that played last.
    pub fn player(&self) -> Option<String> {
        let names = self.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "ListNames", None, -1)?;
        let players: Vec<String> = names.child_value(0).get::<Vec<String>>().unwrap_or_default()
            .into_iter().filter(|n| n.starts_with("org.mpris.MediaPlayer2.")).collect();
        let playing: Vec<&String> = players.iter().filter(|p| self.status(p).as_deref() == Some("Playing")).collect();
        let last = self.last_player();
        if !playing.is_empty() {
            let pick = match &last {
                Some(l) if playing.contains(&l) => l.clone(),
                _ => playing[0].clone(),
            };
            if Some(&pick) != last.as_ref() {
                let f = last_player_file();
                let _ = std::fs::create_dir_all(f.parent().unwrap());
                let _ = std::fs::write(f, &pick);
            }
            return Some(pick);
        }
        match last {
            Some(l) if players.contains(&l) => Some(l),
            _ => players.into_iter().next(),
        }
    }

    pub fn info(&self) -> Option<Info> {
        let p = self.player()?;
        let md = self.prop(&p, "Metadata");
        let get = |k: &str| md.as_ref().and_then(|m| lookup(m, k));
        let title = get("xesam:title").and_then(|v| v.str().map(String::from)).unwrap_or_default();
        let artist = get("xesam:artist").and_then(|v| v.get::<Vec<String>>()).map(|a| a.join(", ")).unwrap_or_default();
        let art = get("mpris:artUrl").and_then(|v| v.str().map(String::from)).unwrap_or_default();
        let playing = self.status(&p).as_deref() == Some("Playing");
        Some(Info { name: p, title, artist, art, playing })
    }

    /// The window the player lives in: matched by process, preferring the one that names the song.
    fn source_window(&self, name: &str, title: &str) -> Option<String> {
        let pid = self.call("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus",
            "GetConnectionUnixProcessID", Some((name,).to_variant()), 1000)?
            .child_value(0).get::<u32>()?;
        let (code, out, _) = run(&["wmctrl", "-lpx"], 2);
        if code != 0 && out.is_empty() {
            return None;
        }
        // (id, pid, class, title), like Python's split(None, 5)
        let wins: Vec<(String, String, String, String)> = out
            .lines()
            .filter_map(|r| {
                let mut parts = Vec::new();
                let mut rest = r.trim_start();
                for _ in 0..5 {
                    if rest.is_empty() {
                        break;
                    }
                    let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                    parts.push(rest[..end].to_string());
                    rest = rest[end..].trim_start();
                }
                if !rest.is_empty() {
                    parts.push(rest.trim_end().to_string());
                }
                (parts.len() >= 5).then(|| {
                    (parts[0].clone(), parts[2].clone(), parts[3].to_lowercase(),
                     parts.get(5).map(|t| t.to_lowercase()).unwrap_or_default())
                })
            })
            .collect();
        let app = name.split('.').nth(3).unwrap_or("").to_lowercase(); // org.mpris.MediaPlayer2.<app>[.instanceN]
        let mut mine: Vec<&(String, String, String, String)> = wins.iter().filter(|w| w.1 == pid.to_string()).collect();
        if mine.is_empty() {
            mine = wins.iter().filter(|w| w.2.contains(&app)).collect();
        }
        if mine.is_empty() {
            return None;
        }
        let t = title.to_lowercase();
        let named: Vec<_> = mine.iter().filter(|w| !title.is_empty() && w.3.contains(&t)).collect();
        let plain: Vec<_> = mine.iter().filter(|w| !w.2.starts_with("crx_")).collect(); // not a web app such as Teams
        named.first().or(plain.first()).map(|w| w.0.clone()).or_else(|| Some(mine[0].0.clone()))
    }

    /// Bring up the app the media comes from. False if there is nothing to open.
    pub fn open_source(&self) -> bool {
        let Some(info) = self.info() else { return false };
        // lets the app reopen a hidden window
        let raised = self.call(&info.name, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2", "Raise", None, 1000).is_some();
        let win = self.source_window(&info.name, &info.title);
        if let Some(w) = &win {
            run(&["wmctrl", "-ia", w], 15);
        }
        win.is_some() || raised
    }

    pub fn cmd(&self, method: &str) {
        if let Some(p) = self.player() {
            self.call(&p, "/org/mpris/MediaPlayer2", "org.mpris.MediaPlayer2.Player", method, None, 1000);
        }
    }
}

fn sha1(s: &str) -> String {
    glib::compute_checksum_for_bytes(glib::ChecksumType::Sha1, &glib::Bytes::from(s.as_bytes()))
        .map(|g| g.to_string())
        .unwrap_or_default()
}

/// A local file holding the cover picture the player points to, or None.
fn fetch_art(url: &str) -> Option<PathBuf> {
    let r = (|| -> Result<Option<PathBuf>, String> {
        if url.starts_with("file:") {
            return Ok(glib::filename_from_uri(url).ok().map(|(p, _)| p));
        }
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return Ok(None);
        }
        let dir = art_dir();
        let path = dir.join(sha1(url));
        if !path.exists() {
            let (data, _) = gio::File::for_uri(url).load_contents(gio::Cancellable::NONE).map_err(|e| e.to_string())?;
            let data = &data[..data.len().min(5_000_000)];
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let tmp = path.with_extension("tmp");
            std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
            // keep only the latest covers
            let mut old: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(&dir)
                .map_err(|e| e.to_string())?
                .flatten()
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .collect();
            old.sort();
            let n = old.len().saturating_sub(60);
            for (_, p) in &old[..n] {
                let _ = std::fs::remove_file(p);
            }
        }
        Ok(Some(path))
    })();
    match r {
        Ok(p) => p,
        Err(e) => {
            eprintln!("control-center: no cover picture: {e}");
            None
        }
    }
}

/// Pillow's box radius for a 3-pass Gaussian of this radius (ImagingGaussianBlur).
fn box_radius(radius: f32, passes: f32) -> f32 {
    let sigma2 = radius * radius / passes;
    let big_l = (12.0 * sigma2 + 1.0).sqrt();
    let l = ((big_l - 1.0) / 2.0).floor();
    let mut a = (2.0 * l + 1.0) * (l * (l + 1.0) - 3.0 * sigma2);
    a /= 6.0 * (sigma2 - (l + 1.0) * (l + 1.0));
    l + a
}

/// One pass of Pillow's fractional box blur over a line of RGB pixels (edges repeated).
fn box_line(line: &[[f32; 3]], r: f32) -> Vec<[f32; 3]> {
    let n = line.len() as i32;
    let ri = r as i32;
    let frac = r - ri as f32;
    let at = |i: i32| line[i.clamp(0, n - 1) as usize];
    let div = 2.0 * r + 1.0;
    (0..n)
        .map(|x| {
            let mut acc = [0f32; 3];
            for k in -ri..=ri {
                let p = at(x + k);
                for c in 0..3 {
                    acc[c] += p[c];
                }
            }
            let (a, b) = (at(x - ri - 1), at(x + ri + 1));
            for c in 0..3 {
                // Pillow keeps 8-bit pixels between passes
                acc[c] = ((acc[c] + frac * (a[c] + b[c])) / div + 0.5).floor().clamp(0.0, 255.0);
            }
            acc
        })
        .collect()
}

/// Pillow's ImageFilter.GaussianBlur(radius) on RGB pixels (row by row, `w` wide): three
/// box blurs across, then three down, 8-bit between passes.
pub(crate) fn gaussian_blur(img: &mut [[f32; 3]], w: usize, h: usize, radius: f32) {
    let r = box_radius(radius, 3.0);
    for _ in 0..3 {
        for y in 0..h {
            let row = box_line(&img[y * w..(y + 1) * w], r);
            img[y * w..(y + 1) * w].copy_from_slice(&row);
        }
    }
    for _ in 0..3 {
        for x in 0..w {
            let col: Vec<[f32; 3]> = (0..h).map(|y| img[y * w + x]).collect();
            for (y, p) in box_line(&col, r).into_iter().enumerate() {
                img[y * w + x] = p;
            }
        }
    }
}

/// A soft, darkened copy of the cover to put behind the Now Playing box, or None.
fn blur_art(url: &str, path: &Path) -> Option<PathBuf> {
    let out = art_dir().join(format!("{}.blur.png", sha1(url)));
    let r = (|| -> Result<(), String> {
        let newer = |a: &Path, b: &Path| -> bool {
            let m = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            matches!((m(a), m(b)), (Some(x), Some(y)) if x >= y)
        };
        if out.exists() && newer(&out, path) {
            return Ok(());
        }
        let pb = Pixbuf::from_file(path).map_err(|e| e.to_string())?;
        // ImageOps.fit: the centre square, scaled to 160 x 160
        let (w, h) = (pb.width(), pb.height());
        let side = w.min(h);
        let crop = pb.new_subpixbuf((w - side) / 2, (h - side) / 2, side, side);
        let small = crop.scale_simple(160, 160, InterpType::Hyper).ok_or("cannot scale")?;
        let (n, stride, ch) = (160usize, small.rowstride() as usize, small.n_channels() as usize);
        let bytes = small.read_pixel_bytes();
        let mut img: Vec<[f32; 3]> = (0..n * n)
            .map(|i| {
                let o = (i / n) * stride + (i % n) * ch;
                [bytes[o] as f32, bytes[o + 1] as f32, bytes[o + 2] as f32]
            })
            .collect();
        gaussian_blur(&mut img, n, n, 9.0);
        // darkened so white text stays readable
        let mut data = Vec::with_capacity(n * n * 3);
        for p in img {
            for c in p {
                data.push((c * 0.6) as u8); // ImageEnhance.Brightness(0.6) truncates
            }
        }
        let blurred = Pixbuf::from_bytes(&glib::Bytes::from_owned(data), gdk::gdk_pixbuf::Colorspace::Rgb,
            false, 8, n as i32, n as i32, (n * 3) as i32);
        std::fs::create_dir_all(art_dir()).map_err(|e| e.to_string())?;
        let tmp = out.with_extension("tmp");
        blurred.savev(&tmp, "png", &[]).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &out).map_err(|e| e.to_string())
    })();
    match r {
        Ok(()) => Some(out),
        Err(e) => {
            eprintln!("control-center: no blurred cover: {e}");
            None
        }
    }
}

/// (cover file, blurred file), each None when it could not be made. Blocks: run it in `bg`.
pub fn load_art(url: &str) -> (Option<PathBuf>, Option<PathBuf>) {
    let path = fetch_art(url);
    let blur = path.as_deref().and_then(|p| blur_art(url, p));
    (path, blur)
}
