//! Settings > Default Apps, like Windows Settings > Apps > Default apps.
//!   system-settings default-apps            the main list: web browser, email, music, video…
//!   system-settings default-apps --types    straight to "Choose defaults by file type"
//!   system-settings default-apps --links    straight to "Choose defaults by link type"
//! Each row shows the app that opens that kind of thing now; click it to pick another.
//! A choice is written everywhere Linux looks for one, so every app agrees:
//!   ~/.config/mimeapps.list           what most apps use (GIO, xdg-open)
//!   ~/.config/xfce4/helpers.rc        Xfce's own preferred browser, email, files, terminal
//!   Flatpak's saved choices           Flatpak apps (Teams…) open links through a portal that
//!                                     remembers a choice per app: those are kept in step too,
//!                                     or Teams would keep opening the old browser.

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::{Rc, Weak};

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::py;
use crate::ui::{self, label};

const SHOW_MAX: usize = 150; // rows on the file/link type pages before you have to search

const CSS: &str = "
.da-page-title { font-weight: 700; font-size: 15px; }
.da-group {
  background-color: alpha(currentColor, 0.045); border-radius: 10px;
  border: 1px solid alpha(currentColor, 0.09);
}
.da-row { padding: 9px 12px; }
.da-row-button { padding: 0; border-radius: 0; border: none; box-shadow: none;
  background: transparent; background-image: none; }
.da-row-button:hover { background-color: alpha(currentColor, 0.05); }
.da-group > .da-sep { min-height: 1px; background-color: alpha(currentColor, 0.09);
  margin: 0 12px; }
.da-name { font-weight: 600; font-size: 13px; }
.da-status { font-size: 11px; opacity: 0.7; }
.da-section { font-weight: 700; font-size: 13px; margin: 6px 4px 0 4px; }
.da-chevron { opacity: 0.45; }
.da-back { padding: 2px 6px; border: none; box-shadow: none; background: transparent; }
.da-back:hover { background-color: alpha(currentColor, 0.08); }
.da-picker { padding: 3px 8px; }
.da-picker-label { font-size: 13px; }
.da-choice { padding: 6px 10px; border: none; box-shadow: none; background: transparent;
  background-image: none; border-radius: 6px; }
.da-choice:hover { background-color: alpha(currentColor, 0.08); }
";

type Category = (&'static str, &'static str, &'static str, &'static str, &'static str, &'static [&'static str], Option<&'static str>);

// key, name, what it opens, symbol, badge colour, file/link types (first is the one shown),
// Xfce helper category (or None).
const CATEGORIES: &[Category] = &[
    ("browser", "Web browser", "Links and web pages", "web-browser-symbolic", "#0a7aff",
     &["x-scheme-handler/https", "x-scheme-handler/http", "text/html", "application/xhtml+xml",
       "x-scheme-handler/about", "x-scheme-handler/unknown"], Some("WebBrowser")),
    ("mail", "Email", "Email links (mailto:)", "mail-unread-symbolic", "#0a7aff",
     &["x-scheme-handler/mailto"], Some("MailReader")),
    ("music", "Music player", "MP3, M4A, FLAC, WAV, OGG…", "audio-x-generic-symbolic", "#ff2d55",
     &["audio/mpeg", "audio/mp4", "audio/x-m4a", "audio/flac", "audio/x-flac", "audio/ogg",
       "audio/x-vorbis+ogg", "audio/x-opus+ogg", "audio/x-wav", "audio/wav", "audio/aac",
       "audio/x-aac", "audio/webm", "audio/x-ms-wma"], None),
    ("video", "Video player", "MP4, MKV, WebM, AVI, MOV…", "video-x-generic-symbolic", "#af52de",
     &["video/mp4", "video/x-matroska", "video/webm", "video/x-msvideo", "video/quicktime",
       "video/mpeg", "video/ogg", "video/3gpp", "video/x-flv", "video/x-ms-wmv", "video/mp2t"], None),
    ("photos", "Photo viewer", "JPEG, PNG, GIF, WebP, HEIC…", "image-x-generic-symbolic", "#ff9500",
     &["image/jpeg", "image/png", "image/gif", "image/bmp", "image/webp", "image/tiff",
       "image/heic", "image/heif", "image/avif", "image/x-icon"], None),
    ("pdf", "PDF viewer", "PDF documents", "x-office-document-symbolic", "#ff3b30",
     &["application/pdf"], None),
    ("text", "Text editor", "Plain text files", "accessories-text-editor-symbolic", "#8e8e93",
     &["text/plain", "text/markdown", "text/x-log"], None),
    ("files", "File manager", "Folders", "folder-symbolic", "#34c759",
     &["inode/directory"], Some("FileManager")),
    ("archive", "Archives", "ZIP, 7Z, RAR, TAR…", "package-x-generic-symbolic", "#a2845e",
     &["application/zip", "application/x-7z-compressed", "application/x-rar",
       "application/vnd.rar", "application/x-tar", "application/x-compressed-tar",
       "application/x-bzip-compressed-tar", "application/x-xz-compressed-tar", "application/gzip"],
     None),
    ("calendar", "Calendar", "Calendar invites (.ics)", "x-office-calendar-symbolic", "#ff3b30",
     &["text/calendar"], None),
    ("terminal", "Terminal", "Command line windows", "utilities-terminal-symbolic", "#3a3a3c",
     &[], Some("TerminalEmulator")),
];

/// Setting one of these types on its own also sets Xfce's matching preferred app.
fn type_helper(t: &str) -> Option<&'static str> {
    match t {
        "x-scheme-handler/https" | "x-scheme-handler/http" => Some("WebBrowser"),
        "x-scheme-handler/mailto" => Some("MailReader"),
        "inode/directory" => Some("FileManager"),
        _ => None,
    }
}
const WEB: [&str; 2] = ["x-scheme-handler/http", "x-scheme-handler/https"];

fn join(a: &str, b: &str) -> String {
    if a.ends_with('/') { format!("{a}{b}") } else { format!("{a}/{b}") }
}

fn helpers_rc() -> String {
    join(&join(&glib::user_config_dir().to_string_lossy(), "xfce4"), "helpers.rc")
}

fn helpers_dirs() -> Vec<String> {
    let mut v = vec![join(&join(&glib::user_data_dir().to_string_lossy(), "xfce4"), "helpers")];
    v.extend(glib::system_data_dirs().iter().map(|d| join(&join(&d.to_string_lossy(), "xfce4"), "helpers")));
    v
}

// ------------------------------------------------------------------ finding apps
fn default_for(ctype: &str) -> Option<gio::AppInfo> {
    gio::AppInfo::default_for_type(ctype, false)
}

fn name_of(a: &gio::AppInfo) -> String {
    a.display_name().to_string()
}

fn id_of(a: &gio::AppInfo) -> Option<String> {
    a.id().map(|s| s.to_string())
}

/// One entry per app name (Brave installs two launchers with the same name), sorted.
fn dedupe(apps: Vec<gio::AppInfo>, keep: Option<&gio::AppInfo>) -> Vec<gio::AppInfo> {
    let mut seen: Vec<(String, gio::AppInfo)> = Vec::new();
    for a in apps {
        let k = py::casefold(&name_of(&a));
        let keep_this = keep.is_some_and(|k| id_of(&a) == id_of(k));
        match seen.iter_mut().find(|(n, _)| *n == k) {
            None => seen.push((k, a)),
            Some(slot) if keep_this => slot.1 = a,
            Some(_) => {}
        }
    }
    let mut out: Vec<gio::AppInfo> = seen.into_iter().map(|(_, a)| a).collect();
    out.sort_by_cached_key(|a| py::casefold(&name_of(a)));
    out
}

fn apps_for(ctype: &str) -> Vec<gio::AppInfo> {
    let apps = gio::AppInfo::all_for_type(ctype).into_iter().filter(|a| a.should_show()).collect();
    dedupe(apps, default_for(ctype).as_ref())
}

fn terminals() -> Vec<gio::AppInfo> {
    let out = gio::AppInfo::all().into_iter().filter(|a| {
        let cats = a.downcast_ref::<gio::DesktopAppInfo>().and_then(|d| d.categories()).map(|c| c.to_string());
        a.should_show() && cats.is_some_and(|c| !c.is_empty() && c.split(';').any(|x| x == "TerminalEmulator"))
    }).collect();
    dedupe(out, None)
}

fn supports(app: &gio::AppInfo, ctype: &str) -> bool {
    app.supported_types().iter().any(|t| t == ctype)
}

// ------------------------------------------------------------------ Xfce's preferred apps
fn read_rc() -> Vec<String> {
    match std::fs::read(helpers_rc()) {
        Ok(b) => py::splitlines(&String::from_utf8_lossy(&b).replace("\r\n", "\n").replace('\r', "\n")),
        Err(_) => Vec::new(),
    }
}

/// The helper id Xfce uses now for a category, e.g. 'brave-browser'.
fn helper_for(category: &str) -> Option<String> {
    let pre = format!("{category}=");
    read_rc().iter().find(|l| l.starts_with(&pre)).map(|l| py::strip(l.split_once('=').unwrap().1).to_string())
}

fn helper_file(hid: &str) -> Option<String> {
    helpers_dirs().into_iter().map(|d| join(&d, &format!("{hid}.desktop"))).find(|p| py::isfile(p))
}

/// A command's name, and the name of the program it really is (x-terminal-emulator ->
/// lite-terminal through /etc/alternatives).
fn names(cmd: &str) -> BTreeSet<String> {
    let full = py::which(cmd).unwrap_or_else(|| cmd.to_string());
    BTreeSet::from([py::basename(cmd).to_string(), py::basename(&py::realpath(&full)).to_string()])
}

/// (app, name) for Xfce's current helper of a category, matched to an installed app.
fn helper_app(category: &str, options: &[gio::AppInfo]) -> (Option<gio::AppInfo>, Option<String>) {
    let Some(hid) = helper_for(category).filter(|h| !h.is_empty()) else { return (None, None) };
    let Some(path) = helper_file(&hid) else { return (None, None) };
    let kf = glib::KeyFile::new();
    if kf.load_from_file(&path, glib::KeyFileFlags::NONE).is_err() {
        return (None, Some(hid));
    }
    let get = |key: &str| kf.string("Desktop Entry", key).map(|s| s.to_string()).unwrap_or_default();
    let ours = get("X-BOBW-App");
    if !ours.is_empty() {
        if let Some(a) = gio::DesktopAppInfo::new(&ours) {
            return (Some(a.upcast()), None);
        }
    }
    let mut bins: Vec<String> = get("X-XFCE-Binaries").split(';').filter(|b| !b.is_empty()).map(String::from).collect();
    let cmds = get("X-XFCE-Commands");
    let cmd: Vec<&str> = py::words(cmds.split(';').next().unwrap_or("")).collect();
    if let Some(c) = cmd.first().filter(|c| **c != "%B") {
        bins.push(c.to_string());
    }
    let mut want: BTreeSet<String> = bins.iter().flat_map(|b| names(b)).collect();
    want.insert(get("Name"));
    for a in options {
        let exe = a.executable().to_string_lossy().into_owned();
        let mine = if exe.is_empty() { BTreeSet::new() } else { names(&exe) };
        let id = crate::strip_desktop(id_of(a).as_deref().unwrap_or(""));
        if !mine.is_disjoint(&want) || want.contains(&id) {
            return (Some(a.clone()), None);
        }
    }
    let name = get("Name");
    (None, Some(if name.is_empty() { hid } else { name }))
}

/// The app's command without %u, %F, @@u… placeholders
/// (Python: re.sub(r'\s+(@@[a-z]?|%[a-zA-Z])(?=\s|$)', '', cmd).strip()).
fn plain_command(app: &gio::AppInfo) -> String {
    let cmd = app.commandline().map(|p| p.to_string_lossy().into_owned())
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| app.executable().to_string_lossy().into_owned());
    let ch: Vec<char> = cmd.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let end_ok = |j: usize| j == ch.len() || py::is_space(ch[j]);
    while i < ch.len() {
        if py::is_space(ch[i]) {
            let mut j = i;
            while j < ch.len() && py::is_space(ch[j]) {
                j += 1;
            }
            // the placeholder after the run of spaces, if there is one
            let tok = if ch.get(j) == Some(&'@') && ch.get(j + 1) == Some(&'@') {
                if ch.get(j + 2).is_some_and(|c| c.is_ascii_lowercase()) && end_ok(j + 3) {
                    Some(3)
                } else if end_ok(j + 2) {
                    Some(2)
                } else {
                    None
                }
            } else if ch.get(j) == Some(&'%') && ch.get(j + 1).is_some_and(|c| c.is_ascii_alphabetic()) && end_ok(j + 2) {
                Some(2)
            } else {
                None
            };
            match tok {
                Some(n) => i = j + n,
                None => {
                    out.extend(&ch[i..j]);
                    i = j;
                }
            }
        } else {
            out.push(ch[i]);
            i += 1;
        }
    }
    py::strip(&out).to_string()
}

fn oserror(e: &std::io::Error, path: &str) -> String {
    let t = e.to_string();
    let t = t.split(" (os error").next().unwrap_or(&t).to_string();
    match e.raw_os_error() {
        Some(n) => format!("[Errno {n}] {t}: '{path}'"),
        None => t,
    }
}

/// Makes `app` Xfce's preferred app for a category (what Preferred Applications does).
fn set_helper(category: &str, app: &gio::AppInfo) -> Result<(), String> {
    let cmd = plain_command(app);
    if cmd.is_empty() {
        return Ok(());
    }
    let param = if category == "MailReader" { format!("{cmd} \"mailto:%s\"") } else { format!("{cmd} \"%s\"") };
    let icon = app.icon().and_then(|i| IconExt::to_string(&i)).map(|s| s.to_string()).unwrap_or_default();
    let hid = format!("bobw-{category}");
    let lines = ["[Desktop Entry]".to_string(), "NoDisplay=true".into(), "Version=1.0".into(), "Type=X-XFCE-Helper".into(),
                 format!("X-XFCE-Category={category}"), format!("X-XFCE-Commands={cmd}"),
                 format!("X-XFCE-CommandsWithParameter={param}"), format!("Icon={icon}"),
                 format!("Name={}", name_of(app)), format!("X-BOBW-App={}", id_of(app).unwrap_or_else(|| "None".into()))];
    let dir = helpers_dirs().remove(0);
    std::fs::create_dir_all(&dir).map_err(|e| oserror(&e, &dir))?;
    let f = join(&dir, &format!("{hid}.desktop"));
    std::fs::write(&f, lines.join("\n") + "\n").map_err(|e| oserror(&e, &f))?;
    let pre = format!("{category}=");
    let mut rc: Vec<String> = read_rc().into_iter().filter(|l| !l.starts_with(&pre)).collect();
    rc.push(format!("{category}={hid}"));
    let rcf = helpers_rc();
    let parent = rcf.rsplit_once('/').map(|(p, _)| p.to_string()).unwrap_or_default();
    std::fs::create_dir_all(&parent).map_err(|e| oserror(&e, &parent))?;
    std::fs::write(&rcf, rc.join("\n") + "\n").map_err(|e| oserror(&e, &rcf))?;
    Ok(())
}

// ------------------------------------------------------------------ Flatpak's saved choices
/// Flatpak apps open files and links through the desktop portal, which remembers one app
/// per Flatpak app and type, ahead of the default. Point those saved choices at the new
/// default; for web links, give every Flatpak app one, so none asks 'which app?'.
fn sync_flatpak(types: &[String], app: &gio::AppInfo) {
    if py::which("flatpak").is_none() {
        return;
    }
    let types: BTreeSet<String> = types.iter().cloned().collect();
    let id = id_of(app).unwrap_or_else(|| "None".into());
    std::thread::spawn(move || {
        let run = |args: &[&str]| -> Result<String, String> {
            run_capture(args, 15)
        };
        let r: Result<(), String> = (|| {
            let table = run(&["flatpak", "permissions", "desktop-used-apps"])?;
            let mut pairs: BTreeSet<(String, String)> = BTreeSet::new();
            for line in py::splitlines(&table) {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() >= 3 && types.contains(parts[1]) {
                    pairs.insert((parts[1].into(), parts[2].into()));
                }
            }
            let web: Vec<&String> = types.iter().filter(|t| WEB.contains(&t.as_str())).collect();
            if !web.is_empty() {
                let list = run(&["flatpak", "list", "--app", "--columns=application"])?;
                for t in &web {
                    for fp in py::words(&list) {
                        pairs.insert(((*t).clone(), fp.to_string()));
                    }
                }
            }
            for (t, fp) in pairs {
                run(&["flatpak", "permission-set", "desktop-used-apps", &t, &fp, &id, "3", "3"])?;
            }
            Ok(())
        })();
        if let Err(e) = r {
            eprintln!("settings: default apps: flatpak: {e}");
        }
    });
}

/// subprocess.run(args, capture_output=True, text=True, timeout=…).stdout; Err where Python
/// raised (the program missing, or too slow)
fn run_capture(args: &[&str], timeout: u64) -> Result<String, String> {
    use std::io::Read;
    use std::process::{Command, Stdio};
    let mut child = Command::new(args[0]).args(&args[1..]).stdin(Stdio::null()).stdout(Stdio::piped())
        .stderr(Stdio::piped()).spawn().map_err(|e| oserror(&e, args[0]))?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = out.read_to_end(&mut s);
        s
    });
    std::thread::spawn(move || {
        let mut s = Vec::new();
        let _ = err.read_to_end(&mut s);
    });
    let start = std::time::Instant::now();
    loop {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        if start.elapsed().as_secs() >= timeout {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("Command '{args:?}' timed out after {timeout} seconds"));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(String::from_utf8_lossy(&reader.join().unwrap_or_default()).into_owned())
}

/// Makes `app` the default for each type it can open (and always for `primary`).
fn make_default(app: &gio::AppInfo, types: &[&str], primary: &str) -> Result<(), String> {
    let mut done = Vec::new();
    for t in types {
        if *t == primary || supports(app, t) {
            app.set_as_default_for_type(t).map_err(|e| e.message().to_string())?;
            done.push(t.to_string());
        }
    }
    let mut cats: Vec<&str> = Vec::new();
    for t in &done {
        if let Some(c) = type_helper(t) {
            if !cats.contains(&c) {
                cats.push(c);
            }
        }
    }
    for c in cats {
        set_helper(c, app)?;
    }
    sync_flatpak(&done, app);
    Ok(())
}

// ------------------------------------------------------------------ file types
/// mime type -> ['.png', …] from the shared MIME database.
fn extensions() -> HashMap<String, Vec<String>> {
    let mut out: HashMap<String, Vec<String>> = HashMap::new();
    let mut dirs = vec![glib::user_data_dir()];
    dirs.extend(glib::system_data_dirs());
    for d in dirs {
        let Ok(b) = std::fs::read(d.join("mime").join("globs2")) else { continue };
        let text = String::from_utf8_lossy(&b).replace("\r\n", "\n").replace('\r', "\n");
        for line in text.split_inclusive('\n') {
            let parts: Vec<&str> = line.trim_end_matches('\n').split(':').collect();
            if parts.len() < 3 || line.starts_with('#') {
                continue;
            }
            let glob = parts[2];
            let ok = glob.len() > 2 && glob.starts_with("*.")
                && glob[2..].bytes().all(|c| c.is_ascii_alphanumeric() || b"+_.-".contains(&c));
            if ok {
                let ext = glob[1..].to_lowercase();
                let lst = out.entry(parts[1].to_string()).or_default();
                if !lst.contains(&ext) {
                    lst.push(ext);
                }
            }
        }
    }
    out
}

/// Every file and link type that some installed app says it can open.
fn known_types() -> BTreeSet<String> {
    let mut types = BTreeSet::new();
    for a in gio::AppInfo::all() {
        if a.should_show() {
            types.extend(a.supported_types().iter().map(|t| t.to_string()));
        }
    }
    types
}

// ------------------------------------------------------------------ small widgets
fn group(rows: &[gtk::Widget]) -> gtk::Box {
    ui::group(rows, "da-group", "da-sep")
}

fn app_icon(app: Option<&gio::AppInfo>, size: i32) -> gtk::Image {
    let img = match app.and_then(|a| a.icon()) {
        Some(i) => gtk::Image::from_gicon(&i, gtk::IconSize::LargeToolbar),
        None => gtk::Image::from_icon_name(Some("application-x-executable"), gtk::IconSize::LargeToolbar),
    };
    img.set_pixel_size(size);
    img
}

type Current = Box<dyn Fn() -> (Option<gio::AppInfo>, Option<String>)>;
type Options = Box<dyn Fn() -> Vec<gio::AppInfo>>;
type Apply = Box<dyn Fn(&gio::AppInfo) -> Result<(), String>>;

/// The button on the right of a row: the current app; click to choose another.
struct Picker {
    owner: Weak<Page>,
    button: gtk::Button,
    bx: gtk::Box,
    current: Current,
    options: Options,
    apply: Apply,
    ctype: Option<String>,
}

impl Picker {
    fn new(owner: &Rc<Page>, current: Current, options: Options, apply: Apply, ctype: Option<&str>) -> Rc<Picker> {
        let button = gtk::Button::new();
        button.style_context().add_class("da-picker");
        button.set_valign(gtk::Align::Center);
        let bx = gtk::Box::new(gtk::Orientation::Horizontal, 7);
        button.add(&bx);
        let p = Rc::new(Picker { owner: Rc::downgrade(owner), button: button.clone(), bx, current, options, apply, ctype: ctype.map(String::from) });
        let me = p.clone();
        button.connect_clicked(move |_| me.open());
        owner.pickers.borrow_mut().push(Rc::downgrade(&p));
        let (own, weak) = (Rc::downgrade(owner), Rc::downgrade(&p));
        button.connect_destroy(move |_| {
            if let Some(o) = own.upgrade() {
                o.pickers.borrow_mut().retain(|x| !x.ptr_eq(&weak));
            }
        });
        p.update();
        p
    }

    fn update(&self) {
        for c in self.bx.children() {
            unsafe { c.destroy() };
        }
        let (app, name) = (self.current)();
        let text = match &app {
            Some(a) => {
                self.bx.pack_start(&app_icon(Some(a), 20), false, false, 0);
                name_of(a)
            }
            None => {
                self.bx.pack_start(&gtk::Image::from_icon_name(Some("list-add-symbolic"), gtk::IconSize::Menu), false, false, 0);
                name.filter(|n| !n.is_empty()).unwrap_or_else(|| "Choose a default".into())
            }
        };
        let lb = label(&text, "da-picker-label");
        lb.set_ellipsize(pango::EllipsizeMode::End);
        lb.set_max_width_chars(22);
        self.bx.pack_start(&lb, false, false, 0);
        let arrow = gtk::Image::from_icon_name(Some("pan-down-symbolic"), gtk::IconSize::Menu);
        arrow.style_context().add_class("da-chevron");
        self.bx.pack_start(&arrow, false, false, 0);
        self.button.set_tooltip_text(Some(&if app.is_some() {
            format!("Opens with {text}. Click to choose another app.")
        } else {
            "Click to choose the app that opens these".to_string()
        }));
        self.bx.show_all();
    }

    fn open(self: &Rc<Self>) {
        let pop = gtk::Popover::new(Some(&self.button));
        pop.set_position(gtk::PositionType::Bottom);
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 2);
        outer.set_margin_top(6);
        outer.set_margin_bottom(6);
        outer.set_margin_start(6);
        outer.set_margin_end(6);
        let head = label("Choose an app", "da-status");
        head.set_margin_start(10);
        head.set_margin_bottom(4);
        head.set_margin_top(2);
        outer.pack_start(&head, false, false, 0);
        let lst = gtk::Box::new(gtk::Orientation::Vertical, 1);
        let cur = (self.current)().0;
        let opts = (self.options)();
        for a in &opts {
            let b = gtk::Button::new();
            b.set_relief(gtk::ReliefStyle::None);
            b.style_context().add_class("da-choice");
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            row.pack_start(&app_icon(Some(a), 24), false, false, 0);
            row.pack_start(&label(&name_of(a), "da-name"), true, true, 0);
            if cur.as_ref().is_some_and(|c| id_of(c) == id_of(a)) {
                row.pack_end(&gtk::Image::from_icon_name(Some("object-select-symbolic"), gtk::IconSize::Menu), false, false, 0);
            }
            b.add(&row);
            let (me, pop2, a) = (self.clone(), pop.clone(), a.clone());
            b.connect_clicked(move |_| {
                pop2.popdown();
                me.choose(&a);
            });
            lst.pack_start(&b, false, false, 0);
        }
        if opts.is_empty() {
            let l = label("No installed app says it can open these.", "da-status");
            ui::margins(&l, 10, 10);
            lst.pack_start(&l, false, false, 0);
        }
        let sc = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        sc.set_hscrollbar_policy(gtk::PolicyType::Never);
        sc.set_propagate_natural_height(true);
        sc.set_max_content_height(380);
        sc.set_min_content_width(260);
        sc.add(&lst);
        outer.pack_start(&sc, false, false, 0);
        if self.ctype.is_some() {
            let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
            sep.set_margin_top(4);
            sep.set_margin_bottom(4);
            outer.pack_start(&sep, false, false, 0);
            let more = gtk::Button::with_label("Look for another app on this PC…");
            more.set_relief(gtk::ReliefStyle::None);
            more.style_context().add_class("da-choice");
            let (me, pop2) = (self.clone(), pop.clone());
            more.connect_clicked(move |_| {
                pop2.popdown();
                me.more();
            });
            outer.pack_start(&more, false, false, 0);
        }
        pop.add(&outer);
        outer.show_all();
        pop.popup();
    }

    fn more(self: &Rc<Self>) {
        let Some(owner) = self.owner.upgrade() else { return };
        let ctype = self.ctype.clone().unwrap_or_default();
        let dlg = gtk::AppChooserDialog::for_content_type(Some(&owner.win), gtk::DialogFlags::MODAL, &ctype);
        if let Ok(w) = dlg.widget().downcast::<gtk::AppChooserWidget>() {
            w.set_show_all(true);
            w.set_show_default(true);
        }
        let app = if dlg.run() == gtk::ResponseType::Ok { dlg.app_info() } else { None };
        unsafe { dlg.destroy() };
        if let Some(a) = app {
            self.choose(&a);
        }
    }

    fn choose(&self, app: &gio::AppInfo) {
        let Some(owner) = self.owner.upgrade() else { return };
        if let Err(e) = (self.apply)(app) {
            let dlg = gtk::MessageDialog::new(Some(&owner.win), gtk::DialogFlags::MODAL, gtk::MessageType::Error,
                                              gtk::ButtonsType::Ok, &format!("Could not make {} the default", name_of(app)));
            dlg.set_secondary_text(Some(&e));
            dlg.run();
            unsafe { dlg.destroy() };
        }
        owner.update_all();
    }
}

fn picker_row(badge: Option<gtk::DrawingArea>, name: &str, sub: Option<&str>, picker: &Picker) -> gtk::Widget {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.style_context().add_class("da-row");
    if let Some(b) = badge {
        row.pack_start(&b, false, false, 0);
    }
    let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
    txt.set_valign(gtk::Align::Center);
    let n = label(name, "da-name");
    n.set_ellipsize(pango::EllipsizeMode::End);
    txt.pack_start(&n, false, false, 0);
    if let Some(sub) = sub.filter(|s| !s.is_empty()) {
        let s = label(sub, "da-status");
        s.set_ellipsize(pango::EllipsizeMode::End);
        txt.pack_start(&s, false, false, 0);
    }
    row.pack_start(&txt, true, true, 0);
    row.pack_end(&picker.button, false, false, 0);
    row.upcast()
}

fn nav_row(name: &str, sub: &str, icon: &str, colour: &str, cb: impl Fn() + 'static) -> gtk::Widget {
    let b = gtk::Button::new();
    b.set_relief(gtk::ReliefStyle::None);
    b.style_context().add_class("da-row-button");
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.style_context().add_class("da-row");
    row.pack_start(&ui::badge(icon, "application-x-executable-symbolic", colour, 30), false, false, 0);
    let txt = gtk::Box::new(gtk::Orientation::Vertical, 2);
    txt.set_valign(gtk::Align::Center);
    txt.pack_start(&label(name, "da-name"), false, false, 0);
    txt.pack_start(&label(sub, "da-status"), false, false, 0);
    row.pack_start(&txt, true, true, 0);
    let chev = gtk::Image::from_icon_name(Some("go-next-symbolic"), gtk::IconSize::Menu);
    chev.style_context().add_class("da-chevron");
    row.pack_end(&chev, false, false, 0);
    b.add(&row);
    b.connect_clicked(move |_| cb());
    b.upcast()
}

// ------------------------------------------------------------------ the page
/// The Default Apps page of Settings.
pub struct Page {
    win: gtk::Window,
    widget: gtk::Box,
    pickers: RefCell<Vec<Weak<Picker>>>,
    page: RefCell<Option<&'static str>>, // None for the main list, "files" or "links"
    exts: RefCell<Option<HashMap<String, Vec<String>>>>,
    types: RefCell<Option<BTreeSet<String>>>,
    back: gtk::Button,
    title: gtk::Label,
    stack: gtk::Stack,
    main_page: gtk::Box,
    search: gtk::SearchEntry,
    types_list: gtk::Box,
    types_scroll: gtk::ScrolledWindow,
    monitor: RefCell<Option<gio::AppInfoMonitor>>,
}

/// (sort key, title, sub, type, search words)
type TypeRow = (String, String, String, String, String);

impl Page {
    pub fn new(win: gtk::Window) -> Rc<dyn crate::Page> {
        ui::add_css(CSS);
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 12);
        ui::margins(&outer, 18, 22);
        let (head, back, title) = ui::head("Back to Default Apps", "Default Apps", "da-back", "da-page-title");
        outer.pack_start(&head, false, false, 0);
        let stack = gtk::Stack::new();
        stack.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
        stack.set_transition_duration(180);
        let page = Rc::new(Page {
            win,
            widget: outer.clone(),
            pickers: RefCell::default(),
            page: RefCell::new(None),
            exts: RefCell::default(),
            types: RefCell::default(),
            back,
            title,
            stack,
            main_page: gtk::Box::new(gtk::Orientation::Vertical, 12),
            search: gtk::SearchEntry::new(),
            types_list: gtk::Box::new(gtk::Orientation::Vertical, 8),
            types_scroll: gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE),
            monitor: RefCell::default(),
        });
        let me = Rc::downgrade(&page);
        page.back.connect_clicked(move |_| {
            if let Some(me) = me.upgrade() {
                me.show_main();
            }
        });
        let sc = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        sc.set_hscrollbar_policy(gtk::PolicyType::Never);
        sc.add(&page.main_page);
        page.stack.add_named(&sc, "main");

        let tp = gtk::Box::new(gtk::Orientation::Vertical, 10);
        let me = Rc::downgrade(&page);
        page.search.connect_search_changed(move |_| {
            if let Some(me) = me.upgrade() {
                me.fill_types();
            }
        });
        tp.pack_start(&page.search, false, false, 0);
        page.types_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
        page.types_scroll.add(&page.types_list);
        tp.pack_start(&page.types_scroll, true, true, 0);
        page.stack.add_named(&tp, "types");
        outer.pack_start(&page.stack, true, true, 0);

        page.fill_main();
        // Apps installed or removed, or defaults changed by another program: show it.
        let monitor = gio::AppInfoMonitor::get();
        let me = Rc::downgrade(&page);
        monitor.connect_changed(move |_| {
            if let Some(me) = me.upgrade() {
                *me.types.borrow_mut() = None;
                me.update_all();
            }
        });
        *page.monitor.borrow_mut() = Some(monitor);
        page
    }

    fn update_all(&self) {
        let list: Vec<Rc<Picker>> = self.pickers.borrow().iter().filter_map(|p| p.upgrade()).collect();
        for p in list {
            p.update();
        }
    }

    // ------------------------------------------------------------ main list
    fn fill_main(self: &Rc<Self>) {
        for c in self.main_page.children() {
            unsafe { c.destroy() };
        }
        self.main_page.pack_start(&label("Choose the app that opens each kind of file and link.", "da-status"), false, false, 0);
        let mut rows = Vec::new();
        for &(key, name, sub, icon, colour, types, _helper) in CATEGORIES {
            let picker = if key == "terminal" {
                Picker::new(self, Box::new(|| helper_app("TerminalEmulator", &terminals())), Box::new(terminals),
                            Box::new(|a| set_helper("TerminalEmulator", a)), None)
            } else {
                let t = types[0];
                Picker::new(self, Box::new(move || (default_for(t), None)), Box::new(move || apps_for(t)),
                            Box::new(move |a| make_default(a, types, types[0])), Some(t))
            };
            rows.push(picker_row(Some(ui::badge(icon, "application-x-executable-symbolic", colour, 30)), name, Some(sub), &picker));
        }
        self.main_page.pack_start(&group(&rows), false, false, 0);

        self.main_page.pack_start(&label("Related settings", "da-section"), false, false, 0);
        let (a, b) = (Rc::downgrade(self), Rc::downgrade(self));
        self.main_page.pack_start(&group(&[
            nav_row("Choose defaults by file type", "For example .pdf, .docx or .png", "text-x-generic-symbolic", "#8e8e93",
                    move || if let Some(me) = a.upgrade() { me.show_types("files") }),
            nav_row("Choose defaults by link type", "For example mailto: or msteams:", "insert-link-symbolic", "#8e8e93",
                    move || if let Some(me) = b.upgrade() { me.show_types("links") }),
        ]), false, false, 0);
        self.main_page.show_all();
    }

    fn show_main(&self) {
        *self.page.borrow_mut() = None;
        self.title.set_text("Default Apps");
        self.back.hide();
        self.stack.set_visible_child_name("main");
    }

    // ------------------------------------------------------------ by file / link type
    fn show_types(self: &Rc<Self>, which: &'static str) {
        *self.page.borrow_mut() = Some(which);
        let files = which == "files";
        self.title.set_text(if files { "Defaults by file type" } else { "Defaults by link type" });
        self.search.set_placeholder_text(Some(if files { "Search for a file type, e.g. .pdf" } else { "Search for a link type, e.g. mailto" }));
        self.back.show();
        self.search.set_text("");
        self.fill_types();
        self.stack.set_visible_child_name("types");
        self.search.grab_focus();
    }

    fn rows_for(&self, which: &str) -> Vec<TypeRow> {
        if self.exts.borrow().is_none() {
            *self.exts.borrow_mut() = Some(extensions());
        }
        if self.types.borrow().is_none() {
            *self.types.borrow_mut() = Some(known_types());
        }
        let exts = self.exts.borrow();
        let exts = exts.as_ref().unwrap();
        let mut out = Vec::new();
        for t in self.types.borrow().as_ref().unwrap() {
            let link = t.starts_with("x-scheme-handler/");
            if link != (which == "links") {
                continue;
            }
            let desc = gio::content_type_get_description(t).to_string();
            let desc = if desc.is_empty() { t.clone() } else { desc };
            let (title, sub, words) = if link {
                (t.split_once('/').unwrap().1.to_string(), desc.clone(), t.clone())
            } else {
                let ex = exts.get(t).cloned().unwrap_or_default();
                if ex.is_empty() {
                    (desc.clone(), t.clone(), t.clone())
                } else {
                    let mut subp: Vec<String> = ex[1..ex.len().min(4)].to_vec();
                    subp.push(desc.clone());
                    let mut w = ex.clone();
                    w.push(t.clone());
                    (ex[0].clone(), subp.join(", "), w.join(" "))
                }
            };
            out.push((py::casefold(&title).trim_start_matches('.').to_string(), title, sub, t.clone(),
                      py::casefold(&format!("{words} {desc}"))));
        }
        // file types with an extension first, alphabetical, as Windows lists them
        let files = *self.page.borrow() == Some("files");
        out.sort_by(|a, b| ((!a.1.starts_with('.') && files), &a.0).cmp(&((!b.1.starts_with('.') && files), &b.0)));
        out
    }

    fn fill_types(self: &Rc<Self>) {
        let Some(which) = *self.page.borrow() else { return };
        for c in self.types_list.children() {
            unsafe { c.destroy() };
        }
        let q = py::casefold(py::strip(&self.search.text()));
        let mut rows: Vec<TypeRow> = self.rows_for(which).into_iter().filter(|r| q.is_empty() || r.4.contains(&q)).collect();
        if q.starts_with('.') && which == "files" {
            // an extension: put the exact match on top
            rows.sort_by_key(|r| py::casefold(&r.1) != q);
        }
        let mut widgets = Vec::new();
        for (_k, title, sub, t, _w) in rows.iter().take(SHOW_MAX) {
            let (t1, t2, t3) = (t.clone(), t.clone(), t.clone());
            let picker = Picker::new(self, Box::new(move || (default_for(&t1), None)), Box::new(move || apps_for(&t2)),
                                     Box::new(move |a| make_default(a, &[t3.as_str()], &t3)), Some(t));
            widgets.push(picker_row(None, title, Some(sub), &picker));
        }
        if !widgets.is_empty() {
            self.types_list.pack_start(&group(&widgets), false, false, 0);
        } else {
            self.types_list.pack_start(&label(if q.is_empty() { "Nothing found." } else { "No installed app opens that." }, "da-status"), false, false, 0);
        }
        if rows.len() > SHOW_MAX {
            self.types_list.pack_start(&label(&format!("Showing {SHOW_MAX} of {}. Search to find the rest.", rows.len()), "da-status"), false, false, 0);
        }
        self.types_list.show_all();
        self.types_scroll.vadjustment().set_value(0.0);
    }
}

impl crate::Page for Page {
    fn widget(&self) -> gtk::Widget {
        self.widget.clone().upcast()
    }

    fn open(&self, args: &[String]) {
        // needs the Rc for the rows' pickers: found again through a picker's owner
        let me = self.pickers.borrow().iter().find_map(|p| p.upgrade()).and_then(|p| p.owner.upgrade());
        let Some(me) = me else { return };
        if args.iter().any(|a| a == "--types") {
            me.show_types("files");
        } else if args.iter().any(|a| a == "--links") {
            me.show_types("links");
        }
    }

    fn on_key(&self, ev: &gdk::EventKey) -> bool {
        let ctrl = ev.state().contains(gdk::ModifierType::CONTROL_MASK);
        let key = ev.keyval();
        if key == gdk::keys::constants::Escape && self.page.borrow().is_some() {
            self.show_main();
            return true;
        }
        if key == gdk::keys::constants::f && ctrl && self.page.borrow().is_some() {
            self.search.grab_focus();
            return true;
        }
        false
    }
}
