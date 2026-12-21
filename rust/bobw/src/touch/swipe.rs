//! Swipe typing for the Onboard touch keyboard: slide a finger over the letters of a word
//! without lifting, and the word is typed. touch-gestures sees every touch first and hands
//! this the finger's path.
//!
//!   KeyMap    where each letter key is on the screen. Onboard's own layout code (the
//!             onboard-keys helper, which stays Python: it is Onboard's code) says which key
//!             comes where in each row; a picture of the keyboard on the screen gives the
//!             exact rectangles. The two are matched row by row from the left.
//!   Decoder   turns a path into words: each word's "ideal" path through its key centres is
//!             compared with the finger's path (both resampled to the same number of
//!             points), and common words count for more. Word list: Onboard's English
//!             language model (42,000 words with how often each is used).
//!
//! The same results as the Python swipe.py, word for word (see the tests).

use std::collections::HashMap;

use super::recognize::pysum;

const MODELS: [&str; 2] = ["/usr/share/onboard/models/en_US.lm", "/usr/share/onboard/models/en_GB.lm"];
const DICT: &str = "/usr/share/dict/words";
/// Points a path is resampled to.
pub const N: usize = 32;
/// Keyboard pixels this dark (0-255) are the gaps between keys.
const DARK: u8 = 25;

pub type KeyRect = (usize, usize, usize, usize);

/// Key rectangles (x0, y0, x1, y1) per row, from a grayscale picture of the keyboard: rows
/// are bands where a quarter of the width is key; keys are the light runs along the middle
/// line of each band.
pub fn rows_of(gray: &[u8], w: usize, h: usize) -> Vec<Vec<KeyRect>> {
    let mut fill: Vec<usize> =
        (0..h).map(|y| gray[y * w..(y + 1) * w].iter().filter(|&&v| v > DARK).count()).collect();
    fill.push(0);
    let quarter = w as f64 * 0.25;
    let (mut bands, mut start) = (Vec::new(), None);
    for (y, &c) in fill.iter().enumerate() {
        if c as f64 > quarter && start.is_none() {
            start = Some(y);
        } else if c as f64 <= quarter {
            if let Some(s) = start {
                if y - s >= 8 {
                    bands.push((s, y));
                }
                start = None;
            }
        }
    }
    let mut rows = Vec::new();
    for (y0, y1) in bands {
        let m = (y0 + y1) / 2;
        let mut line = gray[m * w..(m + 1) * w].to_vec();
        line.push(0);
        let (mut keys, mut x0) = (Vec::new(), None);
        for (x, &v) in line.iter().enumerate() {
            if v > DARK && x0.is_none() {
                x0 = Some(x);
            } else if v <= DARK {
                if let Some(s) = x0 {
                    if x - s >= 6 {
                        keys.push((s, y0, x, y1));
                    }
                    x0 = None;
                }
            }
        }
        rows.push(keys);
    }
    rows
}

/// Where keys start and end along one row of pixels.
pub fn edges(line: &[u8]) -> Vec<usize> {
    let (mut out, mut inside) = (Vec::new(), false);
    for (x, &v) in line.iter().chain(std::iter::once(&0u8)).enumerate() {
        if (v > DARK) != inside {
            inside = !inside;
            out.push(x);
        }
    }
    out
}

fn close(a: &[usize], b: &[usize]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(u, v)| u.abs_diff(*v) <= 3)
}

/// One key from onboard-keys: [id, label, x, y, w, h].
#[derive(Clone, Debug)]
pub struct ProbeKey {
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl ProbeKey {
    pub fn parse(line: &str) -> Option<ProbeKey> {
        let v: serde_json::Value = serde_json::from_str(line).ok()?;
        let a = v.as_array()?;
        let num = |i: usize| a.get(i).and_then(|v| v.as_f64());
        Some(ProbeKey {
            label: a.get(1).and_then(|v| v.as_str()).unwrap_or("").to_string(),
            x: num(2)?,
            y: num(3)?,
            w: num(4)?,
            h: num(5)?,
        })
    }
}

/// Letter -> (centre x, centre y) on the screen, for one keyboard window.
#[derive(Default)]
pub struct KeyMap {
    /// (w, h) the probe was made for.
    pub size: Option<(i32, i32)>,
    probe: Vec<ProbeKey>,
    /// Letter -> centre, relative to the keyboard window, in the order found.
    pub letters: Vec<(char, (f64, f64))>,
    /// (x0, y0, x1, y1, letter) relative, for hit tests.
    rects: Vec<(usize, usize, usize, usize, char)>,
    /// The middle line of each row of keys (y in the window)...
    pub mids: Vec<usize>,
    /// ...and edges() along it, while the letters are shown.
    sig: Vec<Vec<usize>>,
    /// Key pitch across and between rows: distances in the decoder are measured in these,
    /// as the keys are wide and flat.
    pub key_w: f64,
    pub key_h: f64,
    /// Changes whenever the letters do (the decoder keeps paths per key map).
    pub generation: u64,
}

impl KeyMap {
    pub fn need_probe(&self, w: i32, h: i32) -> bool {
        self.size != Some((w, h))
    }

    pub fn set_probe(&mut self, size: (i32, i32), probe: Vec<ProbeKey>) {
        self.size = Some(size);
        self.probe = probe;
        self.letters.clear();
        self.rects.clear();
        self.mids.clear();
        self.sig.clear();
        self.generation += 1;
    }

    /// Matches the probe with a picture of the keyboard showing its letters.
    pub fn calibrate(&mut self, gray: &[u8], w: usize, h: usize) -> bool {
        if self.probe.is_empty() {
            return false;
        }
        let rows: Vec<Vec<KeyRect>> = rows_of(gray, w, h).into_iter().filter(|r| !r.is_empty()).collect();
        let (mut letters, mut rects): (Vec<(char, (f64, f64))>, Vec<_>) = (Vec::new(), Vec::new());
        for keys in &rows {
            let (y0, y1) = (keys[0].1 as f64, keys[0].3 as f64);
            let mut want: Vec<&ProbeKey> = self.probe.iter().filter(|k| k.y < y1 && k.y + k.h > y0).collect();
            want.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
            for (&(x0, ky0, x1, ky1), k) in keys.iter().zip(want) {
                // from the left: the letters
                let mut chars = k.label.chars();
                let (Some(c), None) = (chars.next(), chars.next()) else { continue };
                if !c.is_alphabetic() {
                    continue;
                }
                let lower: String = c.to_lowercase().collect();
                let mut lc = lower.chars();
                let (Some(l), None) = (lc.next(), lc.next()) else { continue };
                if letters.iter().any(|(ch, _)| *ch == l) {
                    continue;
                }
                letters.push((l, ((x0 + x1) as f64 / 2.0, (ky0 + ky1) as f64 / 2.0)));
                rects.push((x0, ky0, x1, ky1, l));
            }
        }
        if letters.len() < 20 {
            return false;
        }
        self.key_w = pysum(rects.iter().map(|r| (r.2 - r.0) as f64)) / rects.len() as f64;
        let mut ys: Vec<usize> = rects.iter().map(|r| r.1).collect();
        ys.sort();
        ys.dedup();
        self.key_h = if ys.len() > 1 {
            (ys[ys.len() - 1] - ys[0]) as f64 / (ys.len() - 1) as f64
        } else {
            self.key_w
        };
        self.letters = letters;
        self.rects = rects;
        self.mids = rows.iter().map(|k| (k[0].1 + k[0].3) / 2).collect();
        self.sig = self.mids.iter().map(|&m| edges(&gray[m * w..(m + 1) * w])).collect();
        self.generation += 1;
        true
    }

    /// lines: a row of pixels at each of self.mids, from the keyboard right now. False while
    /// Onboard shows another layer (numbers, symbols, emoji).
    pub fn showing_letters(&self, lines: &[Vec<u8>]) -> bool {
        !self.sig.is_empty() && lines.iter().zip(&self.sig).all(|(l, s)| close(&edges(l), s))
    }

    pub fn ready(&self) -> bool {
        !self.letters.is_empty()
    }

    pub fn letter_at(&self, x: f64, y: f64) -> Option<char> {
        self.rects
            .iter()
            .find(|r| r.0 as f64 <= x && x < r.2 as f64 && r.1 as f64 <= y && y < r.3 as f64)
            .map(|r| r.4)
    }
}

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// n points evenly spaced along the polyline.
pub fn resample(points: &[(f64, f64)], n: usize) -> Vec<(f64, f64)> {
    if points.len() == 1 {
        return vec![points[0]; n];
    }
    let seg: Vec<f64> = points.windows(2).map(|p| dist(p[0], p[1])).collect();
    let total = pysum(seg.iter().copied());
    if total == 0.0 {
        return vec![points[0]; n];
    }
    let (mut out, mut i, mut done) = (Vec::with_capacity(n), 0usize, 0.0f64);
    for k in 0..n {
        let target = total * k as f64 / (n - 1) as f64;
        while i < seg.len() - 1 && done + seg[i] < target {
            done += seg[i];
            i += 1;
        }
        let f = if seg[i] == 0.0 { 0.0 } else { ((target - done) / seg[i]).min(1.0) };
        let ((ax, ay), (bx, by)) = (points[i], points[i + 1]);
        out.push((ax + (bx - ax) * f, ay + (by - ay) * f));
    }
    out
}

fn word_ok(w: &str, apostrophe: bool) -> bool {
    let mut cs = w.chars();
    matches!(cs.next(), Some('a'..='z')) && cs.all(|c| c.is_ascii_lowercase() || (apostrophe && c == '\''))
}

/// (word, count), lower-case letters (and ') only, in the order of the file.
pub fn load_words() -> Vec<(String, u64)> {
    let mut words: Vec<(String, u64)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for path in MODELS {
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        let mut in_one = false;
        for line in text.lines() {
            if line.starts_with("\\1-grams") {
                in_one = true;
                continue;
            }
            if in_one && line.starts_with('\\') {
                break;
            }
            if in_one {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() == 2 && !parts[0].is_empty() && parts[0].bytes().all(|b| b.is_ascii_digit()) {
                    let w = parts[1];
                    if word_ok(w, true) {
                        let Ok(c) = parts[0].parse::<u64>() else { continue };
                        match index.get(w) {
                            Some(&i) => words[i].1 = words[i].1.max(c),
                            None => {
                                index.insert(w.to_string(), words.len());
                                words.push((w.to_string(), c));
                            }
                        }
                    }
                }
            }
        }
        if !words.is_empty() {
            break;
        }
    }
    if words.is_empty() {
        // no Onboard model: plain word list, no counts
        if let Ok(bytes) = std::fs::read(DICT) {
            for line in String::from_utf8_lossy(&bytes).lines() {
                let w = line.trim();
                if word_ok(w, false) && !index.contains_key(w) {
                    index.insert(w.to_string(), words.len());
                    words.push((w.to_string(), 1));
                }
            }
        }
    }
    for w in ["i", "a"] {
        if !index.contains_key(w) {
            index.insert(w.to_string(), words.len());
            words.push((w.to_string(), 100000));
        }
    }
    words
}

struct Entry {
    word: String,
    path: Vec<char>,
    logc: f64,
}

pub struct Decoder {
    /// (first, last) -> words with their letters-only key path
    by_ends: HashMap<(char, char), Vec<Entry>>,
    /// key path -> resampled ideal path (per KeyMap)
    cache: HashMap<Vec<char>, Vec<(f64, f64)>>,
    cache_for: Option<u64>,
    units: HashMap<char, (f64, f64)>,
    unit_list: Vec<(char, (f64, f64))>,
}

// how much each part counts (tuned on simulated swipes)
const W_LOC: f64 = 10.0;
const W_ENDS: f64 = 8.0;
const W_COUNT: f64 = 0.5;

impl Decoder {
    pub fn new(words: Vec<(String, u64)>) -> Decoder {
        let mut by_ends: HashMap<(char, char), Vec<Entry>> = HashMap::new();
        for (w, c) in words {
            let keys: Vec<char> = w.chars().filter(|c| c.is_ascii_lowercase()).collect();
            if keys.is_empty() {
                continue;
            }
            let mut path = vec![keys[0]];
            for p in keys.windows(2) {
                if p[0] != p[1] {
                    path.push(p[1]);
                }
            }
            let ends = (path[0], *path.last().unwrap());
            by_ends.entry(ends).or_default().push(Entry { word: w, path, logc: ((c + 1) as f64).ln() });
        }
        Decoder { by_ends, cache: HashMap::new(), cache_for: None, units: HashMap::new(), unit_list: Vec::new() }
    }

    /// The best words for a finger path (window-relative points), best first.
    pub fn decode(&mut self, path: &[(f64, f64)], km: &KeyMap, best: usize) -> Vec<String> {
        if path.len() < 2 || !km.ready() {
            return Vec::new();
        }
        if self.cache_for != Some(km.generation) {
            self.cache.clear();
            self.cache_for = Some(km.generation);
            self.unit_list = km.letters.iter().map(|&(ch, (x, y))| (ch, (x / km.key_w, y / km.key_h))).collect();
            self.units = self.unit_list.iter().copied().collect();
        }
        let kw = 1.0;
        let path: Vec<(f64, f64)> = path.iter().map(|&(x, y)| (x / km.key_w, y / km.key_h)).collect();
        let p = resample(&path, N);
        let step = (path.len() / 80).max(1);
        let mut pts: Vec<(f64, f64)> = path.iter().step_by(step).copied().collect();
        if (path.len() - 1) % step != 0 {
            pts.push(*path.last().unwrap());
        }
        let near = |pt: (f64, f64), radius: f64| -> Vec<char> {
            self.unit_list.iter().filter(|(_, c)| dist(*c, pt) <= radius).map(|(ch, _)| *ch).collect()
        };
        let letters = &self.units;
        // The finger passes near each letter, in the word's order.
        let visits = |keys: &[char]| -> bool {
            let mut at = 0usize;
            for ch in &keys[1..keys.len() - 1] {
                let (c, thr) = (letters[ch], 0.9 * kw);
                let mut i = at;
                while i < pts.len() && dist(c, pts[i]) > thr {
                    i += 1; // the finger's first approach to this letter...
                }
                if i == pts.len() {
                    return false;
                }
                while i + 1 < pts.len() && dist(c, pts[i + 1]) <= dist(c, pts[i]) {
                    i += 1; // ...and its closest point on that approach
                }
                at = i;
            }
            true
        };
        let starts = near(path[0], 1.3 * kw);
        let ends = near(*path.last().unwrap(), 1.3 * kw);
        let mut scored: Vec<(f64, &str)> = Vec::new();
        let mut fresh: Vec<(Vec<char>, Vec<(f64, f64)>)> = Vec::new();
        for &a in &starts {
            let da = dist(path[0], letters[&a]).powi(2);
            for &b in &ends {
                let ends_cost = W_ENDS * (da + dist(*path.last().unwrap(), letters[&b]).powi(2));
                let Some(list) = self.by_ends.get(&(a, b)) else { continue };
                for e in list {
                    if e.path.len() > 2 && !visits(&e.path) {
                        continue;
                    }
                    let computed;
                    let ideal = match self.cache.get(&e.path) {
                        Some(v) => v,
                        None => {
                            let pts: Vec<(f64, f64)> = e.path.iter().map(|ch| letters[ch]).collect();
                            computed = resample(&pts, N);
                            fresh.push((e.path.clone(), computed.clone()));
                            &computed
                        }
                    };
                    let d = pysum(p.iter().zip(ideal).map(|(u, v)| dist(*u, *v))) / N as f64;
                    scored.push((W_LOC * d * d + ends_cost - W_COUNT * e.logc, &e.word));
                }
            }
        }
        scored.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(b.1)));
        let mut out: Vec<String> = Vec::new();
        for (_, w) in scored {
            if !out.iter().any(|o| o == w) {
                out.push(w.to_string());
            }
            if out.len() == best {
                break;
            }
        }
        self.cache.extend(fresh);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With BOBW_SWIPE_CASES=file: the file has a "keys" line (letter x y, ...), a "size"
    /// line (key_w key_h), then one path per line (x,y x,y ...). Writes the words found
    /// for each path to file.rs.out, for comparing with the Python decoder's.
    #[test]
    fn same_as_python() {
        let Ok(file) = std::env::var("BOBW_SWIPE_CASES") else {
            let p = resample(&[(0.0, 0.0), (3.0, 0.0), (3.0, 4.0)], 8);
            assert_eq!(p.len(), 8);
            assert_eq!(p[7], (3.0, 4.0));
            return;
        };
        let text = std::fs::read_to_string(&file).unwrap();
        let mut lines = text.lines();
        let mut km = KeyMap::default();
        for item in lines.next().unwrap().split(',') {
            let w: Vec<&str> = item.split_whitespace().collect();
            let (x, y): (f64, f64) = (w[1].parse().unwrap(), w[2].parse().unwrap());
            km.letters.push((w[0].chars().next().unwrap(), (x, y)));
        }
        let s: Vec<f64> = lines.next().unwrap().split_whitespace().map(|v| v.parse().unwrap()).collect();
        km.key_w = s[0];
        km.key_h = s[1];
        let mut dec = Decoder::new(load_words());
        let mut out = String::new();
        for line in lines {
            let path: Vec<(f64, f64)> = line
                .split_whitespace()
                .map(|p| {
                    let (a, b) = p.split_once(',').unwrap();
                    (a.parse().unwrap(), b.parse().unwrap())
                })
                .collect();
            out.push_str(&dec.decode(&path, &km, 4).join(" / "));
            out.push('\n');
        }
        std::fs::write(format!("{file}.rs.out"), out).unwrap();
    }

    /// With BOBW_ROWS_CASE=file.gray WxH: the rows and edges found in a grayscale picture.
    #[test]
    fn rows_like_python() {
        let Ok(spec) = std::env::var("BOBW_ROWS_CASE") else { return };
        let (file, size) = spec.split_once(' ').unwrap();
        let (w, h) = size.split_once('x').unwrap();
        let (w, h): (usize, usize) = (w.parse().unwrap(), h.parse().unwrap());
        let gray = std::fs::read(file).unwrap();
        let mut out = String::new();
        for r in rows_of(&gray, w, h) {
            out.push_str(&format!("{r:?}\n"));
            if let Some(k) = r.first() {
                let m = (k.1 + k.3) / 2;
                out.push_str(&format!("{:?}\n", edges(&gray[m * w..(m + 1) * w])));
            }
        }
        std::fs::write(format!("{file}.rs.out"), out).unwrap();
    }
}
