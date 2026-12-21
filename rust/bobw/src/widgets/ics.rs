//! iCal (.ics) calendars: the events and their repeats (RRULE), with moved and cancelled
//! occurrences, as the Python Calendar widget read them.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use regex::Regex;

use super::when::{self, Tz};

pub type Params = HashMap<String, String>;
/// One VEVENT: each property name with its (parameters, value) lines.
pub type VEvent = HashMap<String, Vec<(Params, String)>>;

/// A moment of an event: a whole day, or a time (Unix seconds).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum T {
    Day(i32),
    At(i64),
}

#[derive(Clone, Debug)]
pub struct Event {
    pub title: String,
    pub start: T,
    pub end: T,
    pub location: String,
    pub desc: String,
    pub link: String,
    pub color: String,
    pub cal: String,
    pub local_id: Option<String>,
}

impl Event {
    pub fn all_day(&self) -> bool {
        matches!(self.start, T::Day(_))
    }

    pub fn start_ts(&self) -> i64 {
        match self.start {
            T::Day(d) => when::local_ts(d, 0),
            T::At(t) => t,
        }
    }

    pub fn end_ts(&self) -> i64 {
        match self.end {
            T::Day(d) => when::local_ts(d, 0),
            T::At(t) => t,
        }
    }

    /// The first and last day it is on.
    pub fn day_span(&self) -> (i32, i32) {
        match (self.start, self.end) {
            (T::Day(s), T::Day(e)) => (s, (e - 1).max(s)),
            (T::At(s), T::At(e)) => {
                let sd = when::local_day(s);
                (sd, if e > s { when::local_day(e - 1) } else { sd })
            }
            (s, _) => {
                let d = match s {
                    T::Day(d) => d,
                    T::At(t) => when::local_day(t),
                };
                (d, d)
            }
        }
    }
}

/// What Python raised: a ValueError skips the one event; anything else (a TypeError) the
/// whole calendar.
#[derive(Debug)]
pub enum Fail {
    Value(String),
    Type(String),
}


pub const LINK_RE: &str = r#"https://(?:teams\.microsoft\.com|teams\.live\.com|[\w.-]*zoom\.us|meet\.google\.com|[\w.-]*webex\.com|meet\.jit\.si|whereby\.com|[\w.-]*gotomeeting\.com|app\.slack\.com/huddle|discord\.gg)[^\s<>"'\\)\]]*"#;

pub fn link_in(text: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(LINK_RE).unwrap())
        .find(text)
        .map(|m| m.as_str().to_string())
        .unwrap_or_default()
}

const WIN_TZ: &[(&str, &str)] = &[
    ("India Standard Time", "Asia/Kolkata"), ("Sri Lanka Standard Time", "Asia/Colombo"),
    ("Pacific Standard Time", "America/Los_Angeles"), ("Mountain Standard Time", "America/Denver"),
    ("Central Standard Time", "America/Chicago"), ("Eastern Standard Time", "America/New_York"),
    ("GMT Standard Time", "Europe/London"), ("W. Europe Standard Time", "Europe/Berlin"),
    ("Romance Standard Time", "Europe/Paris"), ("Central Europe Standard Time", "Europe/Budapest"),
    ("Central European Standard Time", "Europe/Warsaw"), ("E. Europe Standard Time", "Europe/Chisinau"),
    ("FLE Standard Time", "Europe/Kiev"), ("GTB Standard Time", "Europe/Bucharest"),
    ("Russian Standard Time", "Europe/Moscow"), ("Arabian Standard Time", "Asia/Dubai"),
    ("Arab Standard Time", "Asia/Riyadh"), ("Pakistan Standard Time", "Asia/Karachi"),
    ("Bangladesh Standard Time", "Asia/Dhaka"), ("Nepal Standard Time", "Asia/Kathmandu"),
    ("SE Asia Standard Time", "Asia/Bangkok"), ("Singapore Standard Time", "Asia/Singapore"),
    ("China Standard Time", "Asia/Shanghai"), ("Tokyo Standard Time", "Asia/Tokyo"),
    ("Korea Standard Time", "Asia/Seoul"), ("AUS Eastern Standard Time", "Australia/Sydney"),
    ("New Zealand Standard Time", "Pacific/Auckland"), ("UTC", "UTC"), ("Coordinated Universal Time", "UTC"),
    ("South Africa Standard Time", "Africa/Johannesburg"), ("Egypt Standard Time", "Africa/Cairo"),
    ("E. South America Standard Time", "America/Sao_Paulo"), ("Canada Central Standard Time", "America/Regina"),
    ("US Mountain Standard Time", "America/Phoenix"), ("Alaskan Standard Time", "America/Anchorage"),
    ("Hawaiian Standard Time", "Pacific/Honolulu"), ("Atlantic Standard Time", "America/Halifax"),
    ("Israel Standard Time", "Asia/Jerusalem"), ("Turkey Standard Time", "Europe/Istanbul"),
    ("Arabic Standard Time", "Asia/Baghdad"), ("West Asia Standard Time", "Asia/Tashkent"),
    ("Myanmar Standard Time", "Asia/Yangon"), ("Taipei Standard Time", "Asia/Taipei"),
    ("W. Australia Standard Time", "Australia/Perth"), ("E. Africa Standard Time", "Africa/Nairobi"),
    ("W. Central Africa Standard Time", "Africa/Lagos"), ("Morocco Standard Time", "Africa/Casablanca"),
];

fn tz_for(name: Option<&String>, aliases: &HashMap<String, String>) -> Tz {
    let Some(name) = name.filter(|n| !n.is_empty()) else { return Tz::Local };
    let name = name.trim_matches('"');
    let parts: Vec<&str> = name.split('/').collect();
    let tail = parts[parts.len().saturating_sub(2)..].join("/");
    let cands = [
        aliases.get(name).map(String::as_str),
        Some(name),
        WIN_TZ.iter().find(|(k, _)| *k == name).map(|(_, v)| *v),
        Some(tail.as_str()),
    ];
    for c in cands.into_iter().flatten() {
        if c.is_empty() {
            continue;
        }
        if let Some(tz) = Tz::named(c) {
            return tz;
        }
    }
    Tz::Local
}

/// A DTSTART-like value: a date, or a wall-clock time in a zone.
#[derive(Clone)]
pub enum When {
    Date(i32),
    Wall(i32, i64, Tz),
}

impl When {
    fn ts(&self) -> i64 {
        match self {
            When::Date(d) => when::local_ts(*d, 0),
            When::Wall(d, s, tz) => tz.ts(*d, *s),
        }
    }
    fn is_date(&self) -> bool {
        matches!(self, When::Date(_))
    }
    /// An EXDATE / RECURRENCE-ID key: the day, or the local time to the minute.
    fn key(&self) -> T {
        match self {
            When::Date(d) => T::Day(*d),
            When::Wall(..) => T::At(floor_minute(self.ts())),
        }
    }
}

fn floor_minute(ts: i64) -> i64 {
    ts - ts.rem_euclid(60)
}

fn digits(s: &str) -> Option<u32> {
    (!s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())).then(|| s.parse().ok())?
}

fn parse_dt(value: &str, params: &Params, aliases: &HashMap<String, String>) -> Result<When, Fail> {
    let value = value.trim();
    if params.get("VALUE").map(String::as_str) == Some("DATE") || (value.len() == 8 && value.bytes().all(|c| c.is_ascii_digit())) {
        let v = value.get(..8).unwrap_or(value);
        let d = (v.len() == 8)
            .then(|| Some((digits(&v[..4])?, digits(&v[4..6])?, digits(&v[6..8])?)))
            .flatten()
            .and_then(|(y, m, d)| when::valid(y as i32, m, d));
        return d.map(When::Date).ok_or_else(|| Fail::Value(format!("time data '{v}' does not match format '%Y%m%d'")));
    }
    let utc = value.ends_with('Z');
    let v = value.trim_end_matches('Z');
    let v = v.get(..15.min(v.len())).unwrap_or(v);
    let bad = || Fail::Value(format!("time data '{v}' does not match format '%Y%m%dT%H%M%S'"));
    if v.len() != 15 || v.as_bytes()[8] != b'T' {
        return Err(bad());
    }
    let (y, mo, d) = (digits(&v[..4]).ok_or_else(bad)?, digits(&v[4..6]).ok_or_else(bad)?, digits(&v[6..8]).ok_or_else(bad)?);
    let (h, mi, s) = (digits(&v[9..11]).ok_or_else(bad)?, digits(&v[11..13]).ok_or_else(bad)?, digits(&v[13..15]).ok_or_else(bad)?);
    let day = when::valid(y as i32, mo, d).ok_or_else(bad)?;
    if h > 23 || mi > 59 || s > 61 {
        return Err(bad());
    }
    let tz = if utc { Tz::Utc } else { tz_for(params.get("TZID"), aliases) };
    Ok(When::Wall(day, (h * 3600 + mi * 60 + s.min(59)) as i64, tz))
}

/// An iCal DURATION in seconds, as Python's parse_duration (None when it does not start
/// like one).
fn parse_duration(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut sign = 1;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        sign = if b[i] == b'-' { -1 } else { 1 };
        i += 1;
    }
    if i >= b.len() || b[i] != b'P' {
        return None;
    }
    i += 1;
    // an optional number followed by one letter (backtracks when the letter is not there)
    let take = |i: &mut usize, unit: u8| -> i64 {
        let start = *i;
        let mut j = start;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > start && j < b.len() && b[j] == unit {
            *i = j + 1;
            s[start..j].parse().unwrap_or(0)
        } else {
            0
        }
    };
    let w = take(&mut i, b'W');
    let d = take(&mut i, b'D');
    let (mut h, mut m, mut sec) = (0, 0, 0);
    if i < b.len() && b[i] == b'T' {
        i += 1;
        h = take(&mut i, b'H');
        m = take(&mut i, b'M');
        sec = take(&mut i, b'S');
    }
    Some(sign * (((w * 7 + d) * 24 + h) * 3600 + m * 60 + sec))
}

pub fn unescape(s: &str) -> String {
    s.replace("\\n", "\n").replace("\\N", "\n").replace("\\,", ",").replace("\\;", ";").replace("\\\\", "\\")
}

/// Every VEVENT, and the zone aliases (TZID -> X-LIC-LOCATION).
pub fn parse_ics(text: &str) -> (Vec<VEvent>, HashMap<String, String>) {
    let mut lines: Vec<String> = Vec::new();
    for raw in text.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        if (raw.starts_with(' ') || raw.starts_with('\t')) && !lines.is_empty() {
            lines.last_mut().unwrap().push_str(&raw[1..]);
        } else {
            lines.push(raw.to_string());
        }
    }
    let (mut events, mut aliases) = (Vec::new(), HashMap::new());
    let mut cur: Option<VEvent> = None;
    let mut tzid: Option<String> = None;
    let mut stack: Vec<String> = Vec::new();
    for line in &lines {
        let Some((head, value)) = line.split_once(':') else { continue };
        let mut parts = head.split(';');
        let name = parts.next().unwrap_or("").to_uppercase();
        let mut params = Params::new();
        for p in parts {
            if let Some((k, v)) = p.split_once('=') {
                params.insert(k.to_uppercase(), v.to_string());
            }
        }
        if name == "BEGIN" {
            stack.push(value.to_uppercase());
            if value.to_uppercase() == "VEVENT" && stack.len() <= 2 {
                cur = Some(VEvent::new());
            }
            continue;
        }
        if name == "END" {
            stack.pop();
            if value.to_uppercase() == "VEVENT" && cur.is_some() && !stack.iter().any(|s| s == "VEVENT") {
                events.push(cur.take().unwrap());
            }
            continue;
        }
        match stack.last().map(String::as_str) {
            Some("VTIMEZONE") => {
                if name == "TZID" {
                    tzid = Some(value.to_string());
                } else if name == "X-LIC-LOCATION" {
                    if let Some(t) = tzid.as_ref().filter(|t| !t.is_empty()) {
                        aliases.insert(t.clone(), value.to_string());
                    }
                }
            }
            Some("VEVENT") => {
                if let Some(c) = cur.as_mut() {
                    c.entry(name).or_default().push((params, value.to_string()));
                }
            }
            _ => {}
        }
    }
    (events, aliases)
}

pub fn first<'a>(ev: &'a VEvent, key: &str) -> &'a str {
    ev.get(key).and_then(|v| v.first()).map(|(_, v)| v.as_str()).unwrap_or("")
}

/// Start and end of the event's occurrences between the days lo and hi.
pub fn expand(ev: &VEvent, aliases: &HashMap<String, String>, lo: i32, hi: i32) -> Result<Vec<(T, T)>, Fail> {
    let Some((p, v)) = ev.get("DTSTART").and_then(|v| v.first()) else { return Ok(vec![]) };
    let start = parse_dt(v, p, aliases)?;
    let end = match ev.get("DTEND").and_then(|v| v.first()) {
        Some((p, v)) => parse_dt(v, p, aliases)?,
        None => {
            let dur = parse_duration(first(ev, "DURATION"));
            match (&start, dur) {
                (When::Date(d), dur) => When::Date(d + dur.unwrap_or(86400).div_euclid(86400) as i32),
                (When::Wall(d, s, tz), dur) => When::Wall(*d, s + dur.unwrap_or(0), tz.clone()),
            }
        }
    };
    // the length: whole days, or seconds (by the wall clock within one zone, as Python)
    let length: i64 = match (&start, &end) {
        (When::Date(s), When::Date(e)) => (e - s) as i64,
        (When::Wall(sd, ss, stz), When::Wall(ed, es, etz)) => {
            if stz.same(etz) {
                (*ed as i64 - *sd as i64) * 86400 + es - ss
            } else {
                end.ts() - start.ts()
            }
        }
        (When::Wall(..), When::Date(_)) => {
            return Err(Fail::Type("unsupported operand type(s) for -: 'datetime.date' and 'datetime.datetime'".into()))
        }
        (When::Date(_), When::Wall(..)) => {
            return Err(Fail::Type("unsupported operand type(s) for -: 'datetime.datetime' and 'datetime.date'".into()))
        }
    };
    let all_day = start.is_date();
    let rrule = first(ev, "RRULE");
    if rrule.is_empty() {
        let t = |w: &When| match w {
            When::Date(d) => T::Day(*d),
            w => T::At(w.ts()),
        };
        return Ok(vec![(t(&start), t(&end))]);
    }

    let upper = rrule.to_uppercase();
    let rule: HashMap<&str, &str> = upper.split(';').filter_map(|kv| kv.split_once('=')).collect();
    let freq = rule.get("FREQ").copied().unwrap_or("DAILY");
    let interval: i64 = match rule.get("INTERVAL").copied().unwrap_or("1") {
        "" => 1,
        s => s.trim().parse().map_err(|_| Fail::Value(format!("invalid literal for int() with base 10: '{s}'")))?,
    };
    let count: Option<i64> = match rule.get("COUNT") {
        Some(s) => Some(s.trim().parse().map_err(|_| Fail::Value(format!("invalid literal for int() with base 10: '{s}'")))?),
        None => None,
    };
    let until = match rule.get("UNTIL") {
        Some(u) => Some(match parse_dt(u, &Params::new(), aliases)? {
            When::Date(d) => d,
            w => when::local_day(w.ts()),
        }),
        None => None,
    };
    const DAYS: [&str; 7] = ["MO", "TU", "WE", "TH", "FR", "SA", "SU"];
    let mut byday: Vec<(Option<i64>, u32)> = Vec::new();
    for d in rule.get("BYDAY").copied().unwrap_or("").split(',') {
        let d = d.trim();
        if d.len() < 2 || !d.is_char_boundary(d.len() - 2) {
            continue;
        }
        let (n, wd) = d.split_at(d.len() - 2);
        let Some(i) = DAYS.iter().position(|x| *x == wd) else { continue };
        let n = if n.is_empty() {
            None
        } else {
            let digits = n.strip_prefix(['+', '-']).unwrap_or(n);
            if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
                continue;
            }
            Some(n.parse::<i64>().map_err(|_| Fail::Value(format!("bad BYDAY {d}")))?)
        };
        byday.push((n, i as u32));
    }
    let mut bymonthday: Vec<i64> = Vec::new();
    for x in rule.get("BYMONTHDAY").copied().unwrap_or("").split(',') {
        let t = x.trim().trim_start_matches('-');
        if !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit()) {
            bymonthday.push(x.trim().parse().map_err(|_| Fail::Value(format!("invalid literal for int() with base 10: '{x}'")))?);
        }
    }
    let bymonth: Vec<u32> = rule
        .get("BYMONTH")
        .copied()
        .unwrap_or("")
        .split(',')
        .filter(|x| !x.trim().is_empty() && x.trim().bytes().all(|c| c.is_ascii_digit()))
        .filter_map(|x| x.trim().parse().ok())
        .collect();
    let mut exdates: HashSet<T> = HashSet::new();
    for (ep, evs) in ev.get("EXDATE").map(Vec::as_slice).unwrap_or(&[]) {
        for x in evs.split(',') {
            if let Ok(t) = parse_dt(x, ep, aliases) {
                exdates.insert(t.key());
            }
        }
    }

    let (sd, start_secs, start_tz) = match &start {
        When::Date(d) => (*d, 0, Tz::Local),
        When::Wall(d, s, tz) => (*d, *s, tz.clone()),
    };
    let week0 = sd - when::weekday(sd) as i32;
    let modulo = |a: i64| -> Result<i64, Fail> {
        if interval == 0 {
            Err(Fail::Type("integer modulo by zero".into()))
        } else {
            Ok(a.rem_euclid(interval))
        }
    };
    let nth = |n: Option<i64>, day: u32, last: u32| -> bool {
        match n {
            None => true,
            Some(n) if n > 0 => ((day - 1) / 7 + 1) as i64 == n,
            Some(n) if n < 0 => ((last - day) / 7 + 1) as i64 == -n,
            _ => false,
        }
    };
    let matches = |d: i32| -> Result<bool, Fail> {
        let (y, m, day) = when::ymd(d);
        let (sy, sm, sday) = when::ymd(sd);
        let wd = when::weekday(d);
        if !bymonth.is_empty() && !bymonth.contains(&m) {
            return Ok(false);
        }
        Ok(match freq {
            "DAILY" => modulo((d - sd) as i64)? == 0 && (byday.is_empty() || byday.iter().any(|(_, b)| *b == wd)),
            "WEEKLY" => {
                if modulo(((d - wd as i32 - week0) as i64).div_euclid(7))? != 0 {
                    return Ok(false);
                }
                if byday.is_empty() { wd == when::weekday(sd) } else { byday.iter().any(|(_, b)| *b == wd) }
            }
            "MONTHLY" => {
                if modulo(((y - sy) * 12 + m as i32 - sm as i32) as i64)? != 0 {
                    return Ok(false);
                }
                let last = when::month_len(y, m);
                if !byday.is_empty() {
                    byday.iter().any(|(n, b)| *b == wd && nth(*n, day, last))
                } else {
                    let days = if bymonthday.is_empty() { vec![sday as i64] } else { bymonthday.clone() };
                    days.iter().any(|&x| day as i64 == if x > 0 { x } else { last as i64 + 1 + x })
                }
            }
            "YEARLY" => {
                if modulo((y - sy) as i64)? != 0 {
                    return Ok(false);
                }
                if !byday.is_empty() && !bymonth.is_empty() {
                    let last = when::month_len(y, m);
                    byday.iter().any(|(n, b)| *b == wd && nth(*n, day, last))
                } else {
                    m == bymonth.first().copied().unwrap_or(sm)
                        && day as i64 == bymonthday.first().copied().unwrap_or(sday as i64)
                }
            }
            _ => false,
        })
    };

    let mut out = Vec::new();
    let mut n = 0i64;
    let mut d = sd;
    if count.is_none() && lo - 400 > d {
        d = lo - 400; // no count to keep: start near the window
    }
    while d <= hi {
        if until.is_some_and(|u| d > u) {
            break;
        }
        if matches(d)? {
            n += 1;
            let (s, e, key) = if all_day {
                (T::Day(d), T::Day(d + length as i32), T::Day(d))
            } else {
                let s = start_tz.ts(d, start_secs);
                (T::At(s), T::At(s + length), T::At(floor_minute(s)))
            };
            if !exdates.contains(&key) && d >= lo - 1 {
                out.push((s, e));
            }
            if count.is_some_and(|c| n >= c) {
                break;
            }
        }
        d += 1;
    }
    Ok(out)
}

fn key_of(t: T) -> T {
    match t {
        T::At(s) => T::At(floor_minute(s)),
        d => d,
    }
}

pub fn make_event(src: &VEvent, s: T, e: T, cal_name: &str, cal_color: &str) -> Event {
    let loc = unescape(first(src, "LOCATION"));
    let desc = unescape(first(src, "DESCRIPTION"));
    let url = first(src, "URL");
    let mut link = String::new();
    for key in ["X-MICROSOFT-SKYPETEAMSMEETINGURL", "X-GOOGLE-CONFERENCE"] {
        if !first(src, key).is_empty() {
            link = first(src, key).to_string();
        }
    }
    if link.is_empty() {
        link = link_in(&[loc.as_str(), url, desc.as_str()].join(" "));
    }
    let title = unescape(first(src, "SUMMARY"));
    Event {
        title: if title.is_empty() { "(No title)".into() } else { title },
        start: s,
        end: e,
        location: loc,
        desc,
        link,
        color: cal_color.to_string(),
        cal: cal_name.to_string(),
        local_id: None,
    }
}

/// The events of one calendar between the days lo and hi. Err: the calendar could not be
/// read at all.
pub fn events_from_ics(text: &str, cal_name: &str, cal_color: &str, lo: i32, hi: i32) -> Result<Vec<Event>, String> {
    let fatal = |f: Fail| match f {
        Fail::Type(m) | Fail::Value(m) => m,
    };
    let (vevents, aliases) = parse_ics(text);
    // moved or changed occurrences, by (series, occurrence), in the order first seen
    let mut overrides: Vec<((String, T), &VEvent)> = Vec::new();
    for ev in &vevents {
        if let Some((p, v)) = ev.get("RECURRENCE-ID").and_then(|v| v.first()) {
            if let Ok(t) = parse_dt(v, p, &aliases) {
                let k = (first(ev, "UID").to_string(), t.key());
                match overrides.iter_mut().find(|(kk, _)| *kk == k) {
                    Some(slot) => slot.1 = ev,
                    None => overrides.push((k, ev)),
                }
            }
        }
    }
    let mut out = Vec::new();
    for ev in &vevents {
        if ev.contains_key("RECURRENCE-ID") {
            continue;
        }
        let uid = first(ev, "UID");
        let occ = match expand(ev, &aliases, lo, hi) {
            Ok(o) => o,
            Err(Fail::Value(e)) => {
                eprintln!("desktop-widgets: skipped an event: {e}");
                continue;
            }
            Err(f) => return Err(fatal(f)),
        };
        for (mut s, mut e) in occ {
            let key = (uid.to_string(), key_of(s));
            let mut src = ev;
            if let Some(i) = overrides.iter().position(|(k, _)| *k == key) {
                src = overrides.remove(i).1;
                let mut alone = src.clone();
                alone.remove("RRULE");
                match expand(&alone, &aliases, lo, hi) {
                    Ok(v) if !v.is_empty() => (s, e) = v[0],
                    Ok(_) | Err(Fail::Value(_)) => {}
                    Err(f) => return Err(fatal(f)),
                }
            }
            if first(src, "STATUS").to_uppercase() == "CANCELLED" {
                continue;
            }
            out.push(make_event(src, s, e, cal_name, cal_color));
        }
    }
    for (_, src) in overrides {
        // moved occurrences of other series
        match expand(src, &aliases, lo, hi) {
            Ok(v) => {
                for (s, e) in v {
                    if first(src, "STATUS").to_uppercase() != "CANCELLED" {
                        out.push(make_event(src, s, e, cal_name, cal_color));
                    }
                }
            }
            Err(Fail::Value(_)) => {}
            Err(f) => return Err(fatal(f)),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("PT1H30M"), Some(5400));
        assert_eq!(parse_duration("-P1D"), Some(-86400));
        assert_eq!(parse_duration("P1W"), Some(7 * 86400));
        assert_eq!(parse_duration(""), None);
    }

    /// BOBW_ICS="file.ics LO HI" (days since 1970) prints the events, to compare with Python.
    #[test]
    fn dump() {
        let Ok(spec) = std::env::var("BOBW_ICS") else { return };
        let p: Vec<&str> = spec.split(' ').collect();
        let text = std::fs::read_to_string(p[0]).unwrap();
        let (lo, hi) = (p[1].parse().unwrap(), p[2].parse().unwrap());
        match events_from_ics(&text, "C", "#0A84FF", lo, hi) {
            Ok(evs) => {
                for e in evs {
                    let t = |t: T| match t {
                        T::Day(d) => when::iso_day(d),
                        T::At(s) => s.to_string(),
                    };
                    println!("EV {}|{}|{}|{}|{}", e.title, t(e.start), t(e.end), e.link, e.location.replace('\n', "\\n"));
                }
            }
            Err(e) => println!("ERR {e}"),
        }
    }
}
