//! The storage scan window: how full the disk is, and the biggest folders in your home, in
//! the hidden app-data folders and of the system.

use std::cell::RefCell;
use std::process::Command;
use std::rc::Rc;

use gtk::cairo;
use gtk::prelude::*;

use super::system::disk_usage;
use super::{app, bg, human, margins, open_uri, rgba, rounded, BLUE, ORANGE, PURPLE};

struct Scan {
    bar: gtk::DrawingArea,
    legend: gtk::Label,
    status: gtk::Label,
    spinner: gtk::Spinner,
    list: gtk::ListBox,
    /// (name, bytes, colour) of the bar's parts
    parts: RefCell<Vec<(String, f64, &'static str)>>,
    total: f64,
    /// the folder of each row of the list (None: a heading)
    paths: RefCell<Vec<Option<String>>>,
}

struct Found {
    items: Vec<(String, u64)>,
    detail: Vec<(String, u64)>,
    system: Vec<(String, u64)>,
    trash: u64,
    cache: u64,
    home: String,
}

fn du(path: &str) -> u64 {
    Command::new("du")
        .args(["-xsb", path])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).split_whitespace().next().and_then(|n| n.parse().ok()))
        .unwrap_or(0)
}

fn do_scan() -> std::io::Result<Found> {
    let home = crate::paths::home().to_string_lossy().into_owned();
    let mut items = Vec::new();
    for e in std::fs::read_dir(&home)? {
        let e = e?;
        let ft = e.file_type()?;
        if ft.is_symlink() {
            continue;
        }
        let p = e.path().to_string_lossy().into_owned();
        let size = if ft.is_dir() { du(&p) } else { e.metadata()?.len() };
        if size > 1_000_000 {
            items.push((p, size));
        }
    }
    // the biggest folders inside the hidden ones say more than ".config 3.6 GB"
    let mut detail = Vec::new();
    for hidden in [".cache", ".config", ".local/share", ".var/app"] {
        let base = format!("{home}/{hidden}");
        if std::path::Path::new(&base).is_dir() {
            for e in std::fs::read_dir(&base)? {
                let e = e?;
                if e.file_type()?.is_dir() {
                    let p = e.path().to_string_lossy().into_owned();
                    let s = du(&p);
                    if s > 100_000_000 {
                        detail.push((p, s));
                    }
                }
            }
        }
    }
    let mut system: Vec<(String, u64)> = ["/usr", "/var/lib/flatpak", "/var/cache/apt", "/opt", "/snap"]
        .iter()
        .filter(|p| std::path::Path::new(p).is_dir())
        .map(|p| (p.to_string(), du(p)))
        .collect();
    let trash = du(&format!("{home}/.local/share/Trash"));
    let cache = du(&format!("{home}/.cache"));
    items.sort_by_key(|x| std::cmp::Reverse(x.1));
    detail.sort_by_key(|x| std::cmp::Reverse(x.1));
    detail.truncate(10);
    system.sort_by_key(|x| std::cmp::Reverse(x.1));
    Ok(Found { items, detail, system, trash, cache, home })
}

pub struct StorageScan;

impl StorageScan {
    pub fn open() -> gtk::Window {
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title("Storage");
        win.style_context().add_class("dw");
        app().adopt(&win);
        win.set_default_size(560, 620);
        win.set_position(gtk::WindowPosition::Center);
        win.set_icon_name(Some("drive-harddisk"));
        let outer = gtk::Box::new(gtk::Orientation::Vertical, 10);
        margins(&outer, 18);
        win.add(&outer);

        let (total, used, free) = disk_usage("/");
        let h = super::label("", Some(0.0), &[]);
        h.set_markup("<span size=\"x-large\" weight=\"bold\">This Computer</span>");
        outer.pack_start(&h, false, false, 0);
        let sub = super::label("", Some(0.0), &[]);
        sub.set_markup(&format!("<b>{}</b> used of {} · <b>{}</b> available",
            human(used, false), human(total, false), human(free, false)));
        outer.pack_start(&sub, false, false, 0);
        let bar = gtk::DrawingArea::new();
        bar.set_size_request(-1, 22);
        outer.pack_start(&bar, false, false, 0);
        let legend = super::label("", Some(0.0), &[]);
        legend.set_line_wrap(true);
        outer.pack_start(&legend, false, false, 0);

        let status = super::label("", Some(0.0), &[]);
        let spinner = gtk::Spinner::new();
        let st = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        st.pack_start(&spinner, false, false, 0);
        st.pack_start(&status, false, false, 0);
        outer.pack_start(&st, false, false, 0);

        let sw = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        sw.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        sw.add(&list);
        outer.pack_start(&sw, true, true, 0);

        let btns = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let again = gtk::Button::with_label("Scan Again");
        btns.pack_end(&again, false, false, 0);
        outer.pack_start(&btns, false, false, 0);

        let me = Rc::new(Scan {
            bar: bar.clone(),
            legend,
            status,
            spinner,
            list: list.clone(),
            parts: RefCell::new(vec![("Used".into(), used, BLUE)]),
            total,
            paths: RefCell::default(),
        });
        let w = Rc::downgrade(&me);
        bar.connect_draw(move |b, cr| {
            if let Some(me) = w.upgrade() {
                me.draw_bar(b, cr);
            }
            glib::Propagation::Proceed
        });
        let w = Rc::downgrade(&me);
        list.connect_row_activated(move |_, row| {
            let Some(me) = w.upgrade() else { return };
            let path = me.paths.borrow().get(row.index() as usize).cloned().flatten();
            if let Some(p) = path {
                if let Ok(uri) = glib::filename_to_uri(&p, None) {
                    open_uri(&uri);
                }
            }
        });
        let w = Rc::downgrade(&me);
        again.connect_clicked(move |_| {
            if let Some(me) = w.upgrade() {
                me.scan();
            }
        });
        win.show_all();
        me.scan();
        // kept for as long as the window
        unsafe { win.set_data("bobw-scan", me) };
        win
    }
}

impl Scan {
    fn draw_bar(&self, b: &gtk::DrawingArea, cr: &cairo::Context) {
        let (w, h) = (b.allocated_width() as f64, b.allocated_height() as f64);
        rounded(cr, 0.0, 0.0, w, h, 6.0);
        let _ = cr.save();
        cr.clip();
        cr.set_source_rgba(0.5, 0.5, 0.5, 0.18);
        let _ = cr.paint();
        let mut x = 0.0;
        for (_, size, color) in self.parts.borrow().iter() {
            let (r, g, bl) = rgba(color);
            let ww = if self.total > 0.0 { w * size / self.total } else { 0.0 };
            cr.rectangle(x, 0.0, ww, h);
            cr.set_source_rgba(r, g, bl, 1.0);
            let _ = cr.fill();
            x += ww;
        }
        let _ = cr.restore();
    }

    fn scan(self: &Rc<Self>) {
        self.spinner.start();
        self.status.set_text("Scanning your storage…");
        for row in self.list.children() {
            self.list.remove(&row);
        }
        self.paths.borrow_mut().clear();
        let w = Rc::downgrade(self);
        bg(do_scan, move |r| {
            if let Some(me) = w.upgrade() {
                me.show_result(r);
            }
        });
    }

    fn show_result(&self, r: std::io::Result<Found>) {
        self.spinner.stop();
        let r = match r {
            Ok(r) => r,
            Err(e) => {
                eprintln!("desktop-widgets: {e}");
                self.status.set_text("The scan failed.");
                return;
            }
        };
        let home_total: u64 = r.items.iter().map(|x| x.1).sum();
        let sys_total: u64 = r.system.iter().map(|x| x.1).sum();
        let used = disk_usage("/").1;
        let other = (used - home_total as f64 - sys_total as f64).max(0.0);
        *self.parts.borrow_mut() = vec![
            ("Your files".into(), home_total as f64, BLUE),
            ("Apps &amp; system".into(), sys_total as f64, PURPLE),
            ("Other".into(), other, ORANGE),
        ];
        self.bar.queue_draw();
        let legend: Vec<String> = self.parts.borrow().iter()
            .map(|(n, s, c)| format!("<span foreground=\"{c}\">●</span> {n} {}", human(*s, false)))
            .collect();
        self.legend.set_markup(&legend.join("   "));
        self.status.set_markup(&format!("Done. Cache <b>{}</b> · Trash <b>{}</b> (safe to clear)",
            human(r.cache as f64, false), human(r.trash as f64, false)));
        let biggest = r.items.iter().chain(&r.detail).chain(&r.system).map(|x| x.1).max().unwrap_or(1).max(1) as f64;

        let section = |title: &str| {
            let row = gtk::ListBoxRow::new();
            row.set_activatable(false);
            row.set_selectable(false);
            let l = super::label("", Some(0.0), &[]);
            l.set_markup(&format!("<b>{title}</b>"));
            l.set_margin_top(10);
            row.add(&l);
            self.list.add(&row);
            self.paths.borrow_mut().push(None);
        };
        let item = |path: &str, size: u64| {
            let row = gtk::ListBoxRow::new();
            let bx = gtk::Box::new(gtk::Orientation::Vertical, 3);
            bx.set_margin_top(4);
            bx.set_margin_bottom(4);
            let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let name = path.replacen(&r.home, "~", 1);
            let n = super::label(&name, Some(0.0), &[]);
            n.set_ellipsize(pango::EllipsizeMode::Middle);
            top.pack_start(&n, true, true, 0);
            top.pack_end(&gtk::Label::new(Some(&human(size as f64, false))), false, false, 0);
            bx.pack_start(&top, false, false, 0);
            let bar = gtk::LevelBar::for_interval(0.0, 1.0);
            bar.set_value(size as f64 / biggest);
            bar.set_size_request(-1, 5);
            bx.pack_start(&bar, false, false, 0);
            row.add(&bx);
            row.set_tooltip_text(Some("Open in Files"));
            self.list.add(&row);
            self.paths.borrow_mut().push(Some(path.to_string()));
        };
        section("Home folder");
        for (p, s) in r.items.iter().take(14) {
            item(p, *s);
        }
        section("Biggest app data and caches");
        for (p, s) in &r.detail {
            item(p, *s);
        }
        section("System");
        for (p, s) in &r.system {
            item(p, *s);
        }
        self.list.show_all();
    }
}
