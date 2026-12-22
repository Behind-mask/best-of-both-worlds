//! The bits of Python's standard library dock-recents relied on, with the same results:
//! urllib.parse.urlparse / unquote, shlex.join, str.split() / strip(), os.path.

/// Python's str.isspace()
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// `' '.join(s.split())`
pub fn squeeze(s: &str) -> String {
    s.split(is_space).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// `s[:n]` and `s[-n:]` count characters
pub fn chars(s: &str) -> usize {
    s.chars().count()
}
pub fn head(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}
pub fn tail(s: &str, n: usize) -> String {
    let c = chars(s);
    s.chars().skip(c.saturating_sub(n)).collect()
}

/// shlex.quote
pub fn quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    let safe = |b: u8| b.is_ascii_alphanumeric() || b"%+,-./:=@_".contains(&b);
    if s.bytes().all(safe) {
        return s.into();
    }
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

pub fn shlex_join(args: &[&str]) -> String {
    args.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ")
}

/// os.path.basename
pub fn basename(p: &str) -> &str {
    &p[p.rfind('/').map_or(0, |i| i + 1)..]
}

/// os.path.dirname
pub fn dirname(p: &str) -> String {
    let head = &p[..p.rfind('/').map_or(0, |i| i + 1)];
    if !head.is_empty() && head.chars().any(|c| c != '/') {
        head.trim_end_matches('/').into()
    } else {
        head.into()
    }
}

/// os.path.join(a, b)
pub fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') {
        b.into()
    } else if a.is_empty() || a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

pub fn exists(p: &str) -> bool {
    !p.is_empty() && std::fs::metadata(p).is_ok()
}

pub fn isdir(p: &str) -> bool {
    !p.is_empty() && std::fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// urllib.parse.unquote: %XX runs in the ASCII parts decoded as UTF-8, bad bytes as U+FFFD
pub fn unquote(s: &str) -> String {
    if !s.contains('%') {
        return s.into();
    }
    let mut out = String::new();
    let mut rest = s;
    while !rest.is_empty() {
        let n = rest.find(|c: char| !c.is_ascii()).unwrap_or(rest.len());
        let (ascii, more) = rest.split_at(n);
        out.push_str(&String::from_utf8_lossy(&unquote_bytes(ascii.as_bytes())));
        let m = more.find(|c: char| c.is_ascii()).unwrap_or(more.len());
        out.push_str(&more[..m]);
        rest = &more[m..];
    }
    out
}

fn unquote_bytes(b: &[u8]) -> Vec<u8> {
    let hex = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push(h * 16 + l);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

pub struct Url {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
}

const USES_PARAMS: [&str; 16] = [
    "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtsps", "rtspu", "sip",
    "sips", "mms", "sftp", "tel",
];

/// urllib.parse.urlparse (scheme, netloc and path; Err where Python raised ValueError)
pub fn urlparse(url: &str) -> Result<Url, String> {
    let url: String = url.trim_start_matches(|c: char| c <= ' ').chars().filter(|&c| !matches!(c, '\t' | '\r' | '\n')).collect();
    let mut scheme = String::new();
    let mut rest = url.as_str();
    if let Some(i) = url.find(':') {
        let s = &url[..i];
        if i > 0
            && s.as_bytes()[0].is_ascii_alphabetic()
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"+-.".contains(&b))
        {
            scheme = s.to_ascii_lowercase();
            rest = &url[i + 1..];
        }
    }
    let mut netloc = String::new();
    if rest.starts_with("//") {
        let r = &rest[2..];
        let end = r.find(['/', '?', '#']).unwrap_or(r.len());
        netloc = r[..end].into();
        rest = &r[end..];
        let (o, c) = (netloc.contains('['), netloc.contains(']'));
        if o != c {
            return Err("Invalid IPv6 URL".into());
        }
        if o && c {
            check_bracketed_netloc(&netloc)?;
        }
    }
    let rest = rest.split('#').next().unwrap_or("");
    let mut path = rest.split('?').next().unwrap_or("").to_string();
    if USES_PARAMS.contains(&scheme.as_str()) && path.contains(';') {
        let i = match path.rfind('/') {
            Some(slash) => path[slash..].find(';').map(|j| slash + j),
            None => path.find(';'),
        };
        if let Some(i) = i {
            path.truncate(i);
        }
    }
    Ok(Url { scheme, netloc, path })
}

fn check_bracketed_netloc(netloc: &str) -> Result<(), String> {
    let hp = netloc.rsplit('@').next().unwrap_or("");
    let host = match hp.split_once('[') {
        Some((before, bracketed)) => {
            if !before.is_empty() {
                return Err("Invalid IPv6 URL".into());
            }
            let (host, port) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            if !port.is_empty() && !port.starts_with(':') {
                return Err("Invalid IPv6 URL".into());
            }
            host
        }
        None => hp.split(':').next().unwrap_or(""),
    };
    if let Some(v) = host.strip_prefix('v') {
        // \Av[a-fA-F0-9]+\..+\z
        let n = v.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
        let after = &v[n..];
        let ok = n > 0 && after.starts_with('.') && after.len() > 1 && !after[1..].contains('\n');
        return if ok { Ok(()) } else { Err("IPvFuture address is invalid".into()) };
    }
    let (addr, scope) = match host.split_once('%') {
        Some((a, s)) => (a, Some(s)),
        None => (host, None),
    };
    if scope.is_some_and(|s| s.is_empty() || s.contains('%')) || addr.parse::<std::net::Ipv6Addr>().is_err() {
        return Err(format!("'{host}' does not appear to be an IPv6 address"));
    }
    Ok(())
}
