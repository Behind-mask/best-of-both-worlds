//! The saved order and size of each control, and how they are packed into the grid.
//! Saved in ~/.config/control-center/layout.json, the same file as the Python version.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

pub const COLS: i32 = 4;
pub const CELL: i32 = 72;
pub const GAP: i32 = 10;
pub const PAD: i32 = 12;
pub const PITCH: i32 = CELL + GAP;
pub const GRID_W: i32 = COLS * PITCH - GAP;
pub const WIDTH: i32 = GRID_W + 2 * PAD;

pub type Size = (i32, i32);

const TILE_SIZES: &[Size] = &[(1, 1), (2, 1), (2, 2), (4, 1)];
const SLIDER_SIZES: &[Size] = &[(2, 1), (4, 1)];
const MEDIA_SIZES: &[Size] = &[(2, 1), (2, 2), (4, 1), (4, 2), (4, 4)];

/// id, name, allowed sizes in grid cells
pub const CONTROLS: &[(&str, &str, &[Size])] = &[
    ("wifi", "Wi-Fi", TILE_SIZES),
    ("bt", "Bluetooth", TILE_SIZES),
    ("media", "Now Playing", MEDIA_SIZES),
    ("focus", "Focus", TILE_SIZES),
    ("dark", "Dark Mode", TILE_SIZES),
    ("sound", "Sound / Silent", TILE_SIZES),
    ("shot", "Screenshot", TILE_SIZES),
    ("rotate", "Rotation Lock", TILE_SIZES),
    ("keyboard", "Touch Keyboard", TILE_SIZES),
    ("display", "Display slider", SLIDER_SIZES),
    ("volume", "Volume slider", SLIDER_SIZES),
];

const DEFAULT_LAYOUT: &[(&str, i32, i32)] = &[
    ("wifi", 2, 1), ("media", 2, 2), ("bt", 2, 1), ("focus", 2, 1), ("dark", 2, 1),
    ("sound", 2, 1), ("shot", 2, 1), ("display", 4, 1), ("volume", 4, 1),
    ("rotate", 2, 1), ("keyboard", 2, 1),
];

pub fn name(id: &str) -> &'static str {
    CONTROLS.iter().find(|c| c.0 == id).map(|c| c.1).unwrap_or("")
}

pub fn sizes(id: &str) -> &'static [Size] {
    CONTROLS.iter().find(|c| c.0 == id).map(|c| c.2).unwrap_or(TILE_SIZES)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub id: &'static str,
    pub w: i32,
    pub h: i32,
    pub hidden: bool,
}

fn static_id(id: &str) -> Option<&'static str> {
    CONTROLS.iter().find(|c| c.0 == id).map(|c| c.0)
}

pub fn file() -> PathBuf {
    let config = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(d) if !d.is_empty() => PathBuf::from(d),
        _ => crate::paths::home().join(".config"),
    };
    config.join("control-center").join("layout.json")
}

/// Rotation Lock only makes sense with an accelerometer (a 2-in-1), the keyboard only with a
/// touchscreen: elsewhere those tiles start hidden.
fn tablet_parts() -> (bool, bool) {
    let accel = std::fs::read_dir("/sys/bus/iio/devices")
        .map(|d| {
            d.flatten().any(|e| {
                std::fs::read_to_string(e.path().join("name")).is_ok_and(|n| n.contains("accel"))
            })
        })
        .unwrap_or(false);
    let touch = std::fs::read_to_string("/proc/bus/input/devices")
        .is_ok_and(|s| s.to_lowercase().contains("touchscreen"));
    (accel, touch)
}

pub fn default_layout() -> Vec<Item> {
    let (accel, touch) = tablet_parts();
    DEFAULT_LAYOUT
        .iter()
        .map(|&(id, w, h)| Item {
            id: static_id(id).unwrap(),
            w,
            h,
            hidden: match id {
                "rotate" => !accel,
                "keyboard" => !touch,
                _ => false,
            },
        })
        .collect()
}

/// A JSON number as Python would compare it (true == 1).
fn num(v: Option<&serde_json::Value>) -> Option<f64> {
    match v? {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::Bool(b) => Some(*b as i32 as f64),
        _ => None,
    }
}

/// The saved layout; anything missing or broken falls back to the default.
pub fn load() -> Vec<Item> {
    let text = match std::fs::read_to_string(file()) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return default_layout(),
        Err(e) => {
            eprintln!("control-center: ignoring broken layout file: {e}");
            return default_layout();
        }
    };
    let saved = match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(v) => match v.get("items") {
            Some(serde_json::Value::Array(a)) => a.clone(),
            // a string or a dict there iterates to nothing usable: the default, quietly
            Some(serde_json::Value::String(_)) | Some(serde_json::Value::Object(_)) => vec![],
            _ => {
                eprintln!("control-center: ignoring broken layout file: no items");
                return default_layout();
            }
        },
        Err(e) => {
            eprintln!("control-center: ignoring broken layout file: {e}");
            return default_layout();
        }
    };
    let mut items = Vec::new();
    let mut seen = HashSet::new();
    for s in &saved {
        let Some(obj) = s.as_object() else { continue };
        let Some(id) = obj.get("id").and_then(|i| i.as_str()).and_then(static_id) else { continue };
        if seen.contains(id) {
            continue;
        }
        let want = (num(obj.get("w")), num(obj.get("h")));
        let allowed = sizes(id);
        let size = allowed
            .iter()
            .find(|(w, h)| want == (Some(*w as f64), Some(*h as f64)))
            .copied()
            .unwrap_or_else(|| DEFAULT_LAYOUT.iter().find(|d| d.0 == id).map(|d| (d.1, d.2)).unwrap());
        let hidden = obj.get("hidden") == Some(&serde_json::Value::Bool(true));
        items.push(Item { id, w: size.0, h: size.1, hidden });
        seen.insert(id);
    }
    if items.is_empty() {
        return default_layout();
    }
    items.extend(default_layout().into_iter().filter(|d| !seen.contains(d.id)));
    items
}

/// The file as Python's json.dump(indent=1) wrote it.
fn to_json(items: &[Item]) -> String {
    let mut s = String::from("{\n \"version\": 1,\n \"items\": [");
    for (n, it) in items.iter().enumerate() {
        s += if n == 0 { "\n" } else { ",\n" };
        s += &format!(
            "  {{\n   \"id\": \"{}\",\n   \"w\": {},\n   \"h\": {},\n   \"hidden\": {}\n  }}",
            it.id, it.w, it.h, it.hidden
        );
    }
    s += if items.is_empty() { "]\n}" } else { "\n ]\n}" };
    s
}

pub fn save(items: &[Item]) {
    let path = file();
    let tmp = path.with_extension("json.tmp");
    let r = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(path.parent().unwrap())?;
        std::fs::write(&tmp, to_json(items))?;
        std::fs::rename(&tmp, &path)
    })();
    if let Err(e) = r {
        eprintln!("control-center: could not save layout: {e}");
    }
}

/// {id: (col, row)}: each control, in order, takes the first free spot. Never overlaps.
pub fn pack(items: &[Item]) -> HashMap<&'static str, (i32, i32)> {
    let mut used: HashSet<(i32, i32)> = HashSet::new();
    let mut pos = HashMap::new();
    for it in items {
        let mut row = 0;
        while !pos.contains_key(it.id) {
            for col in 0..=(COLS - it.w) {
                let cells: Vec<(i32, i32)> =
                    (0..it.w).flat_map(|x| (0..it.h).map(move |y| (col + x, row + y))).collect();
                if !cells.iter().any(|c| used.contains(c)) {
                    used.extend(cells);
                    pos.insert(it.id, (col, row));
                    break;
                }
            }
            row += 1;
        }
    }
    pos
}

/// Reorder items so that control `cid` lands as close as possible to (col, row) while the
/// others reflow around it, moving as few of them as possible.
pub fn arrange(items: &[Item], cid: &str, col: f64, row: f64) -> Vec<Item> {
    let here = items.iter().position(|i| i.id == cid).expect("control in layout");
    let me = items[here].clone();
    let others: Vec<Item> = items.iter().filter(|i| i.id != cid).cloned().collect();
    let mut candidates: Vec<Vec<Item>> = vec![items.to_vec()];
    for n in 0..=others.len() {
        let mut c = others[..n].to_vec();
        c.push(me.clone());
        c.extend_from_slice(&others[n..]);
        candidates.push(c);
    }
    for n in 0..items.len() {
        // trading places with another control
        let mut c = items.to_vec();
        c.swap(here, n);
        candidates.push(c);
    }
    let base = pack(items);
    let cost = |c: &Vec<Item>| -> (f64, i32) {
        let p = pack(c);
        let (x, y) = p[cid];
        let d = (x as f64 - col).powi(2) + (y as f64 - row).powi(2);
        let moved: i32 = others
            .iter()
            .map(|i| (p[i.id].0 - base[i.id].0).abs() + (p[i.id].1 - base[i.id].1).abs())
            .sum();
        ((d * 1000.0).round() / 1000.0, moved)
    };
    let mut best = 0;
    let mut best_cost = cost(&candidates[0]);
    for (n, c) in candidates.iter().enumerate().skip(1) {
        let k = cost(c);
        if k < best_cost {
            best = n;
            best_cost = k;
        }
    }
    candidates.swap_remove(best)
}

pub fn rows_of(items: &[Item]) -> i32 {
    let pos = pack(items);
    items.iter().map(|i| pos[i.id].1 + i.h).max().unwrap_or(0)
}

pub fn px(cells: i32) -> i32 {
    cells * PITCH - GAP
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(spec: &[(&str, i32, i32)]) -> Vec<Item> {
        spec.iter().map(|&(id, w, h)| Item { id: static_id(id).unwrap(), w, h, hidden: false }).collect()
    }

    #[test]
    fn json_matches_python() {
        let it = items(&[("wifi", 2, 1), ("media", 4, 4)]);
        assert_eq!(
            to_json(&it),
            "{\n \"version\": 1,\n \"items\": [\n  {\n   \"id\": \"wifi\",\n   \"w\": 2,\n   \"h\": 1,\n   \"hidden\": false\n  },\n  {\n   \"id\": \"media\",\n   \"w\": 4,\n   \"h\": 4,\n   \"hidden\": false\n  }\n ]\n}"
        );
    }
}

/// Same results as the Python pack/arrange/rows_of, on cases it wrote
/// (BOBW_LAYOUT_CASES=file; skipped when unset).
#[cfg(test)]
mod python_cases {
    use super::*;

    #[test]
    fn same_as_python() {
        let Ok(path) = std::env::var("BOBW_LAYOUT_CASES") else { return };
        let cases: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut n = 0;
        for c in cases.as_array().unwrap() {
            let items: Vec<Item> = c["items"].as_array().unwrap().iter().map(|i| Item {
                id: static_id(i["id"].as_str().unwrap()).unwrap(),
                w: i["w"].as_i64().unwrap() as i32,
                h: i["h"].as_i64().unwrap() as i32,
                hidden: false,
            }).collect();
            let p = pack(&items);
            for (k, v) in c["pack"].as_object().unwrap() {
                let want = (v[0].as_i64().unwrap() as i32, v[1].as_i64().unwrap() as i32);
                assert_eq!(p[k.as_str()], want, "pack {k} in {c}");
            }
            assert_eq!(rows_of(&items) as i64, c["rows"].as_i64().unwrap());
            let got: Vec<&str> = arrange(&items, c["cid"].as_str().unwrap(), c["col"].as_f64().unwrap(),
                c["row"].as_f64().unwrap()).iter().map(|i| i.id).collect();
            let want: Vec<&str> = c["arranged"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
            assert_eq!(got, want, "arrange in {c}");
            n += 1;
        }
        eprintln!("{n} layout cases match");
    }
}
