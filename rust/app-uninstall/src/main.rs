//! Uninstalls an app, macOS style: "Are you sure you want to uninstall "Name"?"
//!   app-uninstall --app "App Name"          what the menu's "Uninstall…" runs
//!   app-uninstall --desktop /path/app.desktop
//!   app-uninstall --check ...                only print what it would do (for testing)
//! Works out how the app was installed: a .deb package (apt), Flatpak, Snap, or a
//! launcher you added yourself (e.g. an AppImage, which is moved to the Trash).
//! Parts of the desktop and anything apt would take other system parts with
//! are refused. Your settings in your home folder are kept, as on macOS.

use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;
use std::sync::OnceLock;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

// Removing any of these would break the desktop (or this one).
const PROTECTED: &str = r"(?x)^(
  xfce4 | xfce4-(panel|session|settings|notifyd|clipman|appmenu-plugin|docklike-plugin
        |whiskermenu.*|windowck-plugin|datetime-plugin|power-manager.*|pulseaudio-plugin)
  | xfwm4 | xfdesktop4 | xfconf | libxfce.* | thunar | exo-utils | garcon.*
  | lightdm.* | light-locker | lite-(desktop|themes|software.*|patch|upgrade.*|welcome)
  | linuxlite.* | ubuntu-.* | network-manager.* | blueman | sudo | polkit.* | pkexec
  | policykit-1.* | apt | dpkg | systemd.* | linux-(image|generic|headers|modules|firmware).*
  | grub.* | xorg | xserver-xorg-core | dbus.* | libc6 | bash | coreutils | python3 | python3-gi.*
  | gir1\.2-(gtk|glib|gdk|wnck|nm).* | pulseaudio.* | pipewire.* | wireplumber
  | gnome-software.* | flatpak | snapd | packagekit.* | appmenu-.* | curl
)\n?$";

const CSS: &str = "
window.mac-alert { background: transparent; }
.alert {
  background-color: @bg; border-radius: 12px; padding: 20px 16px 16px 16px;
  border: 1px solid @edge; color: @fg; box-shadow: 0 8px 30px rgba(0,0,0,0.35); margin: 24px;
}
.alert .title { font-weight: 700; font-size: 13px; color: @fg; }
.alert .message { font-size: 11px; color: @fg; }
.alert button {
  background-image: none; background-color: @btn; color: @fg;
  border: none; border-radius: 6px; box-shadow: 0 0.5px 1px rgba(0,0,0,0.25);
  min-height: 26px; padding: 0 8px; font-size: 13px; outline: none;
  text-shadow: none; -gtk-icon-shadow: none;
}
.alert button label { color: @fg; }
.alert button:hover { background-color: @btnhover; }
.alert button:active { background-color: @btnactive; }
.alert button:focus:not(.primary) { box-shadow: 0 0 0 3px rgba(10,122,255,0.45); }
.alert button.primary { background-color: #0a7aff; }
.alert button.primary label { color: #ffffff; }
.alert button.primary:hover { background-color: #2b8bff; }
.alert button.primary:active { background-color: #0063d1; }
.alert spinner { color: @fg; }
";

fn palette(dark: bool) -> [(&'static str, &'static str); 6] {
    if dark {
        [("bg", "rgba(44,44,46,0.97)"), ("fg", "#ffffff"), ("edge", "rgba(255,255,255,0.12)"),
         ("btn", "rgba(255,255,255,0.16)"), ("btnhover", "rgba(255,255,255,0.22)"),
         ("btnactive", "rgba(255,255,255,0.28)")]
    } else {
        [("bg", "rgba(242,242,242,0.98)"), ("fg", "#1d1d1f"), ("edge", "rgba(0,0,0,0.10)"),
         ("btn", "#ffffff"), ("btnhover", "#f6f6f6"), ("btnactive", "#e2e2e2")]
    }
}

// ------------------------------------------------------------------ Python's path helpers
/// os.path.expanduser
fn expanduser(p: &str) -> String {
    if !p.starts_with('~') {
        return p.to_string();
    }
    let i = p.find('/').unwrap_or(p.len());
    let user = &p[1..i];
    let home = if user.is_empty() {
        match std::env::var("HOME") {
            Ok(h) => h,
            Err(_) => glib::home_dir().to_string_lossy().into_owned(),
        }
    } else {
        let Ok(c) = std::ffi::CString::new(user) else { return p.to_string() };
        let pw = unsafe { libc::getpwnam(c.as_ptr()) };
        if pw.is_null() {
            return p.to_string();
        }
        unsafe { std::ffi::CStr::from_ptr((*pw).pw_dir) }.to_string_lossy().into_owned()
    };
    let home = home.trim_end_matches('/');
    let home = if home.is_empty() { "/" } else { home };
    format!("{home}{}", &p[i..])
}

fn home() -> &'static str {
    static H: OnceLock<String> = OnceLock::new();
    H.get_or_init(|| expanduser("~"))
}

fn user_apps() -> String {
    join(home(), ".local/share/applications")
}

fn join(a: &str, b: &str) -> String {
    if b.starts_with('/') {
        b.to_string()
    } else if a.is_empty() || a.ends_with('/') {
        format!("{a}{b}")
    } else {
        format!("{a}/{b}")
    }
}

/// os.path.normpath
fn normpath(p: &str) -> String {
    if p.is_empty() {
        return ".".into();
    }
    let lead = if p.starts_with("//") && !p.starts_with("///") { "//" } else if p.starts_with('/') { "/" } else { "" };
    let mut out: Vec<&str> = Vec::new();
    for c in p.split('/') {
        if c.is_empty() || c == "." {
            continue;
        }
        if c != ".." || (lead.is_empty() && out.last().is_none_or(|l| *l == "..")) {
            out.push(c);
        } else if !out.is_empty() {
            out.pop();
        }
    }
    let s = format!("{lead}{}", out.join("/"));
    if s.is_empty() { ".".into() } else { s }
}

/// os.path.realpath (not strict): resolves the links that exist, keeps the rest
fn realpath(p: &str) -> String {
    let abs = if p.starts_with('/') {
        p.to_string()
    } else {
        join(&std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default(), p)
    };
    let mut done = String::from("/");
    let mut rest: Vec<String> = abs.split('/').filter(|c| !c.is_empty()).map(String::from).collect();
    rest.reverse();
    let mut hops = 0;
    while let Some(c) = rest.pop() {
        if c == "." {
            continue;
        }
        if c == ".." {
            done = match done.rfind('/') {
                Some(0) | None => "/".into(),
                Some(i) => done[..i].to_string(),
            };
            continue;
        }
        let next = join(&done, &c);
        match std::fs::read_link(&next) {
            Ok(t) if hops < 40 => {
                hops += 1;
                let t = t.to_string_lossy().into_owned();
                if t.starts_with('/') {
                    done = "/".into();
                }
                for part in t.split('/').filter(|x| !x.is_empty()).rev() {
                    rest.push(part.to_string());
                }
            }
            _ => done = next,
        }
    }
    done
}

fn isfile(p: &str) -> bool {
    std::fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

fn basename(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// repr() of a str
fn repr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::from(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c if !printable(c) => {
                let n = c as u32;
                if n <= 0xff {
                    out.push_str(&format!("\\x{n:02x}"));
                } else if n <= 0xffff {
                    out.push_str(&format!("\\u{n:04x}"));
                } else {
                    out.push_str(&format!("\\U{n:08x}"));
                }
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// str.isprintable for one character, as near as GLib's Unicode tables give it
fn printable(c: char) -> bool {
    if c == ' ' {
        return true;
    }
    use glib::ffi::*;
    !matches!(unsafe { g_unichar_type(c as u32) }, G_UNICODE_CONTROL | G_UNICODE_FORMAT | G_UNICODE_UNASSIGNED
        | G_UNICODE_PRIVATE_USE | G_UNICODE_SURROGATE | G_UNICODE_LINE_SEPARATOR
        | G_UNICODE_PARAGRAPH_SEPARATOR | G_UNICODE_SPACE_SEPARATOR)
}

fn repr_list(v: &[String]) -> String {
    format!("[{}]", v.iter().map(|s| repr(s)).collect::<Vec<_>>().join(", "))
}

/// subprocess.run(args, capture_output=True, text=True): (status, stdout, stderr). A program that
/// cannot be started stopped the Python one with a traceback: here a message and exit status 1.
fn run(args: &[&str], c_locale: bool) -> (i32, String, String) {
    let mut cmd = Command::new(args[0]);
    cmd.args(&args[1..]);
    if c_locale {
        cmd.env("LC_ALL", "C");
    }
    match cmd.output() {
        Ok(o) => (o.status.code().unwrap_or_else(|| -std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(1)),
                  String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()),
        Err(e) => {
            let t = e.to_string();
            let t = t.split(" (os error").next().unwrap_or(&t).to_string();
            eprintln!("{}: [Errno {}] {t}: '{}'", if e.kind() == std::io::ErrorKind::NotFound { "FileNotFoundError" } else { "OSError" },
                      e.raw_os_error().unwrap_or(0), args[0]);
            std::process::exit(1);
        }
    }
}

/// str.splitlines() for the text programs print
fn lines(s: &str) -> Vec<&str> {
    const ENDS: [char; 10] = ['\n', '\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}'];
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        if ENDS.contains(&c) {
            out.push(&s[start..i]);
            start = i + c.len_utf8();
            if c == '\r' && it.peek().map(|x| x.1) == Some('\n') {
                it.next();
                start += 1;
            }
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

fn py_strip(s: &str) -> &str {
    s.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

fn words(s: &str) -> Vec<&str> {
    s.split(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)).filter(|w| !w.is_empty()).collect()
}

// ------------------------------------------------------------------ finding the app
/// The launcher the menu shows as `name` (its Name, or its GenericName).
fn find_app(name: &str) -> Option<gio::DesktopAppInfo> {
    let mut hits: Vec<gio::DesktopAppInfo> = Vec::new();
    for a in gio::AppInfo::all() {
        let Ok(d) = a.downcast::<gio::DesktopAppInfo>() else { continue };
        let generic = d.generic_name().map(|g| g.to_string());
        if d.name() == name || d.display_name() == name || generic.as_deref() == Some(name) {
            hits.push(d);
        }
    }
    hits.sort_by_key(|a| !a.should_show());
    hits.into_iter().next()
}

fn filename(app: &gio::DesktopAppInfo) -> String {
    app.filename().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A launcher in ~/.local/share/applications may only change a system one:
/// then the system one says what is installed.
fn system_copy(app: &gio::DesktopAppInfo) -> String {
    let path = filename(app);
    let ua = user_apps();
    if !path.starts_with(&format!("{ua}/")) {
        return path;
    }
    let rel = normpath(&path[ua.len() + 1..]);
    for d in glib::system_data_dirs() {
        let p = join(&join(&d.to_string_lossy(), "applications"), &rel);
        if isfile(&p) {
            return p;
        }
    }
    path
}

fn dpkg_owner(path: &str) -> Option<String> {
    let mut paths = vec![path.to_string()];
    let real = realpath(path);
    if real != path {
        paths.push(real);
    }
    for p in paths {
        let (_, out, _) = run(&["dpkg-query", "-S", &p], false);
        for line in lines(&out) {
            let (pkgs, f) = match line.rfind(": ") {
                Some(i) => (&line[..i], &line[i + 2..]),
                None => ("", line),
            };
            if f == p && !pkgs.starts_with("diversion") {
                let first = pkgs.split(", ").next().unwrap_or("");
                return Some(first.split(':').next().unwrap_or("").to_string());
            }
        }
    }
    None
}

/// What `apt-get remove pkg` would take away, or Err(reason).
fn apt_removals(pkg: &str) -> Result<Vec<String>, String> {
    let (code, out, err) = run(&["apt-get", "-s", "remove", pkg], true);
    if code != 0 {
        let e = py_strip(&err);
        return Err(lines(e).last().map(|s| s.to_string()).unwrap_or_else(|| "apt could not work out the removal".into()));
    }
    let re = regex::Regex::new(r"(?m)^Remv (\S+)").unwrap();
    Ok(re.captures_iter(&out).map(|c| c[1].to_string()).collect())
}

fn is_core(pkg: &str) -> bool {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    if RE.get_or_init(|| regex::Regex::new(PROTECTED).unwrap()).is_match(pkg) {
        return true;
    }
    let (_, out, _) = run(&["dpkg-query", "-W", "-f", "${Essential} ${Priority}", pkg], false);
    let w = words(&out);
    w.first() == Some(&"yes") || matches!(w.last(), Some(&"required") | Some(&"important"))
}

fn exec_argv(app: &gio::DesktopAppInfo) -> Option<Vec<String>> {
    let exec = app.string("Exec").map(|s| s.to_string()).unwrap_or_default();
    let argv = glib::shell_parse_argv(&exec).ok()?;
    Some(argv.into_iter().map(|a| a.to_string_lossy().into_owned()).collect())
}

/// The full path of the program a launcher starts.
fn program(app: &gio::DesktopAppInfo) -> Option<String> {
    let argv: Vec<String> = exec_argv(app)?.into_iter().filter(|a| a != "env" && !a.contains('=')).collect();
    let first = argv.first()?;
    let p = glib::find_program_in_path(expanduser(first))?;
    Some(realpath(&p.to_string_lossy()))
}

/// The program a launcher starts, if it is a file in your home folder.
fn exec_file(app: &gio::DesktopAppInfo) -> Option<String> {
    for a in exec_argv(app)? {
        if a == "env" || a.contains('=') {
            continue;
        }
        let p = expanduser(&a);
        return (p.starts_with(&format!("{}/", home())) && isfile(&p)).then_some(p);
    }
    None
}

struct Plan {
    kind: &'static str,
    what: String,
    extra: Vec<String>,
    blocked: Option<String>,
    cmd: Option<Vec<String>>,
}

fn strs(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// How to uninstall.
fn plan(app: &gio::DesktopAppInfo) -> Plan {
    let name = app.display_name().to_string();
    let path = system_copy(app);
    let kf = glib::KeyFile::new();
    let _ = kf.load_from_file(&path, glib::KeyFileFlags::NONE);
    let key = |k: &str| kf.string("Desktop Entry", k).ok().map(|s| s.to_string());
    let h = home();

    if let Some(fp) = key("X-Flatpak").filter(|s| !s.is_empty()) {
        let wh = if path.starts_with(h) { "--user" } else { "--system" };
        return Plan { kind: "flatpak", what: fp.clone(), extra: vec![], blocked: None,
                      cmd: Some(strs(&["flatpak", "uninstall", wh, "-y", "--noninteractive", &fp])) };
    }
    let snap = key("X-SnapInstanceName").filter(|s| !s.is_empty())
        .or_else(|| if path.contains("/snapd/") { key("X-SnapAppName").filter(|s| !s.is_empty()) } else { None });
    if let Some(snap) = snap {
        return Plan { kind: "snap", what: snap.clone(), extra: vec![], blocked: None,
                      cmd: Some(strs(&["pkexec", "snap", "remove", &snap])) };
    }

    let mut pkg = dpkg_owner(&path).filter(|p| !p.is_empty());
    if pkg.is_none() && !path.starts_with(&format!("{h}/")) {
        // a hand-made launcher for a packaged program
        pkg = program(app).and_then(|p| dpkg_owner(&p)).filter(|p| !p.is_empty());
    }
    if let Some(pkg) = pkg {
        let removals = match apt_removals(&pkg) {
            Ok(r) => r,
            Err(e) => return Plan { kind: "deb", what: pkg, extra: vec![], cmd: None, blocked: Some(e) },
        };
        let core: Vec<&String> = removals.iter().filter(|p| is_core(p)).collect();
        if !core.is_empty() {
            let why = if core.iter().any(|p| **p == pkg) {
                format!("“{name}” is part of the desktop and is needed to keep it working.")
            } else {
                format!("Uninstalling it would also remove parts the desktop needs: {}.",
                        core.iter().take(6).map(|s| s.as_str()).collect::<Vec<_>>().join(", "))
            };
            return Plan { kind: "deb", what: pkg, extra: vec![], cmd: None, blocked: Some(why) };
        }
        let extra = removals.iter().filter(|p| **p != pkg).cloned().collect();
        let cmd = strs(&["pkexec", "env", "DEBIAN_FRONTEND=noninteractive", "apt-get", "remove", "-y", &pkg]);
        return Plan { kind: "deb", what: pkg, blocked: None, extra, cmd: Some(cmd) };
    }

    // Not from a package: a launcher you made (AppImage, a program in your home folder).
    if path.starts_with(&format!("{h}/")) {
        let mut files = vec![path.clone()];
        if let Some(prog) = exec_file(app) {
            if prog.to_lowercase().ends_with(".appimage") || prog.starts_with(&format!("{h}/Applications/")) {
                files.push(prog);
            }
        }
        let extra = files[1..].iter().map(|f| basename(f).to_string()).collect();
        let mut cmd = strs(&["gio", "trash", "--"]);
        cmd.extend(files);
        return Plan { kind: "home", what: path, extra, blocked: None, cmd: Some(cmd) };
    }
    Plan { kind: "unknown", what: path, extra: vec![], cmd: None,
           blocked: Some(format!("Could not find out how “{name}” was installed.")) }
}

fn friendly_error(text: &str) -> String {
    if text.contains("Could not get lock") || text.contains("is held by process") {
        return "Another install or update is running. Try again when it has finished.".into();
    }
    lines(py_strip(text)).into_iter().rfind(|l| !py_strip(l).is_empty())
        .map(|l| l.to_string()).unwrap_or_else(|| "Something went wrong.".into())
}

// ------------------------------------------------------------------ the dialog
type Buttons = Vec<(&'static str, Rc<dyn Fn()>, bool)>;

struct Alert {
    app: gio::DesktopAppInfo,
    cmd: Option<Vec<String>>,
    title: gtk::Label,
    msg: gtk::Label,
    spinner: gtk::Spinner,
    buttons: gtk::Box,
    default: RefCell<Option<gtk::Button>>,
    running: RefCell<bool>,
}

fn quit() {
    gtk::main_quit();
}

impl Alert {
    fn new(app: gio::DesktopAppInfo, p: Plan) -> Rc<Alert> {
        let dark = gtk::Settings::default().and_then(|s| s.gtk_theme_name())
            .is_some_and(|t| t.to_lowercase().contains("dark"));
        let mut css = CSS.to_string();
        for (k, v) in palette(dark) {
            css = format!("@define-color {k} {v};\n{css}");
        }
        let prov = gtk::CssProvider::new();
        let _ = prov.load_from_data(css.as_bytes());
        if let Some(screen) = gdk::Screen::default() {
            gtk::StyleContext::add_provider_for_screen(&screen, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        }
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title("Uninstall");
        win.style_context().add_class("mac-alert");
        if let Some(vis) = WidgetExt::screen(&win).and_then(|s| s.rgba_visual()) {
            win.set_visual(Some(&vis));
        }
        win.set_app_paintable(true);
        win.set_decorated(false);
        win.set_resizable(false);
        win.set_keep_above(true);
        win.set_skip_taskbar_hint(true);
        win.set_type_hint(gdk::WindowTypeHint::Dialog);
        win.set_position(gtk::WindowPosition::CenterAlways);

        let bx = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bx.style_context().add_class("alert");
        bx.set_size_request(280, -1);
        let gicon = app.icon().unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
        let icon = gtk::Image::from_gicon(&gicon, gtk::IconSize::Dialog);
        icon.set_pixel_size(64);
        bx.pack_start(&icon, false, false, 0);
        let label = |cls: &str, top: i32| {
            let lb = gtk::Label::new(None);
            lb.set_line_wrap(true);
            lb.set_max_width_chars(36);
            lb.set_justify(gtk::Justification::Center);
            lb.set_margin_top(top);
            lb.style_context().add_class(cls);
            bx.pack_start(&lb, false, false, 0);
            lb
        };
        let title = label("title", 14);
        let msg = label("message", 8);
        let spinner = gtk::Spinner::new();
        spinner.set_margin_top(14);
        spinner.set_no_show_all(true);
        bx.pack_start(&spinner, false, false, 0);
        let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        buttons.set_homogeneous(true);
        buttons.set_margin_top(18);
        bx.pack_start(&buttons, false, false, 0);
        win.add(&bx);

        let me = Rc::new(Alert { app, cmd: p.cmd.clone(), title, msg, spinner, buttons,
                                 default: RefCell::default(), running: RefCell::new(false) });
        let m = me.clone();
        win.connect_key_press_event(move |_, ev| m.on_key(ev));
        win.connect_delete_event(|_, _| {
            quit();
            glib::Propagation::Stop
        });

        let name = me.app.display_name().to_string();
        if let Some(b) = &p.blocked {
            me.say(&format!("“{name}” can’t be uninstalled"), b, vec![("OK", Rc::new(quit), true)]);
        } else {
            let mut msg = match p.kind {
                "home" => "It will be moved to the Trash.",
                _ => "It will be removed from this computer.",
            }.to_string();
            if !p.extra.is_empty() {
                let more = p.extra.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
                    + if p.extra.len() > 8 { " and more" } else { "" };
                msg += &format!(" These go with it: {more}.");
            }
            msg += " Your documents and its settings are kept.";
            let m = me.clone();
            me.say(&format!("Are you sure you want to uninstall “{name}”?"), &msg,
                   vec![("Cancel", Rc::new(quit), false), ("Uninstall", Rc::new(move || Alert::start(&m)), true)]);
        }
        win.show_all();
        win.present_with_time(gtk::current_event_time());
        me
    }

    fn say(&self, title: &str, msg: &str, buttons: Buttons) {
        self.title.set_text(title);
        self.msg.set_text(msg);
        self.msg.set_visible(!msg.is_empty());
        for c in self.buttons.children() {
            unsafe { c.destroy() };
        }
        *self.default.borrow_mut() = None;
        let any = !buttons.is_empty();
        for (text, f, primary) in buttons {
            let b = gtk::Button::with_label(text);
            b.connect_clicked(move |_| f());
            if primary {
                b.style_context().add_class("primary");
                *self.default.borrow_mut() = Some(b.clone());
            }
            self.buttons.pack_start(&b, true, true, 0);
            b.show();
        }
        self.buttons.set_visible(any);
        let d = self.default.borrow().clone();
        if let Some(d) = d {
            d.grab_focus();
        }
    }

    fn on_key(&self, ev: &gdk::EventKey) -> glib::Propagation {
        use gdk::keys::constants as k;
        let key = ev.keyval();
        let d = self.default.borrow().clone();
        if key == k::Escape && !*self.running.borrow() {
            quit();
        } else if (key == k::Return || key == k::KP_Enter) && d.is_some() {
            d.unwrap().clicked();
        } else {
            return glib::Propagation::Proceed;
        }
        glib::Propagation::Stop
    }

    fn start(me: &Rc<Alert>) {
        let name = me.app.display_name().to_string();
        me.say(&format!("Uninstalling “{name}”…"), "", vec![]);
        me.spinner.show();
        me.spinner.start();
        let cmd = me.cmd.clone().unwrap_or_default();
        let argv: Vec<&std::ffi::OsStr> = cmd.iter().map(std::ffi::OsStr::new).collect();
        let flags = gio::SubprocessFlags::STDOUT_SILENCE | gio::SubprocessFlags::STDERR_PIPE;
        let proc = match gio::Subprocess::newv(&argv, flags) {
            Ok(p) => p,
            Err(e) => return me.failed(e.message()),
        };
        *me.running.borrow_mut() = true;
        let m = me.clone();
        let p2 = proc.clone();
        proc.communicate_utf8_async(None, gio::Cancellable::NONE, move |res| {
            let err = res.ok().and_then(|(_, e)| e).map(|e| e.to_string()).unwrap_or_default();
            m.done(&p2, &err);
        });
    }

    fn done(&self, proc: &gio::Subprocess, err: &str) {
        self.spinner.stop();
        self.spinner.hide();
        let code = if proc.has_exited() { proc.exit_status() } else { 1 };
        *self.running.borrow_mut() = false;
        let name = self.app.display_name().to_string();
        let cmd0 = self.cmd.as_ref().and_then(|c| c.first().cloned()).unwrap_or_default();
        if code == 0 {
            let _ = Command::new("notify-send").args(["-i", "user-trash-full", "App uninstalled",
                                                       &format!("“{name}” was uninstalled.")]).spawn();
            quit();
        } else if cmd0 == "pkexec" && (code == 126 || code == 127) {
            quit(); // password window cancelled
        } else {
            self.failed(&friendly_error(err));
        }
    }

    fn failed(&self, why: &str) {
        self.spinner.hide();
        self.say(&format!("“{}” was not uninstalled", self.app.display_name()), why, vec![("OK", Rc::new(quit), true)]);
    }
}

/// gtk_init_check with the real arguments, as PyGObject does on import (it also takes GTK's own
/// options such as --display out of them).
fn gtk_init_args() -> Vec<String> {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let owned: Vec<CString> = args.iter().map(|a| CString::new(a.as_bytes()).unwrap_or_default()).collect();
    let mut ptrs: Vec<*mut libc::c_char> = owned.iter().map(|c| c.as_ptr() as *mut _).collect();
    ptrs.push(std::ptr::null_mut());
    let mut argc = args.len() as libc::c_int;
    let mut argv = ptrs.as_mut_ptr();
    let ok = unsafe { gtk::ffi::gtk_init_check(&mut argc, &mut argv) } != 0;
    let rest = (0..argc as usize)
        .map(|i| unsafe { CStr::from_ptr(*argv.add(i)) }.to_string_lossy().into_owned())
        .collect();
    if ok {
        unsafe { gtk::set_initialized() };
    }
    rest
}

fn main() {
    let argv = gtk_init_args();
    let args: Vec<String> = argv.into_iter().skip(1).collect();
    let check = args.iter().any(|a| a == "--check");
    let args: Vec<String> = args.into_iter().filter(|a| a != "--check").collect();
    let app = if args.len() == 2 && args[0] == "--app" {
        find_app(&args[1])
    } else if args.len() == 2 && args[0] == "--desktop" && isfile(&args[1]) {
        match gio::DesktopAppInfo::from_filename(&args[1]) {
            Some(a) => Some(a),
            None => {
                // stopped the Python one ("constructor returned NULL")
                eprintln!("app-uninstall: {}: not a usable .desktop file", args[1]);
                std::process::exit(1);
            }
        }
    } else {
        eprintln!("usage: app-uninstall [--check] --app NAME | --desktop FILE");
        std::process::exit(2);
    };
    let Some(app) = app else {
        eprintln!("app-uninstall: no app called {}", args[1]);
        std::process::exit(1);
    };
    let p = plan(&app);
    if check {
        println!("{} ({})", app.display_name(), filename(&app));
        println!("  kind: {}", p.kind);
        println!("  what: {}", p.what);
        println!("  extra: {}", repr_list(&p.extra));
        println!("  blocked: {}", p.blocked.as_deref().unwrap_or("None"));
        println!("  cmd: {}", p.cmd.as_deref().map(repr_list).unwrap_or_else(|| "None".into()));
        return;
    }
    if !gtk::is_initialized() {
        eprintln!("app-uninstall: cannot open display");
        std::process::exit(1);
    }
    let _alert = Alert::new(app, p);
    gtk::main();
}
