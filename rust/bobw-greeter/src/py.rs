//! The few Python behaviours the greeter relied on, done by hand.

/// str.isspace: Unicode whitespace plus the four information separators \x1c-\x1f.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// str.strip()
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// str.split() with no arguments
pub fn split(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|p| !p.is_empty()).collect()
}

/// str.splitlines()
pub fn splitlines(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}') {
            out.push(&s[start..i]);
            let mut end = i + c.len_utf8();
            if c == '\r' {
                if let Some(&(_, '\n')) = it.peek() {
                    it.next();
                    end += 1;
                }
            }
            start = end;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// int(text): surrounding whitespace, a sign, ASCII digits with single underscores between them
pub fn int(s: &str) -> Option<i128> {
    let t = strip(s);
    let (neg, digits) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    let mut n: i128 = 0;
    for c in digits.chars() {
        if c == '_' {
            continue;
        }
        // any Unicode decimal digit, as Python's int() takes them
        let d = unsafe { glib::ffi::g_unichar_digit_value(c as u32) };
        if d < 0 {
            return None;
        }
        n = n.checked_mul(10)?.checked_add(d as i128)?;
    }
    Some(if neg { -n } else { n })
}

/// str.isprintable()
pub fn is_printable(s: &str) -> bool {
    use glib::ffi::*;
    s.chars().all(|c| {
        if c == ' ' {
            return true;
        }
        let t = unsafe { g_unichar_type(c as u32) };
        ![G_UNICODE_CONTROL, G_UNICODE_FORMAT, G_UNICODE_UNASSIGNED, G_UNICODE_PRIVATE_USE, G_UNICODE_SURROGATE,
          G_UNICODE_LINE_SEPARATOR, G_UNICODE_PARAGRAPH_SEPARATOR, G_UNICODE_SPACE_SEPARATOR]
            .contains(&t)
    })
}

/// A Python exception that ended the program: its last traceback line, then exit status 1.
pub fn crash(line: &str) -> ! {
    eprintln!("Traceback (most recent call last):\n{line}");
    std::process::exit(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ints() {
        assert_eq!(int(" 12\n"), Some(12));
        assert_eq!(int("-1_0"), Some(-10));
        assert_eq!(int("1__0"), None);
        assert_eq!(int("1.5"), None);
        assert_eq!(int(""), None);
        assert_eq!(int("\u{663}"), Some(3));
    }
    #[test]
    fn lines() {
        assert_eq!(splitlines("a\r\nb\rc\n"), vec!["a", "b", "c"]);
        assert_eq!(splitlines("a\n\nb"), vec!["a", "", "b"]);
    }
}
