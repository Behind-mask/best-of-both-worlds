//! Which widgets are on the desktop.

use std::rc::Rc;

use gtk::prelude::*;

use super::{app, label, margins, Kind, WIDGETS};

pub struct Chooser {
    pub win: gtk::Window,
    switches: Vec<(Kind, gtk::Switch)>,
}

impl Chooser {
    pub fn new() -> Rc<Chooser> {
        let a = app();
        let win = gtk::Window::new(gtk::WindowType::Toplevel);
        win.set_title("Widgets");
        win.style_context().add_class("dw");
        a.adopt(&win);
        win.set_icon_name(Some("preferences-desktop"));
        win.set_position(gtk::WindowPosition::Center);
        win.set_default_size(380, -1);
        win.set_resizable(false);
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 12);
        margins(&bx, 18);
        win.add(&bx);
        let h = label("", Some(0.0), &[]);
        h.set_markup("<span size=\"large\" weight=\"bold\">Desktop Widgets</span>\n\
                      <span size=\"small\">Drag a widget to move it. Right-click it for more.</span>");
        bx.pack_start(&h, false, false, 0);
        let mut switches = Vec::new();
        for kind in WIDGETS {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            let l = label("", Some(0.0), &[]);
            l.set_markup(&format!("<b>{}</b>\n<span size=\"small\">{}</span>", kind.label(), match kind {
                Kind::System => "Storage, memory, CPU and network speed",
                Kind::Calendar => "Today, your next meetings and the month",
            }));
            row.pack_start(&l, true, true, 0);
            let sw = gtk::Switch::new();
            sw.set_valign(gtk::Align::Center);
            sw.set_active(a.shown(kind));
            sw.connect_active_notify(move |s| app().set_shown(kind, s.is_active()));
            row.pack_end(&sw, false, false, 0);
            bx.pack_start(&row, false, false, 0);
            switches.push((kind, sw));
        }
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let reset = gtk::Button::with_label("Put Back in the Corner");
        reset.connect_clicked(|_| reset_spots());
        b.pack_start(&reset, false, false, 0);
        let scan = gtk::Button::with_label("Storage Scan…");
        scan.connect_clicked(|_| app().storage_scan());
        b.pack_end(&scan, false, false, 0);
        bx.pack_start(&b, false, false, 0);
        win.show_all();
        Rc::new(Chooser { win, switches })
    }

    pub fn sync(&self) {
        let a = app();
        for (kind, sw) in &self.switches {
            if sw.is_active() != a.shown(*kind) {
                sw.set_active(a.shown(*kind));
            }
        }
    }
}

fn reset_spots() {
    let a = app();
    {
        let mut conf = a.conf.borrow_mut();
        if let Some(ws) = conf["widgets"].as_object_mut() {
            for (_, w) in ws.iter_mut() {
                if let Some(w) = w.as_object_mut() {
                    w.remove("x");
                    w.remove("y");
                    w.remove("at");
                }
            }
        }
    }
    a.save_conf();
    let cards: Vec<_> = a.windows.borrow().iter().map(|(_, c)| c.clone()).collect();
    for c in cards {
        c.place();
    }
}
