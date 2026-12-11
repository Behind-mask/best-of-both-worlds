"""Swipe typing for the Onboard touch keyboard: slide a finger over the letters of a
word without lifting, and the word is typed. Used by touch-gestures, which sees every
touch first and hands this module the finger's path.

  KeyMap    where each letter key is on the screen. Onboard's own layout code (the
            onboard-keys helper) says which key comes where in each row; a picture of
            the keyboard on the screen gives the exact rectangles. The two are matched
            row by row from the left, so the result is exact at any size.
  Decoder   turns a path into words: each word's "ideal" path through its key centres
            is compared with the finger's path (both resampled to the same number of
            points), and common words count for more. Word list: Onboard's English
            language model (42,000 words with how often each is used).
"""
import json
import math
import os
import re
import subprocess

HERE = os.path.dirname(os.path.abspath(__file__))
MODELS = ("/usr/share/onboard/models/en_US.lm", "/usr/share/onboard/models/en_GB.lm")
DICT = "/usr/share/dict/words"
N = 32                       # points a path is resampled to
DARK = 25                    # keyboard pixels this dark (0-255) are the gaps between keys


def rows_of(gray, w, h):
    """Key rectangles (x0, y0, x1, y1) per row, from a grayscale picture (bytes) of the
    keyboard: rows are bands where a quarter of the width is key; keys are the light
    runs along the middle line of each band."""
    fill = [sum(1 for v in gray[y * w:(y + 1) * w] if v > DARK) for y in range(h)]
    bands, start = [], None
    for y, c in enumerate(fill + [0]):
        if c > w * 0.25 and start is None:
            start = y
        elif c <= w * 0.25 and start is not None:
            if y - start >= 8:
                bands.append((start, y))
            start = None
    rows = []
    for y0, y1 in bands:
        line = gray[((y0 + y1) // 2) * w:((y0 + y1) // 2 + 1) * w] + b"\0"
        keys, x0 = [], None
        for x, v in enumerate(line):
            if v > DARK and x0 is None:
                x0 = x
            elif v <= DARK and x0 is not None:
                if x - x0 >= 6:
                    keys.append((x0, y0, x, y1))
                x0 = None
        rows.append(keys)
    return rows


def edges(line):
    """Where keys start and end along one row of pixels (grayscale bytes)."""
    out, inside = [], False
    for x, v in enumerate(bytes(line) + b"\0"):
        if (v > DARK) != inside:
            inside = not inside
            out.append(x)
    return tuple(out)


def close(a, b, slack=3):
    return len(a) == len(b) and all(abs(u - v) <= slack for u, v in zip(a, b))


class KeyMap:
    """Letter -> (centre x, centre y) on the screen, for one keyboard window."""

    def __init__(self):
        self.size = None          # (w, h) the probe was made for
        self.probe = None         # [[id, label, x, y, w, h], ...] from onboard-keys
        self.letters = {}         # "a" -> (cx, cy), relative to the keyboard window
        self.rects = []           # (x0, y0, x1, y1, letter) relative, for hit tests
        self.mids = []            # the middle line of each row of keys (y in the window)...
        self.sig = []             # ...and edges() along it, while the letters are shown
        self.key_w = 0.0          # key pitch across and between rows: distances in the
        self.key_h = 0.0          # decoder are measured in these, as the keys are wide and flat

    def need_probe(self, w, h):
        return self.size != (w, h)

    def run_probe(self, w, h):
        """Slow (Onboard's code loads in about a second): run it off the main loop."""
        try:
            out = subprocess.run([os.path.join(HERE, "onboard-keys"), str(w), str(h)],
                                 capture_output=True, text=True, timeout=30).stdout
            probe = [json.loads(l) for l in out.splitlines() if l.startswith("[")]
        except (OSError, ValueError, subprocess.SubprocessError):
            probe = []
        return (w, h), probe

    def set_probe(self, size, probe):
        self.size, self.probe = size, probe
        self.letters, self.rects, self.mids, self.sig = {}, [], [], []

    def calibrate(self, gray, w, h):
        """Matches the probe with a picture of the keyboard showing its letters."""
        if not self.probe:
            return False
        rows = rows_of(gray, w, h)
        letters, rects = {}, []
        for keys in rows:
            y0, y1 = keys[0][1], keys[0][3]
            want = sorted((k for k in self.probe if k[3] < y1 and k[3] + k[5] > y0),
                          key=lambda k: k[2])
            for (x0, ky0, x1, ky1), k in zip(keys, want):   # from the left: the letters
                label = k[1] or ""
                if len(label) == 1 and label.isalpha() and label.lower() not in letters:
                    letters[label.lower()] = ((x0 + x1) / 2, (ky0 + ky1) / 2)
                    rects.append((x0, ky0, x1, ky1, label.lower()))
        if len(letters) < 20:
            return False
        self.letters, self.rects = letters, rects
        self.key_w = sum(r[2] - r[0] for r in rects) / len(rects)
        ys = sorted({round(r[1]) for r in rects})
        self.key_h = (ys[-1] - ys[0]) / (len(ys) - 1) if len(ys) > 1 else self.key_w
        self.mids = [(keys[0][1] + keys[0][3]) // 2 for keys in rows]
        self.sig = [edges(gray[m * w:(m + 1) * w]) for m in self.mids]
        return True

    def showing_letters(self, lines):
        """lines: a row of pixels at each of self.mids, from the keyboard right now.
        False while Onboard shows another layer (numbers, symbols, emoji)."""
        return bool(self.sig) and all(close(edges(l), s) for l, s in zip(lines, self.sig))

    def ready(self):
        return bool(self.letters)

    def letter_at(self, x, y):
        for x0, y0, x1, y1, ch in self.rects:
            if x0 <= x < x1 and y0 <= y < y1:
                return ch
        return None


def resample(points, n=N):
    """n points evenly spaced along the polyline."""
    if len(points) == 1:
        return [points[0]] * n
    seg = [math.dist(points[i], points[i + 1]) for i in range(len(points) - 1)]
    total = sum(seg)
    if total == 0:
        return [points[0]] * n
    out, i, done = [], 0, 0.0
    for k in range(n):
        target = total * k / (n - 1)
        while i < len(seg) - 1 and done + seg[i] < target:
            done += seg[i]
            i += 1
        f = 0.0 if seg[i] == 0 else min(1.0, (target - done) / seg[i])
        (ax, ay), (bx, by) = points[i], points[i + 1]
        out.append((ax + (bx - ax) * f, ay + (by - ay) * f))
    return out


def load_words():
    """{word: count}, lower-case letters (and ') only."""
    words = {}
    for path in MODELS:
        try:
            with open(path, encoding="utf-8") as f:
                in_one = False
                for line in f:
                    if line.startswith("\\1-grams"):
                        in_one = True
                        continue
                    if in_one and line.startswith("\\"):
                        break
                    if in_one:
                        parts = line.split()
                        if len(parts) == 2 and parts[0].isdigit():
                            w = parts[1]
                            if re.fullmatch(r"[a-z][a-z']*", w):
                                words[w] = max(words.get(w, 0), int(parts[0]))
            if words:
                break
        except OSError:
            continue
    if not words:                       # no Onboard model: plain word list, no counts
        try:
            for line in open(DICT, encoding="utf-8", errors="ignore"):
                w = line.strip()
                if re.fullmatch(r"[a-z]+", w):
                    words[w] = 1
        except OSError:
            pass
    for w in ("i", "a"):
        words.setdefault(w, 100000)
    return words


class Decoder:
    def __init__(self, words=None):
        self.words = words if words is not None else load_words()
        self.by_ends = {}                # (first, last) -> [(word, letters-only key path, log count)]
        for w, c in self.words.items():
            keys = re.sub(r"[^a-z]", "", w)
            if not keys:
                continue
            path = keys[0] + "".join(b for a, b in zip(keys, keys[1:]) if a != b)
            self.by_ends.setdefault((path[0], path[-1]), []).append((w, path, math.log(c + 1)))
        self.cache = {}                  # key path -> resampled ideal path (per KeyMap)
        self.cache_for = None

    # how much each part counts (tuned on simulated swipes)
    W_LOC, W_ENDS, W_COUNT = 10.0, 8.0, 0.5

    def decode(self, path, km, best=4):
        """The best words for a finger path (window-relative points), best first."""
        if len(path) < 2 or not km.ready():
            return []
        if self.cache_for is not km.letters:
            self.cache, self.cache_for = {}, km.letters
            self.units = {ch: (x / km.key_w, y / km.key_h) for ch, (x, y) in km.letters.items()}
        letters, kw = self.units, 1.0
        path = [(x / km.key_w, y / km.key_h) for x, y in path]
        p = resample(path)
        step = max(1, len(path) // 80)
        pts = path[::step] + ([path[-1]] if (len(path) - 1) % step else [])

        def near(pt, radius):
            return [ch for ch, c in letters.items() if math.dist(c, pt) <= radius]

        def visits(keys):
            """The finger passes near each letter, in the word's order."""
            at = 0
            for ch in keys[1:-1]:
                c, thr = letters[ch], 0.9 * kw
                i = at
                while i < len(pts) and math.dist(c, pts[i]) > thr:
                    i += 1               # the finger's first approach to this letter...
                if i == len(pts):
                    return False
                while i + 1 < len(pts) and math.dist(c, pts[i + 1]) <= math.dist(c, pts[i]):
                    i += 1               # ...and its closest point on that approach
                at = i
            return True

        starts, ends = near(path[0], 1.3 * kw), near(path[-1], 1.3 * kw)
        scored = []
        for a in starts:
            da = math.dist(path[0], letters[a]) ** 2
            for b in ends:
                ends_cost = self.W_ENDS * (da + math.dist(path[-1], letters[b]) ** 2)
                for w, keys, logc in self.by_ends.get((a, b), ()):
                    if len(keys) > 2 and not visits(keys):
                        continue
                    ideal = self.cache.get(keys)
                    if ideal is None:
                        ideal = self.cache[keys] = resample([letters[ch] for ch in keys])
                    d = sum(math.dist(u, v) for u, v in zip(p, ideal)) / N
                    scored.append((self.W_LOC * d * d + ends_cost - self.W_COUNT * logc, w))
        scored.sort()
        out = []
        for _, w in scored:
            if w not in out:
                out.append(w)
            if len(out) == best:
                break
        return out
