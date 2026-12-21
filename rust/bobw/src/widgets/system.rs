//! The System widget: Storage, Memory and CPU rings, the network's speed with a graph of the
//! last minute, the network's name and the uptime. Read from /proc, as psutil did.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::cairo;
use gtk::prelude::*;

use super::card::Card;
use super::{app, dark_mode, human, label, rgba, BLUE, GREEN, ORANGE, PINK};

// ---------------------------------------------------------------- what psutil read

/// Busy and total CPU time (psutil's cpu_percent: idle and iowait are not busy; guest time
/// is already in user and nice).
fn cpu_times() -> Option<(f64, f64)> {
    let text = std::fs::read_to_string("/proc/stat").ok()?;
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<f64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    let get = |i: usize| v.get(i).copied().unwrap_or(0.0);
    let total = v.iter().sum::<f64>() - get(8) - get(9);
    let idle = get(3) + get(4);
    Some((total - idle, total))
}

/// (total, available) memory in bytes.
fn memory() -> (f64, f64) {
    let text = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let get = |k: &str| -> Option<f64> {
        text.lines()
            .find(|l| l.starts_with(k) && l[k.len()..].starts_with(':'))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|n| n.parse::<f64>().ok())
            .map(|n| n * 1024.0)
    };
    let total = get("MemTotal").unwrap_or(0.0);
    let avail = get("MemAvailable").unwrap_or_else(|| {
        get("MemFree").unwrap_or(0.0) + get("Buffers").unwrap_or(0.0) + get("Cached").unwrap_or(0.0)
    });
    (total, avail)
}

/// (total, used, free for you) bytes of a file system, as psutil.disk_usage.
pub(crate) fn disk_usage(path: &str) -> (f64, f64, f64) {
    let c = std::ffi::CString::new(path).unwrap();
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return (0.0, 0.0, 0.0);
    }
    let f = st.f_frsize as f64;
    (st.f_blocks as f64 * f, (st.f_blocks - st.f_bfree) as f64 * f, st.f_bavail as f64 * f)
}

/// Bytes received and sent over every interface (psutil.net_io_counters()).
fn net_io() -> (u64, u64) {
    let text = std::fs::read_to_string("/proc/net/dev").unwrap_or_default();
    let (mut rx, mut tx) = (0u64, 0u64);
    for line in text.lines().skip(2) {
        let Some((_, rest)) = line.split_once(':') else { continue };
        let v: Vec<u64> = rest.split_whitespace().filter_map(|x| x.parse().ok()).collect();
        if v.len() >= 9 {
            rx += v[0];
            tx += v[8];
        }
    }
    (rx, tx)
}

fn boot_time() -> f64 {
    std::fs::read_to_string("/proc/stat")
        .ok()
        .and_then(|t| t.lines().find(|l| l.starts_with("btime ")).and_then(|l| l[6..].trim().parse().ok()))
        .unwrap_or(0.0)
}

fn cpu_count() -> i64 {
    unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) as i64 }
}

/// Python's round(x, 1).
fn round1(x: f64) -> f64 {
    format!("{x:.1}").parse().unwrap_or(x)
}

// ---------------------------------------------------------------- the ring and the graph

struct Ring {
    area: gtk::DrawingArea,
    color: &'static str,
    value: Cell<f64>,
    text: RefCell<String>,
}

impl Ring {
    fn new(color: &'static str) -> Rc<Ring> {
        let area = gtk::DrawingArea::new();
        area.set_size_request(74, 74);
        let me = Rc::new(Ring { area: area.clone(), color, value: Cell::new(0.0), text: RefCell::default() });
        let w = Rc::downgrade(&me);
        area.connect_draw(move |a, cr| {
            if let Some(me) = w.upgrade() {
                me.draw(a, cr);
            }
            glib::Propagation::Proceed
        });
        me
    }

    fn set(&self, value: f64, text: &str) {
        let value = value.clamp(0.0, 1.0);
        if *self.text.borrow() == text && (value - self.value.get()).abs() < 0.002 {
            return; // nothing to see: skip the repaint
        }
        self.value.set(value);
        self.text.replace(text.to_string());
        self.area.queue_draw();
    }

    fn draw(&self, a: &gtk::DrawingArea, cr: &cairo::Context) {
        let (aw, ah) = (a.allocated_width() as f64, a.allocated_height() as f64);
        let s = aw.min(ah);
        let (cx, cy) = (aw / 2.0, ah / 2.0);
        let lw = 7.5;
        let r = s / 2.0 - lw / 2.0 - 1.0;
        let dark = dark_mode();
        cr.set_line_width(lw);
        cr.set_line_cap(cairo::LineCap::Round);
        let (red, green, blue) = rgba(self.color);
        cr.set_source_rgba(red, green, blue, 0.22);
        cr.arc(cx, cy, r, 0.0, 6.2832);
        let _ = cr.stroke();
        let value = self.value.get();
        if value > 0.005 {
            let start = -1.5708;
            let end = start + 6.2832 * value;
            let g = cairo::LinearGradient::new(cx - r, cy - r, cx + r, cy + r);
            g.add_color_stop_rgba(0.0, (red + 0.25).min(1.0), (green + 0.25).min(1.0), (blue + 0.25).min(1.0), 1.0);
            g.add_color_stop_rgba(1.0, red, green, blue, 1.0);
            let _ = cr.set_source(&g);
            cr.arc(cx, cy, r, start, end);
            let _ = cr.stroke();
        }
        let layout = a.create_pango_layout(Some(&self.text.borrow()));
        let mut font = pango::FontDescription::from_string("Sans Bold");
        font.set_absolute_size(16.0 * pango::SCALE as f64); // px: the same in tablet mode
        layout.set_font_description(Some(&font));
        let (tw, th) = layout.pixel_size();
        cr.move_to(cx - tw as f64 / 2.0, cy - th as f64 / 2.0);
        if dark {
            cr.set_source_rgba(0.96, 0.96, 0.97, 1.0);
        } else {
            cr.set_source_rgba(0.11, 0.11, 0.12, 1.0);
        }
        pangocairo::functions::show_layout(cr, &layout);
    }
}

/// Down and up speed over the last minute.
struct Graph {
    area: gtk::DrawingArea,
    down: RefCell<Vec<f64>>,
    up: RefCell<Vec<f64>>,
}

const N: usize = 60;

impl Graph {
    fn new() -> Rc<Graph> {
        let area = gtk::DrawingArea::new();
        area.set_size_request(-1, 34);
        let me = Rc::new(Graph { area: area.clone(), down: RefCell::new(vec![0.0; N]), up: RefCell::new(vec![0.0; N]) });
        let w = Rc::downgrade(&me);
        area.connect_draw(move |a, cr| {
            if let Some(me) = w.upgrade() {
                me.draw(a, cr);
            }
            glib::Propagation::Proceed
        });
        me
    }

    fn push(&self, d: f64, u: f64) {
        let flat = self.down.borrow().iter().all(|v| *v == 0.0) && self.up.borrow().iter().all(|v| *v == 0.0);
        for (data, v) in [(&self.down, d), (&self.up, u)] {
            let mut data = data.borrow_mut();
            data.remove(0);
            data.push(v);
        }
        if !(flat && d == 0.0 && u == 0.0) {
            // a flat line that stays flat looks the same
            self.area.queue_draw();
        }
    }

    fn clear(&self) {
        self.down.replace(vec![0.0; N]);
        self.up.replace(vec![0.0; N]);
        self.area.queue_draw();
    }

    fn draw(&self, a: &gtk::DrawingArea, cr: &cairo::Context) {
        let (w, h) = (a.allocated_width() as f64, a.allocated_height() as f64);
        let (down, up) = (self.down.borrow(), self.up.borrow());
        let top = down.iter().chain(up.iter()).fold(50_000.0f64, |m, v| m.max(*v));
        let step = w / (N - 1) as f64;
        for (data, color, fill) in [(&*down, BLUE, 0.28), (&*up, PINK, 0.18)] {
            let (r, g, b) = rgba(color);
            cr.move_to(0.0, h);
            for (i, v) in data.iter().enumerate() {
                cr.line_to(i as f64 * step, h - 2.0 - (h - 4.0) * v / top);
            }
            cr.line_to(w, h);
            cr.close_path();
            let grad = cairo::LinearGradient::new(0.0, 0.0, 0.0, h);
            grad.add_color_stop_rgba(0.0, r, g, b, fill);
            grad.add_color_stop_rgba(1.0, r, g, b, 0.02);
            let _ = cr.set_source(&grad);
            let _ = cr.fill();
            for (i, v) in data.iter().enumerate() {
                let (x, y) = (i as f64 * step, h - 2.0 - (h - 4.0) * v / top);
                if i == 0 {
                    cr.move_to(x, y);
                } else {
                    cr.line_to(x, y);
                }
            }
            cr.set_source_rgba(r, g, b, 0.95);
            cr.set_line_width(1.6);
            cr.set_line_join(cairo::LineJoin::Round);
            let _ = cr.stroke();
        }
    }
}

// ---------------------------------------------------------------- the widget

pub struct SystemWidget {
    rings: Vec<(Rc<Ring>, gtk::Label)>, // disk, mem, cpu
    down_l: gtk::Label,
    up_l: gtk::Label,
    iface_l: gtk::Label,
    uptime: gtk::Label,
    graph: Rc<Graph>,
    last_net: Cell<(Instant, (u64, u64))>,
    last_cpu: Cell<Option<(f64, f64)>>,
    tick: Cell<u64>,
    timer: RefCell<Option<glib::SourceId>>,
    bus: RefCell<Option<gio::DBusConnection>>,
}

pub fn build(card: &Rc<Card>) {
    let head = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let t = label("System", Some(0.0), &["title"]);
    head.pack_start(&t, true, true, 0);
    let uptime = label("", Some(1.0), &["small", "dim"]);
    head.pack_end(&uptime, false, false, 0);
    card.body.pack_start(&head, false, false, 0);

    let rings_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    rings_box.set_homogeneous(true);
    rings_box.set_margin_top(8);
    let mut rings = Vec::new();
    for (lbl, color, tip) in [("Storage", BLUE, Some("Click for a storage scan")), ("Memory", GREEN, None), ("CPU", ORANGE, None)] {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 3);
        let ring = Ring::new(color);
        ring.area.set_halign(gtk::Align::Center);
        col.pack_start(&ring.area, false, false, 0);
        let l1 = label(lbl, None, &["ring-label"]);
        let l2 = label("", None, &["tiny", "dim"]);
        col.pack_start(&l1, false, false, 0);
        col.pack_start(&l2, false, false, 0);
        if let Some(tip) = tip {
            let eb = gtk::EventBox::new();
            eb.set_visible_window(false);
            eb.add(&col);
            eb.set_tooltip_text(Some(tip));
            let c = Rc::downgrade(card);
            eb.connect_button_release_event(move |_, e| {
                if e.button() == 1 && c.upgrade().is_some_and(|c| c.clicked()) {
                    app().storage_scan();
                }
                glib::Propagation::Proceed
            });
            rings_box.pack_start(&eb, true, true, 0);
        } else {
            rings_box.pack_start(&col, true, true, 0);
        }
        rings.push((ring, l2));
    }
    card.body.pack_start(&rings_box, false, false, 0);

    let net = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    net.set_margin_top(10);
    let down_l = label("", Some(0.0), &["speed"]);
    let up_l = label("", Some(0.0), &["speed"]);
    for (arrow, color, lbl) in [("↓", BLUE, &down_l), ("↑", PINK, &up_l)] {
        let a = gtk::Label::new(None);
        a.set_markup(&format!("<span foreground=\"{color}\" weight=\"heavy\">{arrow}</span>"));
        net.pack_start(&a, false, false, 0);
        lbl.set_width_chars(9);
        net.pack_start(lbl, false, false, 0);
    }
    let iface_l = label("", Some(1.0), &["small", "dim"]);
    iface_l.set_ellipsize(pango::EllipsizeMode::End);
    net.pack_end(&iface_l, true, true, 0);
    card.body.pack_start(&net, false, false, 0);
    let graph = Graph::new();
    graph.area.set_margin_top(2);
    card.body.pack_start(&graph.area, true, true, 0);

    let me = Rc::new(SystemWidget {
        rings,
        down_l,
        up_l,
        iface_l,
        uptime,
        graph,
        last_net: Cell::new((Instant::now(), net_io())),
        last_cpu: Cell::new(cpu_times()),
        tick: Cell::new(0),
        timer: RefCell::default(),
        bus: RefCell::default(),
    });
    me.update();
    me.start_timer();
    let w = Rc::downgrade(&me);
    *card.on_visibility.borrow_mut() = Some(Box::new(move |shown| {
        if let Some(me) = w.upgrade() {
            me.visibility_changed(shown);
        }
    }));
    *card.menu.borrow_mut() = Some(Box::new(|| {
        vec![
            ("Storage Scan…".to_string(), Rc::new(|| app().storage_scan()) as Rc<dyn Fn()>),
            ("Task Manager…".to_string(), Rc::new(|| {
                let _ = std::process::Command::new("sh")
                    .args(["-c", "exec xfce4-taskmanager 2>/dev/null || exec x-terminal-emulator -e btop"])
                    .spawn();
            })),
        ]
    }));
    let w = Rc::downgrade(&me);
    card.win.connect_destroy(move |_| {
        if let Some(me) = w.upgrade() {
            if let Some(id) = me.timer.take() {
                id.remove();
            }
        }
    });
    *card.inner.borrow_mut() = Some(me);
}

impl SystemWidget {
    fn start_timer(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local(Duration::from_millis(1000), move || match w.upgrade() {
            Some(me) => {
                me.update();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        self.timer.replace(Some(id));
    }

    /// Hidden behind a window: no timer at all. Shown again: start over, all fresh.
    fn visibility_changed(self: &Rc<Self>, shown: bool) {
        if let Some(id) = self.timer.take() {
            id.remove();
        }
        if shown {
            self.graph.clear();
            self.last_net.set((Instant::now(), net_io()));
            self.tick.set(0);
            self.update();
            self.start_timer();
        }
    }

    fn update(&self) {
        let now = Instant::now();
        let io = net_io();
        let (t0, io0) = self.last_net.get();
        let dt = now.duration_since(t0).as_secs_f64().max(0.001);
        let d = io.0.saturating_sub(io0.0) as f64 / dt;
        let u = io.1.saturating_sub(io0.1) as f64 / dt;
        self.last_net.set((now, io));
        self.down_l.set_text(&human(d, true));
        self.up_l.set_text(&human(u, true));
        self.graph.push(d, u);

        let tick = self.tick.get();
        if tick % 2 == 0 {
            let cur = cpu_times();
            let cpu = match (self.last_cpu.get(), cur) {
                (Some((b0, t0)), Some((b1, t1))) if t1 - t0 > 0.0 => round1(((b1 - b0) / (t1 - t0) * 100.0).max(0.0)),
                _ => 0.0,
            };
            self.last_cpu.set(cur);
            self.rings[2].0.set(cpu / 100.0, &format!("{cpu:.0}%"));
            self.rings[2].1.set_text(&format!("{} cores", cpu_count()));
            let (total, avail) = memory();
            let used = total - avail;
            if total > 0.0 {
                self.rings[1].0.set(used / total, &format!("{:.0}%", used / total * 100.0));
            }
            self.rings[1].1.set_text(&format!("{} of {}", human(used, false), human(total, false)));
        }
        if tick % 30 == 0 {
            let (total, used, free) = disk_usage("/");
            if total > 0.0 {
                self.rings[0].0.set(used / total, &format!("{:.0}%", used / total * 100.0));
            }
            self.rings[0].1.set_text(&format!("{} free", human(free, false)));
            self.iface_l.set_text(&self.network_name());
            let up = (super::when::now() - boot_time()) as i64;
            self.uptime.set_text(&if up >= 86400 {
                format!("up {}d {}h", up / 86400, up % 86400 / 3600)
            } else {
                format!("up {}h {}m", up / 3600, up % 3600 / 60)
            });
        }
        self.tick.set(tick + 1);
    }

    /// Asks NetworkManager over D-Bus (no nmcli process).
    fn network_name(&self) -> String {
        const NM: &str = "org.freedesktop.NetworkManager";
        if self.bus.borrow().is_none() {
            *self.bus.borrow_mut() = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok();
        }
        let Some(bus) = self.bus.borrow().clone() else { return "Offline".into() };
        let get = |path: &str, iface: &str, prop: &str| -> Option<glib::Variant> {
            bus.call_sync(Some(NM), path, "org.freedesktop.DBus.Properties", "Get",
                Some(&(iface, prop).to_variant()), Some(glib::VariantTy::new("(v)").unwrap()),
                gio::DBusCallFlags::NONE, 2000, gio::Cancellable::NONE)
                .ok()
                .and_then(|v| v.child_value(0).as_variant())
        };
        let iface = format!("{NM}.Connection.Active");
        let Some(paths) = get("/org/freedesktop/NetworkManager", NM, "ActiveConnections") else { return "Offline".into() };
        for i in 0..paths.n_children() {
            let path = paths.child_value(i);
            let Some(path) = path.str() else { continue };
            if get(path, &iface, "State").and_then(|v| v.get::<u32>()) != Some(2) {
                continue; // 2: activated
            }
            let Some(typ) = get(path, &iface, "Type").and_then(|v| v.get::<String>()) else { return "Offline".into() };
            let id = || get(path, &iface, "Id").and_then(|v| v.get::<String>()).unwrap_or_default();
            if typ == "802-11-wireless" {
                return format!("Wi-Fi · {}", id());
            }
            if typ == "802-3-ethernet" {
                return format!("Ethernet · {}", id());
            }
        }
        "Offline".into()
    }
}
