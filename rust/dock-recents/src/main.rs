//! dock-recents: recent items for a dock icon's right-click menu.
//!
//! Usage: dock-recents /path/to/app.desktop
//! Prints lines of  label <TAB> icon-name <TAB> command  (used by the patched docklike plugin).
//!
//! The same program as the Python `dock-recents` it replaces. Where the Python one stopped
//! with an error (a file it could not read, say), this one stops at the same point too, with
//! exit status 1 and the lines printed so far.

mod py;
mod sqlite;
mod xml;

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Write;

use serde_json::Value;

const LIMIT: usize = 10;

struct Env {
    home: String,
    data_home: String,
    config_home: String,
}

struct Out(std::io::BufWriter<std::io::Stdout>);

impl Out {
    fn emit(&mut self, label: &str, icon: &str, argv: &[&str]) {
        let mut label = py::squeeze(label);
        if py::chars(&label) > 60 {
            label = format!("{}…{}", py::head(&label, 28), py::tail(&label, 31));
        }
        let _ = writeln!(self.0, "{label}\t{icon}\t{}", py::shlex_join(argv));
    }
    /// stop as an uncaught Python exception did: what was printed stays, exit status 1
    fn fail(&mut self, what: impl std::fmt::Display) -> ! {
        let _ = self.0.flush();
        eprintln!("dock-recents: {what}");
        std::process::exit(1)
    }
}

/// os.path.expanduser('~')
fn home() -> String {
    let h = match std::env::var("HOME") {
        Ok(h) => h,
        Err(_) => unsafe {
            let pw = libc::getpwuid(libc::getuid());
            if pw.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().into_owned()
            }
        },
    };
    let h = h.trim_end_matches('/');
    if h.is_empty() { "/".into() } else { h.into() }
}

fn falsy(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
    }
}

fn vscode(env: &Env, out: &mut Out) {
    for db in [".vscode-shared/sharedStorage/state.vscdb", ".config/Code/User/globalStorage/state.vscdb"] {
        let path = py::join(&env.home, db);
        if !py::exists(&path) {
            continue;
        }
        let sql = "select value from ItemTable where key='history.recentlyOpenedPathsList'";
        let cell = match sqlite::query_one(&format!("file:{path}?mode=ro"), sql) {
            Ok(Some(c)) => c,
            Ok(None) => continue,
            Err(e) => out.fail(format!("sqlite3: {e}")),
        };
        let text = match cell {
            sqlite::Cell::Text(b) => String::from_utf8(b).unwrap_or_else(|_| out.fail("Could not decode to UTF-8 column 'value'")),
            sqlite::Cell::Blob(b) => {
                let b = b.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&b).to_vec();
                String::from_utf8(b).unwrap_or_else(|_| out.fail("JSON value is not UTF-8"))
            }
            sqlite::Cell::Other(t) => out.fail(format!("the JSON object must be str, bytes or bytearray, not {t}")),
        };
        let data: Value = serde_json::from_str(&text).unwrap_or_else(|e| out.fail(format!("json: {e}")));
        let Value::Object(top) = data else { out.fail("history is not a JSON object") };
        // .get('entries', []): a list is gone through; an empty dict or string gives nothing,
        // anything else stopped the Python one
        let entries: Vec<Value> = match top.get("entries") {
            None => Vec::new(),
            Some(Value::Array(a)) => a.clone(),
            Some(Value::Object(o)) if o.is_empty() => Vec::new(),
            Some(Value::String(s)) if s.is_empty() => Vec::new(),
            Some(_) => out.fail("entries is not a list"),
        };
        let mut shown = 0;
        for e in entries {
            let Value::Object(e) = e else { out.fail("an entry is not a JSON object") };
            let (uri, flag, icon) = if let Some(u) = e.get("folderUri") {
                (u.clone(), "--folder-uri", "folder")
            } else if let Some(w) = e.get("workspace") {
                let Value::Object(w) = w else { out.fail("workspace is not a JSON object") };
                (w.get("configPath").cloned().unwrap_or(Value::Null), "--file-uri", "folder")
            } else {
                (e.get("fileUri").cloned().unwrap_or(Value::Null), "--file-uri", "text-x-generic")
            };
            if falsy(&uri) {
                continue;
            }
            let Value::String(uri) = uri else { out.fail("a uri is not a string") };
            let u = py::urlparse(&uri).unwrap_or_else(|e| out.fail(e));
            let path = py::unquote(&u.path);
            if u.scheme == "file" && !py::exists(&path) {
                continue;
            }
            let base = py::basename(path.trim_end_matches('/'));
            let mut name = if base.is_empty() { uri.clone() } else { base.to_string() };
            if u.scheme == "vscode-remote" {
                // netloc is e.g. ssh-remote%2B10.0.0.1: show which server, like VS Code does
                let net = py::unquote(&u.netloc);
                let (kind, host) = net.split_once('+').unwrap_or((&net, ""));
                let suffix = format!("  [{}: {host}]", if kind == "ssh-remote" { "SSH" } else { kind });
                let room = 55 - py::chars(&suffix) as i64;
                if py::chars(&name) as i64 > room && room > 4 {
                    // shorten the name, never the address
                    name = format!("{}…", py::head(&name, (room - 1) as usize));
                }
                name += &suffix;
            }
            out.emit(&name, icon, &["/usr/bin/code", flag, &uri]);
            shown += 1;
            if shown == LIMIT {
                break;
            }
        }
        return;
    }
}

struct Recent {
    modified: String,
    file: String,
    mime: String,
    users: BTreeSet<String>,
}

/// (path, mime, program names that used it), newest first
fn recent_files(env: &Env, out: &mut Out) -> Vec<Recent> {
    let path = py::join(&env.data_home, "recently-used.xbel");
    if !py::exists(&path) {
        return Vec::new();
    }
    let bytes = std::fs::read(&path).unwrap_or_else(|e| out.fail(format!("{path}: {e}")));
    let root = xml::parse(&bytes).unwrap_or_else(|e| out.fail(format!("{path}: {e}")));
    let mut list = Vec::new();
    for b in root.children.iter().filter(|c| c.tag == "bookmark") {
        let u = py::urlparse(b.get("href").unwrap_or("")).unwrap_or_else(|e| out.fail(e));
        if u.scheme != "file" {
            continue;
        }
        let file = py::unquote(&u.path);
        if !py::exists(&file) {
            continue;
        }
        let (mut mime, mut users) = (String::new(), BTreeSet::new());
        for node in b.iter() {
            let tag = node.tag.rsplit('}').next().unwrap_or("");
            if tag == "mime-type" {
                mime = node.get("type").unwrap_or("").to_string();
            } else if tag == "application" {
                let exec = node.get("exec").unwrap_or("").trim_matches('\'');
                if let Some(first) = exec.split(py::is_space).find(|w| !w.is_empty()) {
                    users.insert(py::basename(first).to_lowercase());
                }
            }
        }
        list.push(Recent { modified: b.get("modified").unwrap_or("").to_string(), file, mime, users });
    }
    // sorted(reverse=True) on (modified, file, ...): newest first, ties keep their order
    list.sort_by(|a, b| (&b.modified, &b.file, &b.mime).cmp(&(&a.modified, &a.file, &a.mime)));
    list
}

fn file_manager(env: &Env, out: &mut Out) {
    let mut seen: Vec<String> = Vec::new();
    let skip_hidden = format!("{}/.", env.home);
    for r in recent_files(env, out) {
        let folder = if py::isdir(&r.file) { r.file.clone() } else { py::dirname(&r.file) };
        if !seen.contains(&folder) && folder != env.home && !folder.starts_with("/tmp") && !folder.starts_with(&skip_hidden) {
            seen.push(folder);
        }
    }
    let bookmarks = py::join(&env.config_home, "gtk-3.0/bookmarks");
    if py::exists(&bookmarks) {
        let bytes = std::fs::read(&bookmarks).unwrap_or_else(|e| out.fail(format!("{bookmarks}: {e}")));
        let text = String::from_utf8(bytes).unwrap_or_else(|_| out.fail(format!("{bookmarks}: not UTF-8")));
        // read as Python reads a text file: \r\n and \r end lines too
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        for line in text.split_inclusive('\n') {
            let word = line.split(' ').next().unwrap_or("").trim_matches(py::is_space);
            let u = py::urlparse(word).unwrap_or_else(|e| out.fail(e));
            let folder = py::unquote(&u.path);
            if u.scheme == "file" && py::isdir(&folder) && !seen.contains(&folder) {
                seen.push(folder);
            }
        }
    }
    for folder in seen.iter().take(LIMIT) {
        let base = py::basename(folder);
        out.emit(if base.is_empty() { folder } else { base }, "folder", &["thunar", folder]);
    }
}

fn documents(env: &Env, out: &mut Out, desktop_file: &str, app: &gio::DesktopAppInfo) {
    use gio::prelude::*;
    let cmd = app.commandline().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let program = py::basename(cmd.split(' ').next().unwrap_or("")).to_lowercase();
    if program.is_empty() {
        return;
    }
    let mut shown = 0;
    for r in recent_files(env, out) {
        if r.users.contains(&program) {
            let icon = if r.mime.is_empty() {
                None
            } else {
                gio::content_type_get_generic_icon_name(&r.mime).map(|s| s.to_string())
            };
            let icon = icon.filter(|s| !s.is_empty()).unwrap_or_else(|| "text-x-generic".into());
            out.emit(py::basename(&r.file), &icon, &["gio", "launch", desktop_file, &r.file]);
            shown += 1;
            if shown == LIMIT {
                break;
            }
        }
    }
}

fn main() {
    let args: Vec<OsString> = std::env::args_os().collect();
    let Some(arg) = args.get(1) else { return };
    let desktop_file = arg.to_string_lossy().into_owned();
    let home = home();
    let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    let env = Env {
        data_home: var("XDG_DATA_HOME").unwrap_or_else(|| py::join(&py::join(&home, ".local"), "share")),
        config_home: var("XDG_CONFIG_HOME").unwrap_or_else(|| py::join(&home, ".config")),
        home,
    };
    let mut out = Out(std::io::BufWriter::new(std::io::stdout()));
    let name = py::basename(&desktop_file).to_lowercase();
    if name.contains("vscode") || name == "code.desktop" {
        vscode(&env, &mut out);
    } else if name.contains("thunar") || name.contains("file-manager") {
        file_manager(&env, &mut out);
    } else if !name.starts_with("brave") && !name.starts_with("com.anthropic") {
        // a file GIO cannot use (missing, broken, or its program not installed) stopped the
        // Python one with "constructor returned NULL"
        match gio::DesktopAppInfo::from_filename(arg) {
            Some(app) => documents(&env, &mut out, &desktop_file, &app),
            None => out.fail(format!("{desktop_file}: not a usable .desktop file")),
        }
    }
    let _ = out.0.flush();
}
