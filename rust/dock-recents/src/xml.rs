//! Just enough of an XML reader for recently-used.xbel, giving what xml.etree.ElementTree
//! gives: element tags and attribute names with namespaces expanded to `{uri}local`, and an
//! error wherever expat finds the document not well-formed.

use std::collections::HashMap;

pub struct Elem {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Elem>,
}

impl Elem {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
    /// this element and everything inside it, in document order (Element.iter())
    pub fn iter(&self) -> Vec<&Elem> {
        let mut out = vec![self];
        for c in &self.children {
            out.extend(c.iter());
        }
        out
    }
}

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";

fn is_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

fn name_start(c: char) -> bool {
    matches!(c, ':' | 'A'..='Z' | '_' | 'a'..='z' | '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}'
        | '\u{F8}'..='\u{2FF}' | '\u{370}'..='\u{37D}' | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}'
        | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}' | '\u{3001}'..='\u{D7FF}'
        | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

fn name_char(c: char) -> bool {
    name_start(c) || matches!(c, '-' | '.' | '0'..='9' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

/// The document as text: UTF-8 (with or without a byte order mark), UTF-16 with one, or the
/// 8-bit encodings expat knows by itself.
fn decode(b: &[u8]) -> Result<String, String> {
    if let Some(rest) = b.strip_prefix(b"\xEF\xBB\xBF") {
        return String::from_utf8(rest.to_vec()).map_err(|_| "not well-formed (invalid token)".into());
    }
    for (bom, le) in [(&b"\xFF\xFE"[..], true), (&b"\xFE\xFF"[..], false)] {
        if let Some(rest) = b.strip_prefix(bom) {
            if rest.len() % 2 != 0 {
                return Err("unclosed token".into());
            }
            let units = rest.chunks(2).map(|c| if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) });
            return char::decode_utf16(units).collect::<Result<String, _>>().map_err(|_| "not well-formed (invalid token)".into());
        }
    }
    let mut enc = String::from("utf-8");
    if b.starts_with(b"<?xml") {
        if let Some(end) = b.windows(2).position(|w| w == b"?>") {
            let decl = String::from_utf8_lossy(&b[..end]);
            if let Some(i) = decl.find("encoding") {
                let v = decl[i + 8..].trim_start().trim_start_matches('=').trim_start();
                if let Some(q) = v.chars().next().filter(|&q| q == '"' || q == '\'') {
                    enc = v[1..].split(q).next().unwrap_or("").to_ascii_lowercase();
                }
            }
        }
    }
    match enc.as_str() {
        "utf-8" | "utf8" => String::from_utf8(b.to_vec()).map_err(|_| "not well-formed (invalid token)".into()),
        "us-ascii" | "ascii" => {
            if b.is_ascii() { Ok(String::from_utf8(b.to_vec()).unwrap()) } else { Err("not well-formed (invalid token)".into()) }
        }
        "iso-8859-1" | "latin-1" | "latin1" => Ok(b.iter().map(|&c| c as char).collect()),
        _ => Err(format!("unknown encoding: {enc}")),
    }
}

pub fn parse(bytes: &[u8]) -> Result<Elem, String> {
    let text = decode(bytes)?;
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    if let Some(c) = text.chars().find(|&c| !is_char(c)) {
        return Err(format!("not well-formed (invalid token): {:?}", c));
    }
    let mut p = Parser { s: &text, i: 0, ns: vec![HashMap::from([("xml".to_string(), XML_NS.to_string())])] };
    p.document()
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
    ns: Vec<HashMap<String, String>>,
}

type R<T> = Result<T, String>;

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn eat(&mut self, t: &str) -> bool {
        if self.rest().starts_with(t) {
            self.i += t.len();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, t: &str) -> R<()> {
        if self.eat(t) { Ok(()) } else { Err(self.err("not well-formed (invalid token)")) }
    }
    fn err(&self, what: &str) -> String {
        let line = self.s[..self.i].matches('\n').count() + 1;
        format!("{what}: line {line}")
    }
    fn space(&mut self) -> bool {
        let n = self.rest().len() - self.rest().trim_start_matches([' ', '\t', '\n']).len();
        self.i += n;
        n > 0
    }
    fn name(&mut self) -> R<&'a str> {
        let r = self.rest();
        match r.chars().next() {
            Some(c) if name_start(c) => {}
            _ => return Err(self.err("not well-formed (invalid token)")),
        }
        let n = r.find(|c: char| !name_char(c)).unwrap_or(r.len());
        self.i += n;
        Ok(&r[..n])
    }
    fn until(&mut self, end: &str) -> R<&'a str> {
        match self.rest().find(end) {
            Some(n) => {
                let t = &self.rest()[..n];
                self.i += n + end.len();
                Ok(t)
            }
            None => Err(self.err("unclosed token")),
        }
    }

    fn document(&mut self) -> R<Elem> {
        if self.rest().starts_with("<?xml") && self.rest()[5..].starts_with([' ', '\t', '\n', '?']) {
            self.i += 5;
            let decl = self.until("?>")?;
            if !decl.trim_start().starts_with("version") {
                return Err(self.err("XML declaration not well-formed"));
            }
        }
        let mut doctype = false;
        loop {
            self.space();
            if self.rest().starts_with("<!--") || self.rest().starts_with("<?") {
                self.misc()?;
            } else if !doctype && self.rest().starts_with("<!DOCTYPE") {
                doctype = true;
                self.doctype()?;
            } else {
                break;
            }
        }
        if self.rest().is_empty() {
            return Err(self.err("no element found"));
        }
        if !self.rest().starts_with('<') {
            return Err(self.err("syntax error"));
        }
        let root = self.element()?;
        loop {
            self.space();
            if self.rest().is_empty() {
                return Ok(root);
            }
            if self.rest().starts_with("<!--") || self.rest().starts_with("<?") {
                self.misc()?;
            } else {
                return Err(self.err("junk after document element"));
            }
        }
    }

    fn doctype(&mut self) -> R<()> {
        self.i += "<!DOCTYPE".len();
        let mut quote: Option<char> = None;
        let mut depth = 0;
        while let Some(c) = self.peek() {
            self.i += c.len_utf8();
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(c),
                (None, '[') => depth += 1,
                (None, ']') => depth -= 1,
                (None, '>') if depth == 0 => return Ok(()),
                _ => {}
            }
        }
        Err(self.err("unclosed token"))
    }

    /// a comment or processing instruction
    fn misc(&mut self) -> R<()> {
        if self.eat("<!--") {
            let body = self.until("-->")?;
            if body.contains("--") || body.ends_with('-') {
                return Err(self.err("not well-formed (invalid token)"));
            }
            return Ok(());
        }
        self.expect("<?")?;
        let target = self.name()?;
        if target.eq_ignore_ascii_case("xml") {
            return Err(self.err("XML or text declaration not at start of entity"));
        }
        if !self.rest().starts_with("?>") && !self.space() {
            return Err(self.err("not well-formed (invalid token)"));
        }
        self.until("?>")?;
        Ok(())
    }

    /// &...; at the current place, as text
    fn reference(&mut self) -> R<String> {
        self.expect("&")?;
        let body = match self.rest().find(';') {
            Some(n) => &self.rest()[..n],
            None => return Err(self.err("not well-formed (invalid token)")),
        };
        let out = if let Some(num) = body.strip_prefix('#') {
            let v = if let Some(h) = num.strip_prefix('x') {
                (!h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit())).then(|| u32::from_str_radix(h, 16).ok()).flatten()
            } else {
                (!num.is_empty() && num.bytes().all(|b| b.is_ascii_digit())).then(|| num.parse::<u32>().ok()).flatten()
            };
            match v.and_then(char::from_u32).filter(|&c| is_char(c)) {
                Some(c) => c.to_string(),
                None => return Err(self.err("reference to invalid character number")),
            }
        } else {
            match body {
                "amp" => "&".into(),
                "lt" => "<".into(),
                "gt" => ">".into(),
                "quot" => "\"".into(),
                "apos" => "'".into(),
                b if b.is_empty() || !b.chars().next().is_some_and(name_start) || !b.chars().all(name_char) => {
                    return Err(self.err("not well-formed (invalid token)"))
                }
                _ => return Err(self.err("undefined entity")),
            }
        };
        self.i += body.len() + 1;
        Ok(out)
    }

    fn attr_value(&mut self) -> R<String> {
        let q = match self.peek() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err(self.err("not well-formed (invalid token)")),
        };
        self.i += 1;
        let mut v = String::new();
        loop {
            match self.peek() {
                None => return Err(self.err("unclosed token")),
                Some(c) if c == q => {
                    self.i += 1;
                    return Ok(v);
                }
                Some('<') => return Err(self.err("not well-formed (invalid token)")),
                Some('&') => v.push_str(&self.reference()?),
                Some(c @ ('\t' | '\n')) => {
                    let _ = c;
                    v.push(' ');
                    self.i += 1;
                }
                Some(c) => {
                    v.push(c);
                    self.i += c.len_utf8();
                }
            }
        }
    }

    /// `prefix:local` to `{uri}local`; `default` is whether the default namespace applies
    fn expand(&self, qname: &str, default: bool) -> R<String> {
        let lookup = |p: &str| self.ns.iter().rev().find_map(|m| m.get(p)).cloned();
        match qname.split_once(':') {
            Some((p, l)) => {
                if p.is_empty() || l.is_empty() || l.contains(':') {
                    return Err(self.err("not well-formed (invalid token)"));
                }
                match lookup(p).filter(|u| !u.is_empty()) {
                    Some(u) => Ok(format!("{{{u}}}{l}")),
                    None => Err(self.err("unbound prefix")),
                }
            }
            None if default => match lookup("").filter(|u| !u.is_empty()) {
                Some(u) => Ok(format!("{{{u}}}{qname}")),
                None => Ok(qname.into()),
            },
            None => Ok(qname.into()),
        }
    }

    fn element(&mut self) -> R<Elem> {
        self.expect("<")?;
        let qname = self.name()?;
        let mut raw: Vec<(&str, String)> = Vec::new();
        let empty;
        loop {
            let had_space = self.space();
            if self.eat("/>") {
                empty = true;
                break;
            }
            if self.eat(">") {
                empty = false;
                break;
            }
            if !had_space {
                return Err(self.err("not well-formed (invalid token)"));
            }
            let n = self.name()?;
            self.space();
            self.expect("=")?;
            self.space();
            let v = self.attr_value()?;
            if raw.iter().any(|(k, _)| *k == n) {
                return Err(self.err("duplicate attribute"));
            }
            raw.push((n, v));
        }
        // namespace declarations first, then the names
        let mut scope = HashMap::new();
        for (k, v) in &raw {
            if *k == "xmlns" {
                scope.insert(String::new(), v.clone());
            } else if let Some(p) = k.strip_prefix("xmlns:") {
                if v.is_empty() || p == "xmlns" || (p == "xml") != (v == XML_NS) {
                    return Err(self.err("reserved prefix (xml) must not be undeclared or bound to another namespace name"));
                }
                scope.insert(p.to_string(), v.clone());
            }
        }
        self.ns.push(scope);
        let tag = self.expand(qname, true)?;
        let mut attrs: Vec<(String, String)> = Vec::new();
        for (k, v) in raw {
            if k == "xmlns" || k.starts_with("xmlns:") {
                continue;
            }
            let name = self.expand(k, false)?;
            if attrs.iter().any(|(a, _)| *a == name) {
                return Err(self.err("duplicate attribute"));
            }
            attrs.push((name, v));
        }
        let mut children = Vec::new();
        if !empty {
            loop {
                let r = self.rest();
                if r.is_empty() {
                    return Err(self.err("no element found"));
                }
                if r.starts_with("</") {
                    self.i += 2;
                    let close = self.name()?;
                    self.space();
                    self.expect(">")?;
                    if close != qname {
                        return Err(self.err("mismatched tag"));
                    }
                    break;
                } else if r.starts_with("<![CDATA[") {
                    self.i += 9;
                    self.until("]]>")?;
                } else if r.starts_with("<!--") || r.starts_with("<?") {
                    self.misc()?;
                } else if r.starts_with('<') {
                    children.push(self.element()?);
                } else if r.starts_with('&') {
                    self.reference()?;
                } else {
                    let n = r.find(['<', '&']).unwrap_or(r.len());
                    if r[..n].contains("]]>") {
                        return Err(self.err("not well-formed (invalid token)"));
                    }
                    self.i += n;
                }
            }
        }
        self.ns.pop();
        Ok(Elem { tag, attrs, children })
    }
}
