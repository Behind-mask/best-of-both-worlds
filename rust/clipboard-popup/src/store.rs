//! The copied items and recent emojis, kept in ~/.local/share/clipboard-popup (readable only
//! by you) so they are still there after a restart.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

const MAX_ITEMS: usize = 50;
const MAX_IMAGES: usize = 10;
const MAX_TEXT: usize = 2 << 20;
const MAX_RECENT: usize = 16;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Text(String),
    /// A PNG file in the store's folder.
    Image(PathBuf),
}

pub struct Store {
    dir: PathBuf,
    pub items: Vec<Item>,
    pub recent: Vec<String>,
}

fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("new");
    let _ = fs::remove_file(&tmp);
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    f.write_all(data)?;
    fs::rename(&tmp, path)
}

impl Store {
    pub fn open(dir: PathBuf, clipman: &Path) -> Store {
        let _ = fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
        let mut s = Store { dir, items: Vec::new(), recent: Vec::new() };
        match fs::read(s.file()) {
            Ok(data) => s.load(&data),
            Err(_) => s.import_clipman(clipman),
        }
        s
    }

    fn file(&self) -> PathBuf {
        self.dir.join("history.json")
    }

    fn load(&mut self, data: &[u8]) {
        let v: Value = serde_json::from_slice(data).unwrap_or(Value::Null);
        for i in v["items"].as_array().into_iter().flatten() {
            if let Some(t) = i["text"].as_str() {
                self.items.push(Item::Text(t.into()));
            } else if let Some(name) = i["image"].as_str() {
                let p = self.dir.join(name);
                if p.is_file() {
                    self.items.push(Item::Image(p));
                }
            }
        }
        let recent = v["recent"].as_array().into_iter().flatten();
        self.recent = recent.filter_map(|r| r.as_str().map(String::from)).collect();
    }

    /// First run: take over the texts Clipman had (its file goes from oldest to newest).
    fn import_clipman(&mut self, dir: &Path) {
        let kf = glib::KeyFile::new();
        if kf.load_from_file(dir.join("textsrc"), glib::KeyFileFlags::NONE).is_err() {
            return;
        }
        if let Ok(texts) = kf.string_list("texts", "texts") {
            for t in texts.iter() {
                self.push(Item::Text(t.to_string()));
            }
        }
    }

    fn save(&self) {
        let items: Vec<Value> = self
            .items
            .iter()
            .map(|i| match i {
                Item::Text(t) => json!({ "text": t }),
                Item::Image(p) => json!({ "image": p.file_name().map(|n| n.to_string_lossy()) }),
            })
            .collect();
        let v = json!({ "items": items, "recent": self.recent });
        if let Err(e) = write_private(&self.file(), v.to_string().as_bytes()) {
            eprintln!("clipboard-popup: could not save the history: {e}");
        }
    }

    /// Keep a copied picture as a file; the same picture gets the same file.
    pub fn image(&self, png: &[u8]) -> Option<Item> {
        let mut h = DefaultHasher::new();
        png.hash(&mut h);
        let p = self.dir.join(format!("{:016x}.png", h.finish()));
        if !p.is_file() {
            write_private(&p, png).ok()?;
        }
        Some(Item::Image(p))
    }

    /// Put an item on top; if it was in the list already it moves up.
    pub fn push(&mut self, item: Item) {
        if let Item::Text(t) = &item {
            if t.trim().is_empty() || t.len() > MAX_TEXT {
                return;
            }
        }
        if self.items.first() == Some(&item) {
            return;
        }
        self.items.retain(|i| *i != item);
        self.items.insert(0, item);
        let mut images = 0;
        let mut n = 0;
        let (keep, drop): (Vec<_>, Vec<_>) = std::mem::take(&mut self.items).into_iter().partition(|i| {
            n += 1;
            images += matches!(i, Item::Image(_)) as usize;
            n <= MAX_ITEMS && (images <= MAX_IMAGES || matches!(i, Item::Text(_)))
        });
        self.items = keep;
        drop.iter().for_each(forget);
        self.save();
    }

    pub fn remove(&mut self, item: &Item) {
        self.items.retain(|i| i != item);
        forget(item);
        self.save();
    }

    pub fn clear(&mut self) {
        std::mem::take(&mut self.items).iter().for_each(forget);
        self.save();
    }

    pub fn used_emoji(&mut self, e: &str) {
        self.recent.retain(|r| r != e);
        self.recent.insert(0, e.into());
        self.recent.truncate(MAX_RECENT);
        self.save();
    }
}

fn forget(item: &Item) {
    if let Item::Image(p) = item {
        let _ = fs::remove_file(p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clipboard-popup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn order_limits_and_reload() {
        let d = temp("order");
        let none = d.join("none");
        let mut s = Store::open(d.clone(), &none);
        for i in 0..60 {
            s.push(Item::Text(format!("t{i}")));
        }
        s.push(Item::Text("t30".into()));
        s.push(Item::Text("  \n".into()));
        assert_eq!(s.items.len(), MAX_ITEMS);
        assert_eq!(s.items[0], Item::Text("t30".into()));
        assert_eq!(s.items[1], Item::Text("t59".into()));
        s.used_emoji("😂");
        s.used_emoji("👍");
        s.used_emoji("😂");
        let r = Store::open(d.clone(), &none);
        assert_eq!(r.items, s.items);
        assert_eq!(r.recent, ["😂", "👍"]);
        let mode = fs::metadata(r.file()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn old_images_are_deleted() {
        let d = temp("images");
        let mut s = Store::open(d.clone(), &d.join("none"));
        for i in 0..12u8 {
            let item = s.image(&[i]).unwrap();
            s.push(item);
        }
        let pngs = || fs::read_dir(&d).unwrap().filter(|f| f.as_ref().unwrap().path().extension().unwrap() == "png").count();
        assert_eq!((s.items.len(), pngs()), (MAX_IMAGES, MAX_IMAGES));
        s.clear();
        assert_eq!((s.items.len(), pngs()), (0, 0));
        fs::remove_dir_all(d).unwrap();
    }
}
