//! JSON written as Python's `json.dump(data, f, indent=N)` writes it (keys in their order,
//! non-ASCII as \uXXXX, floats as Python prints them), so the files the helpers share with
//! their Python versions stay byte for byte the same.

use serde_json::Value;

fn string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// A float as Python's repr() prints it.
pub fn float(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let a = f.abs();
    if a != 0.0 && !(1e-4..1e16).contains(&a) {
        // Python: 1e+16, 1.5e-05
        let s = format!("{:e}", f);
        let (m, e) = s.split_once('e').unwrap();
        let e: i32 = e.parse().unwrap();
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let s = format!("{f}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

fn value(v: &Value, indent: usize, level: usize, out: &mut String) {
    let pad = |n: usize, out: &mut String| {
        out.push('\n');
        out.push_str(&" ".repeat(indent * n));
    };
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => match (n.as_i64(), n.as_u64()) {
            (Some(i), _) => out.push_str(&i.to_string()),
            (_, Some(u)) => out.push_str(&u.to_string()),
            _ => out.push_str(&float(n.as_f64().unwrap_or(0.0))),
        },
        Value::String(s) => string(s, out),
        Value::Array(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                pad(level + 1, out);
                value(x, indent, level + 1, out);
            }
            pad(level, out);
            out.push(']');
        }
        Value::Object(o) => {
            if o.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                pad(level + 1, out);
                string(k, out);
                out.push_str(": ");
                value(x, indent, level + 1, out);
            }
            pad(level, out);
            out.push('}');
        }
    }
}

fn flat(v: &Value, out: &mut String) {
    match v {
        Value::Array(a) => {
            out.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                flat(x, out);
            }
            out.push(']');
        }
        Value::Object(o) => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                string(k, out);
                out.push_str(": ");
                flat(x, out);
            }
            out.push('}');
        }
        v => value(v, 0, 0, out),
    }
}

/// Like json.dumps(v) with no indent: all on one line, ", " and ": " between items.
pub fn dumps_flat(v: &Value) -> String {
    let mut out = String::new();
    flat(v, &mut out);
    out
}

pub fn dumps(v: &Value, indent: usize) -> String {
    let mut out = String::new();
    value(v, indent, 0, &mut out);
    out
}

/// Write `path` through `path.tmp`, as the Python helpers' save_json did.
pub fn save(path: &std::path::Path, v: &Value, indent: usize) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, dumps(v, indent))?;
    std::fs::rename(&tmp, path)
}

/// Read a JSON file, or `default` when it is missing or broken.
pub fn load(path: &std::path::Path, default: Value) -> Value {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn like_python() {
        let v: Value = serde_json::from_str(r#"{"b": [1, 2.5, 1734771234.0, "é→\"x"], "a": {}, "c": [], "d": {"x": null, "y": true}}"#).unwrap();
        assert_eq!(dumps(&v, 2), "{\n  \"b\": [\n    1,\n    2.5,\n    1734771234.0,\n    \"\\u00e9\\u2192\\\"x\"\n  ],\n  \"a\": {},\n  \"c\": [],\n  \"d\": {\n    \"x\": null,\n    \"y\": true\n  }\n}");
        assert_eq!(float(1e16), "1e+16");
        assert_eq!(float(0.00001), "1e-05");
    }
}
