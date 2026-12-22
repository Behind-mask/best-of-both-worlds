//! Lets the touch keyboard come up for text boxes in Chromium-based apps.
//!
//! Onboard learns that a text box was tapped through accessibility (AT-SPI). GTK apps
//! always tell it; Chromium-based ones (Brave, Chrome, Edge, VS Code, Claude, Teams,
//! Anytype...) only do when started with --force-renderer-accessibility. This adds that
//! to their menu and dock launchers, as copies in ~/.local/share/applications (which
//! win over the system ones), or to the launcher you already have there. Apps that are
//! already open need to be closed and opened again. It costs a little CPU in those apps.
//!
//!   touch-text-boxes          add the flag (only on a computer with a touchscreen)
//!   touch-text-boxes --undo   take it out again, removing the copies made here

use std::io::ErrorKind;
use std::path::Path;

const FLAG: &str = "--force-renderer-accessibility";
const MARK: &str = "X-BOBW-Touch-Copy=true";
const APPS: &[&str] = &[
    "brave-browser.desktop", "com.brave.Browser.desktop", "google-chrome.desktop",
    "com.google.Chrome.desktop", "chromium.desktop", "chromium-browser.desktop",
    "org.chromium.Chromium.desktop", "microsoft-edge.desktop", "com.microsoft.Edge.desktop",
    "code.desktop", "com.microsoft.VSCode.desktop", "com.visualstudio.code.desktop",
    "com.anthropic.Claude.desktop", "claude-desktop.desktop", "anytype.desktop",
    "com.github.IsmaelMartinez.teams_for_linux.desktop", "teams-for-linux.desktop",
    "slack.desktop", "com.slack.Slack.desktop", "discord.desktop", "com.discordapp.Discord.desktop",
    "obsidian.desktop", "md.obsidian.Obsidian.desktop", "signal-desktop.desktop",
    "org.signal.Signal.desktop", "spotify.desktop", "com.spotify.Client.desktop",
];

// ------------------------------------------------------------------ Python's rules
/// str.isspace
fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// os.path.join(a, b)
fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') {
        b.to_string()
    } else if a.is_empty() || a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

/// os.path.expanduser("~")
fn home() -> String {
    let h = std::env::var("HOME").ok().or_else(|| {
        let pw = unsafe { libc_getpwuid() };
        pw
    });
    let h = h.unwrap_or_else(|| "~".into());
    let t = h.trim_end_matches('/');
    if t.is_empty() { "/".into() } else { t.into() }
}

/// The home folder from the password database, when $HOME is not set (as Python does).
unsafe fn libc_getpwuid() -> Option<String> {
    #[repr(C)]
    struct Passwd {
        name: *const i8,
        passwd: *const i8,
        uid: u32,
        gid: u32,
        gecos: *const i8,
        dir: *const i8,
        shell: *const i8,
    }
    extern "C" {
        fn getuid() -> u32;
        fn getpwuid(uid: u32) -> *const Passwd;
    }
    let pw = getpwuid(getuid());
    if pw.is_null() || (*pw).dir.is_null() {
        return None;
    }
    Some(std::ffi::CStr::from_ptr((*pw).dir).to_string_lossy().into_owned())
}

fn env_or(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn user_dir() -> String {
    join(&env_or("XDG_DATA_HOME").unwrap_or_else(|| join(&home(), ".local/share")), "applications")
}

fn data_dirs() -> Vec<String> {
    let mut v: Vec<String> = env_or("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into())
        .split(':').map(String::from).collect();
    v.push(join(&home(), ".local/share/flatpak/exports/share"));
    v.push("/var/lib/flatpak/exports/share".into());
    v
}

fn isfile(p: &str) -> bool {
    std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// What stopped the Python one, as its last traceback line says it, then exit status 1.
fn die(e: &std::io::Error, path: &str) -> ! {
    let kind = match e.kind() {
        ErrorKind::NotFound => "FileNotFoundError",
        ErrorKind::PermissionDenied => "PermissionError",
        ErrorKind::AlreadyExists => "FileExistsError",
        ErrorKind::IsADirectory => "IsADirectoryError",
        ErrorKind::NotADirectory => "NotADirectoryError",
        _ => "OSError",
    };
    let t = e.to_string();
    let t = t.split(" (os error").next().unwrap_or(&t).to_string();
    eprintln!("{kind}: [Errno {}] {t}: '{path}'", e.raw_os_error().unwrap_or(0));
    std::process::exit(1);
}

/// open(path).readlines(): UTF-8, "\r\n" and "\r" read as "\n"
fn readlines(path: &str) -> Vec<String> {
    let b = std::fs::read(path).unwrap_or_else(|e| die(&e, path));
    let text = match String::from_utf8(b) {
        Ok(t) => t,
        Err(e) => {
            let at = e.utf8_error().valid_up_to();
            let byte = e.as_bytes()[at];
            eprintln!("UnicodeDecodeError: 'utf-8' codec can't decode byte 0x{byte:02x} in position {at}: invalid {}",
                      if (0x80..0xc2).contains(&byte) || byte > 0xf4 { "start byte" } else { "continuation byte" });
            std::process::exit(1);
        }
    };
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    text.split_inclusive('\n').map(String::from).collect()
}

fn write(path: &str, lines: &[String]) {
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, lines.concat()).unwrap_or_else(|e| die(&e, &tmp));
    std::fs::rename(&tmp, path).unwrap_or_else(|e| die(&e, &format!("{tmp}' -> '{path}")));
}

/// The start and end of each run of non-space characters (re.finditer(r"\S+")).
fn words(s: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in s.char_indices() {
        match (is_space(c), start) {
            (true, Some(st)) => {
                out.push((st, i));
                start = None;
            }
            (false, None) => start = Some(i),
            _ => {}
        }
    }
    if let Some(st) = start {
        out.push((st, s.len()));
    }
    out
}

/// re.search(r" @@[uUfF]?( |$)", cmd): where it starts
fn at_marker(cmd: &str) -> Option<usize> {
    let b = cmd.as_bytes();
    for i in 0..b.len() {
        if b[i..].starts_with(b" @@") {
            let j = i + 3;
            let ok = |j: usize| j == b.len() || b[j] == b' ';
            if j < b.len() && b"uUfF".contains(&b[j]) && ok(j + 1) {
                return Some(i);
            }
            if ok(j) {
                return Some(i);
            }
        }
    }
    None
}

/// One Exec= line with the flag put in right after the program (for Flatpak, after
/// the app id, where the app's own arguments go).
fn add_flag(line: &str) -> String {
    if line.contains(FLAG) || !line.starts_with("Exec=") {
        return line.to_string();
    }
    let cmd = line["Exec=".len()..].trim_end_matches('\n');
    let at = match at_marker(cmd) {
        Some(at) => at,
        None => {
            let w = words(cmd);
            let mut i = 0;
            if let Some(&(s, e)) = w.first() {
                if cmd[s..e].rsplit('/').next() == Some("env") {
                    i = 1;
                    while i < w.len() && cmd[w[i].0..w[i].1].contains('=') && !cmd[w[i].0..w[i].1].starts_with('-') {
                        i += 1;
                    }
                }
            }
            if i < w.len() { w[i].1 } else { cmd.len() }
        }
    };
    format!("Exec={} {FLAG}{}\n", &cmd[..at], &cmd[at..])
}

fn system_file(name: &str) -> Option<String> {
    data_dirs().into_iter().map(|d| join(&join(&d, "applications"), name)).find(|p| isfile(p))
}

fn has_touchscreen() -> bool {
    let Ok(rd) = std::fs::read_dir("/run/udev/data") else { return false };
    rd.filter_map(|e| e.ok()).any(|e| {
        e.file_name().to_string_lossy().starts_with("c13:")
            && std::fs::read(e.path()).is_ok_and(|b| String::from_utf8_lossy(&b).contains("ID_INPUT_TOUCHSCREEN=1"))
    })
}

fn add() {
    let ud = user_dir();
    if let Err(e) = std::fs::create_dir_all(&ud) {
        die(&e, &ud);
    }
    if !Path::new(&ud).is_dir() {
        die(&std::io::Error::from_raw_os_error(17), &ud);
    }
    for name in APPS {
        let mine = join(&ud, name);
        if isfile(&mine) {
            let lines = readlines(&mine);
            let new: Vec<String> = lines.iter().map(|l| add_flag(l)).collect();
            if new != lines {
                write(&mine, &new);
                println!("added to {mine}");
            }
            continue;
        }
        let Some(src) = system_file(name) else { continue };
        let mut lines: Vec<String> = readlines(&src).iter().map(|l| add_flag(l)).collect();
        if let Some(i) = lines.iter().position(|l| l.trim_matches(is_space) == "[Desktop Entry]") {
            lines.insert(i + 1, format!("{MARK}\n"));
        }
        write(&mine, &lines);
        println!("copied {src} to {mine}");
    }
}

fn undo() {
    let ud = user_dir();
    for name in APPS {
        let mine = join(&ud, name);
        if !isfile(&mine) {
            continue;
        }
        let lines = readlines(&mine);
        if lines.iter().any(|l| *l == format!("{MARK}\n")) {
            std::fs::remove_file(&mine).unwrap_or_else(|e| die(&e, &mine));
            println!("removed {mine}");
            continue;
        }
        let new: Vec<String> = lines.iter()
            .map(|l| if l.starts_with("Exec=") { l.replace(&format!(" {FLAG}"), "") } else { l.clone() }).collect();
        if new != lines {
            write(&mine, &new);
            println!("took out of {mine}");
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--undo") {
        undo();
    } else if args.iter().any(|a| a == "--force") || has_touchscreen() {
        add();
    } else {
        println!("no touchscreen: nothing to do");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn flag() {
        assert_eq!(add_flag("Exec=/usr/bin/brave %U\n"), "Exec=/usr/bin/brave --force-renderer-accessibility %U\n");
        assert_eq!(add_flag("Exec=env A=1 B=2 code --x"), "Exec=env A=1 B=2 code --force-renderer-accessibility --x\n");
        assert_eq!(add_flag("Exec=/usr/bin/flatpak run --command=x com.a.B @@u %U @@\n"),
                   "Exec=/usr/bin/flatpak run --command=x com.a.B --force-renderer-accessibility @@u %U @@\n");
        assert_eq!(add_flag("Exec=\n"), "Exec= --force-renderer-accessibility\n");
        assert_eq!(add_flag("Exec=env\n"), "Exec=env --force-renderer-accessibility\n");
    }
}
