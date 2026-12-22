//! The bits of Python the Python Settings relied on, giving the same results.

/// str.isspace()
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// str.casefold(), for the letters that fold differently from lowercasing
pub fn casefold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            'ß' | 'ẞ' => out.push_str("ss"),
            'ς' => out.push('σ'),
            'ſ' => out.push('s'),
            'ﬀ' => out.push_str("ff"),
            'ﬁ' => out.push_str("fi"),
            'ﬂ' => out.push_str("fl"),
            'ﬃ' => out.push_str("ffi"),
            'ﬄ' => out.push_str("ffl"),
            'ﬅ' | 'ﬆ' => out.push_str("st"),
            _ => out.extend(c.to_lowercase()),
        }
    }
    out
}

/// str.strip() / str.split()
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}
pub fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(is_space).filter(|w| !w.is_empty())
}

/// str.splitlines()
pub fn splitlines(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            '\r' => {
                if it.peek() == Some(&'\n') {
                    it.next();
                }
                out.push(std::mem::take(&mut cur));
            }
            '\n' | '\x0b' | '\x0c' | '\x1c' | '\x1d' | '\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}' => {
                out.push(std::mem::take(&mut cur))
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// shlex.split (POSIX mode); Err as Python raised ValueError
pub fn shlex_split(s: &str) -> Result<Vec<String>, &'static str> {
    let mut out = Vec::new();
    let mut tok = String::new();
    let mut have = false; // a token was started (also by empty quotes)
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            ' ' | '\t' | '\r' | '\n' => {
                if have {
                    out.push(std::mem::take(&mut tok));
                    have = false;
                }
            }
            '\\' => match it.next() {
                Some(n) => {
                    tok.push(n);
                    have = true;
                }
                None => return Err("No escaped character"),
            },
            '\'' => {
                have = true;
                loop {
                    match it.next() {
                        Some('\'') => break,
                        Some(n) => tok.push(n),
                        None => return Err("No closing quotation"),
                    }
                }
            }
            '"' => {
                have = true;
                loop {
                    match it.next() {
                        Some('"') => break,
                        Some('\\') => match it.next() {
                            Some(n @ ('"' | '\\')) => tok.push(n),
                            Some(n) => {
                                tok.push('\\');
                                tok.push(n);
                            }
                            None => return Err("No closing quotation"),
                        },
                        Some(n) => tok.push(n),
                        None => return Err("No closing quotation"),
                    }
                }
            }
            _ => {
                tok.push(c);
                have = true;
            }
        }
    }
    if have {
        out.push(tok);
    }
    Ok(out)
}

/// os.path.basename
pub fn basename(p: &str) -> &str {
    &p[p.rfind('/').map_or(0, |i| i + 1)..]
}

pub fn isfile(p: &str) -> bool {
    std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

pub fn isdir(p: &str) -> bool {
    std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// os.path.realpath (strict=False): links resolved; a path that does not exist kept as given
pub fn realpath(p: &str) -> String {
    if let Ok(r) = std::fs::canonicalize(p) {
        return r.to_string_lossy().into_owned();
    }
    let abs = if p.starts_with('/') {
        p.to_string()
    } else {
        format!("{}/{p}", std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default())
    };
    // resolve the longest part that exists, keep the rest
    let parts: Vec<&str> = abs.split('/').collect();
    for n in (1..parts.len()).rev() {
        let head = parts[..n].join("/");
        if let Ok(r) = std::fs::canonicalize(if head.is_empty() { "/" } else { &head }) {
            let mut out = r.to_string_lossy().into_owned();
            for part in &parts[n..] {
                match *part {
                    "" | "." => {}
                    ".." => {
                        if let Some(i) = out.rfind('/') {
                            out.truncate(i.max(1));
                        }
                    }
                    s => {
                        if !out.ends_with('/') {
                            out.push('/');
                        }
                        out.push_str(s);
                    }
                }
            }
            return out;
        }
    }
    abs
}

/// shutil.which
pub fn which(cmd: &str) -> Option<String> {
    let ok = |p: &str| {
        let c = std::ffi::CString::new(p).ok();
        c.is_some_and(|c| unsafe { libc::access(c.as_ptr(), libc::X_OK) } == 0) && !isdir(p) && std::fs::metadata(p).is_ok()
    };
    if cmd.contains('/') {
        return ok(cmd).then(|| cmd.to_string());
    }
    let path = std::env::var("PATH").unwrap_or_else(|_| "/bin:/usr/bin".into());
    for d in path.split(':') {
        let d = if d.is_empty() { "." } else { d };
        let full = if d.ends_with('/') { format!("{d}{cmd}") } else { format!("{d}/{cmd}") };
        if ok(&full) {
            return Some(full);
        }
    }
    None
}

/// The GError the way Python prints one: "domain: message (code)"
pub fn gerror(e: &glib::Error) -> String {
    use glib::translate::ToGlibPtr;
    let raw: *const glib::ffi::GError = e.to_glib_none().0;
    let (domain, code) = unsafe {
        let d = glib::ffi::g_quark_to_string((*raw).domain);
        (std::ffi::CStr::from_ptr(d).to_string_lossy().into_owned(), (*raw).code)
    };
    format!("{domain}: {} ({code})", e.message())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shlex() {
        assert_eq!(shlex_split(r#"a "b c" 'd e' f\ g "h\"i" "j\k" ''"#).unwrap(),
                   vec!["a", "b c", "d e", "f g", "h\"i", "j\\k", ""]);
        assert!(shlex_split("a 'b").is_err());
        assert!(shlex_split("a \\").is_err());
    }
    #[test]
    fn lines() {
        assert_eq!(splitlines("a\r\nb\rc\n\nd"), vec!["a", "b", "c", "", "d"]);
        assert_eq!(splitlines("a\n"), vec!["a"]);
    }
}
