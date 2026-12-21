//! Dates and times as the Python widgets used them: days since 1970-01-01, Unix seconds, the
//! local zone through libc (the same strftime, so the same words and the same locale), and
//! other zones through GLib (the system's zoneinfo, as Python's zoneinfo).

use std::ffi::CString;

/// Days since 1970-01-01 of a (proleptic Gregorian) date.
pub fn days(y: i32, m: u32, d: u32) -> i32 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i32 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i32 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// (year, month, day) of a day number.
pub fn ymd(z: i32) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i32::from(m <= 2), m, d)
}

/// Monday 0 ... Sunday 6, as Python's weekday().
pub fn weekday(z: i32) -> u32 {
    (z + 3).rem_euclid(7) as u32
}

pub fn month_len(y: i32, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (days(ny, nm, 1) - days(y, m, 1)) as u32
}

/// A date that exists (Python's date() raises ValueError otherwise).
pub fn valid(y: i32, m: u32, d: u32) -> Option<i32> {
    ((1..=9999).contains(&y) && (1..=12).contains(&m) && d >= 1 && d <= month_len(y, m)).then(|| days(y, m, d))
}

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn local_tm(ts: i64) -> libc::tm {
    let t = ts as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&t, &mut tm) };
    tm
}

/// (day number, seconds into the day, UTC offset in seconds) of a moment, in local time.
pub fn local(ts: i64) -> (i32, i32, i64) {
    let tm = local_tm(ts);
    (days(tm.tm_year + 1900, tm.tm_mon as u32 + 1, tm.tm_mday as u32),
     tm.tm_hour * 3600 + tm.tm_min * 60 + tm.tm_sec, tm.tm_gmtoff)
}

pub fn local_day(ts: i64) -> i32 {
    local(ts).0
}

pub fn today() -> i32 {
    local_day(now() as i64)
}

/// The moment a local wall-clock time names.
pub fn local_ts(day: i32, secs: i64) -> i64 {
    let (y, m, d) = ymd(day + secs.div_euclid(86400) as i32);
    let s = secs.rem_euclid(86400);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = y - 1900;
    tm.tm_mon = m as i32 - 1;
    tm.tm_mday = d as i32;
    tm.tm_hour = (s / 3600) as i32;
    tm.tm_min = (s % 3600 / 60) as i32;
    tm.tm_sec = (s % 60) as i32;
    tm.tm_isdst = -1;
    unsafe { libc::mktime(&mut tm) as i64 }
}

fn strftime_tm(fmt: &str, tm: &libc::tm) -> String {
    let Ok(f) = CString::new(fmt) else { return String::new() };
    let mut buf = vec![0u8; 256];
    let n = unsafe { libc::strftime(buf.as_mut_ptr() as *mut libc::c_char, buf.len(), f.as_ptr(), tm) };
    buf.truncate(n);
    String::from_utf8_lossy(&buf).into_owned()
}

/// strftime of a moment in local time.
pub fn fmt_ts(fmt: &str, ts: i64) -> String {
    strftime_tm(fmt, &local_tm(ts))
}

/// strftime of a date (at midnight), as Python's date.strftime.
pub fn fmt_day(fmt: &str, day: i32) -> String {
    let (y, m, d) = ymd(day);
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    tm.tm_year = y - 1900;
    tm.tm_mon = m as i32 - 1;
    tm.tm_mday = d as i32;
    tm.tm_wday = ((weekday(day) + 1) % 7) as i32;
    tm.tm_yday = day - days(y, 1, 1);
    tm.tm_isdst = -1;
    strftime_tm(fmt, &tm)
}

/// "2026-12-21": Python's date.isoformat().
pub fn iso_day(day: i32) -> String {
    let (y, m, d) = ymd(day);
    format!("{y:04}-{m:02}-{d:02}")
}

/// A local moment as Python's aware isoformat(): "2026-12-21T15:00:00+05:30".
pub fn iso_local(ts: i64) -> String {
    let (day, s, off) = local(ts);
    let sign = if off < 0 { '-' } else { '+' };
    let o = off.abs();
    let mut z = format!("{sign}{:02}:{:02}", o / 3600, o % 3600 / 60);
    if o % 60 != 0 {
        z += &format!(":{:02}", o % 60);
    }
    format!("{}T{:02}:{:02}:{:02}{z}", iso_day(day), s / 3600, s % 3600 / 60, s % 60)
}

/// A date as Python's date.fromisoformat reads it: YYYY-MM-DD or YYYYMMDD.
pub fn parse_iso_day(s: &str) -> Option<i32> {
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<u32> {
        let t = s.get(r)?;
        t.bytes().all(|c| c.is_ascii_digit()).then(|| t.parse().ok())?
    };
    let (y, m, d) = match b.len() {
        10 if b[4] == b'-' && b[7] == b'-' => (num(0..4)?, num(5..7)?, num(8..10)?),
        8 => (num(0..4)?, num(4..6)?, num(6..8)?),
        _ => return None,
    };
    valid(y as i32, m, d)
}

/// A time of day as Python's time.fromisoformat: HH, HH:MM, HH:MM:SS (or without colons),
/// with optional fractions. Seconds into the day.
pub fn parse_iso_time(s: &str) -> Option<i64> {
    let s = s.split(['.', ',']).next()?;
    let digits: String = if s.contains(':') {
        let parts: Vec<&str> = s.split(':').collect();
        if parts.len() > 3 || parts.iter().any(|p| p.len() != 2) {
            return None;
        }
        parts.concat()
    } else {
        s.to_string()
    };
    if !digits.bytes().all(|c| c.is_ascii_digit()) || ![2, 4, 6].contains(&digits.len()) {
        return None;
    }
    let n = |i: usize| -> i64 { digits.get(i..i + 2).and_then(|t| t.parse().ok()).unwrap_or(0) };
    let (h, m, sec) = (n(0), n(2), n(4));
    (h < 24 && m < 60 && sec < 60).then_some(h * 3600 + m * 60 + sec)
}

/// A moment as Python's datetime.fromisoformat reads the ones the widgets write
/// ("2026-12-21T15:00:00+05:30"); without a zone it is local time.
pub fn parse_iso_moment(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.len() < 10 {
        return None;
    }
    let day = parse_iso_day(&s[..10])?;
    let rest = &s[10..];
    if rest.is_empty() {
        return Some(local_ts(day, 0));
    }
    let rest = rest.strip_prefix(['T', ' '])?;
    let (time, zone) = match rest.find(['+', '-', 'Z']) {
        Some(i) => (&rest[..i], Some(&rest[i..])),
        None => (rest, None),
    };
    let secs = parse_iso_time(time)?;
    match zone {
        None => Some(local_ts(day, secs)),
        Some("Z") => Some(day as i64 * 86400 + secs),
        Some(z) => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            let off = parse_iso_time(&z[1..])?;
            Some(day as i64 * 86400 + secs - sign * off)
        }
    }
}

/// A time zone of the iCal data: UTC ("Z"), the local zone, or a named zone.
#[derive(Clone)]
pub enum Tz {
    Utc,
    Local,
    Zone(String, glib::TimeZone),
}

extern "C" {
    fn g_time_zone_new_identifier(id: *const libc::c_char) -> *mut glib::ffi::GTimeZone;
}

impl Tz {
    /// A zone by its IANA name, when the system knows it (Python: ZoneInfo(name)).
    pub fn named(name: &str) -> Option<Tz> {
        if name.is_empty() || name.starts_with('/') || name.split('/').any(|p| p == ".." || p == ".") {
            return None;
        }
        let c = CString::new(name).ok()?;
        let p = unsafe { g_time_zone_new_identifier(c.as_ptr()) };
        if p.is_null() {
            return None;
        }
        let tz: glib::TimeZone = unsafe { glib::translate::from_glib_full(p) };
        Some(Tz::Zone(name.to_string(), tz))
    }

    /// Python compares datetimes of one tzinfo object by their wall clocks.
    pub fn same(&self, other: &Tz) -> bool {
        match (self, other) {
            (Tz::Utc, Tz::Utc) | (Tz::Local, Tz::Local) => true,
            (Tz::Zone(a, _), Tz::Zone(b, _)) => a == b,
            _ => false,
        }
    }

    /// The moment a wall-clock time in this zone names.
    pub fn ts(&self, day: i32, secs: i64) -> i64 {
        match self {
            Tz::Utc => day as i64 * 86400 + secs,
            Tz::Local => local_ts(day, secs),
            Tz::Zone(_, tz) => {
                let day = day + secs.div_euclid(86400) as i32;
                let s = secs.rem_euclid(86400);
                let (y, m, d) = ymd(day);
                glib::DateTime::new(tz, y, m as i32, d as i32, (s / 3600) as i32, (s % 3600 / 60) as i32,
                    (s % 60) as f64)
                    .map(|t| t.to_unix())
                    .unwrap_or(day as i64 * 86400 + s)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn civil() {
        for z in -800000..800000 {
            let (y, m, d) = ymd(z);
            assert_eq!(days(y, m, d), z);
        }
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(weekday(days(2026, 12, 21)), 0);
        assert_eq!(month_len(2024, 2), 29);
        assert_eq!(parse_iso_time("09:30"), Some(9 * 3600 + 1800));
        assert_eq!(parse_iso_moment("2026-12-21T15:00:00+05:30"), Some(days(2026, 12, 21) as i64 * 86400 + 9 * 3600 + 1800));
    }
}
