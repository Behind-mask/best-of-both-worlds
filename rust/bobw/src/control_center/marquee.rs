//! One line of text that slides sideways in a loop when it is too long to fit.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use glib::{ControlFlow, Propagation, SourceId};
use gtk::prelude::*;

const GAP: f64 = 36.0; // pixels
const SPEED: f64 = 28.0; // pixels per second
const REST: f64 = 1.8; // seconds

pub struct Marquee {
    pub area: gtk::DrawingArea,
    center: bool,
    text: RefCell<String>,
    timer: RefCell<Option<SourceId>>,
    start: Cell<i64>,
}

impl Marquee {
    pub fn new(text: &str, center: bool) -> Rc<Marquee> {
        let area = gtk::DrawingArea::new();
        area.set_hexpand(true);
        let m = Rc::new(Marquee {
            area: area.clone(),
            center,
            text: RefCell::new(text.to_string()),
            timer: RefCell::new(None),
            start: Cell::new(0),
        });
        let w = Rc::downgrade(&m);
        area.connect_draw(move |_, cr| {
            if let Some(m) = w.upgrade() {
                m.on_draw(cr);
            }
            Propagation::Proceed
        });
        let w = Rc::downgrade(&m);
        area.connect_map(move |_| {
            if let Some(m) = w.upgrade() {
                m.restart();
            }
        });
        let w = Rc::downgrade(&m);
        area.connect_unmap(move |_| {
            if let Some(m) = w.upgrade() {
                m.stop();
            }
        });
        let w = Rc::downgrade(&m);
        area.connect_destroy(move |_| {
            if let Some(m) = w.upgrade() {
                m.stop();
            }
        });
        let w = Rc::downgrade(&m);
        area.connect_size_allocate(move |_, _| {
            let w = w.clone();
            glib::idle_add_local_once(move || {
                if let Some(m) = w.upgrade() {
                    m.check();
                }
            });
        });
        let w = Rc::downgrade(&m);
        area.connect_style_updated(move |_| {
            if let Some(m) = w.upgrade() {
                m.fit_height();
            }
        });
        m.fit_height();
        m
    }

    fn layout(&self) -> pango::Layout {
        self.area.create_pango_layout(Some(&self.text.borrow()))
    }

    fn fit_height(&self) {
        self.area.set_size_request(40, self.layout().pixel_size().1);
    }

    pub fn set_text(self: &Rc<Self>, text: &str) {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if text != *self.text.borrow() {
            *self.text.borrow_mut() = text;
            self.fit_height();
            self.restart();
        }
    }

    fn too_long(&self) -> bool {
        let w = self.area.allocated_width();
        self.layout().pixel_size().0 > w && w > 1
    }

    fn restart(self: &Rc<Self>) {
        self.start.set(glib::monotonic_time());
        self.check();
        self.area.queue_draw();
    }

    fn check(self: &Rc<Self>) {
        if self.area.is_mapped() && self.too_long() {
            if self.timer.borrow().is_none() {
                // only animate while there is something to slide
                self.start.set(glib::monotonic_time());
                let area = self.area.clone();
                *self.timer.borrow_mut() = Some(glib::timeout_add_local(Duration::from_millis(40), move || {
                    area.queue_draw();
                    ControlFlow::Continue
                }));
            }
        } else {
            self.stop();
        }
    }

    fn stop(&self) {
        if let Some(t) = self.timer.borrow_mut().take() {
            t.remove();
        }
    }

    fn offset(&self, text_width: f64) -> f64 {
        let lp = text_width + GAP;
        let t = ((glib::monotonic_time() - self.start.get()) as f64 / 1e6) % (REST + lp / SPEED);
        (t - REST).max(0.0) * SPEED
    }

    fn on_draw(&self, cr: &gtk::cairo::Context) {
        let lay = self.layout();
        let tw = lay.pixel_size().0;
        let (w, h) = (self.area.allocated_width(), self.area.allocated_height());
        let ctx = self.area.style_context();
        let color = ctx.color(ctx.state());
        cr.rectangle(0.0, 0.0, w as f64, h as f64);
        cr.clip();
        cr.set_source_rgba(color.red(), color.green(), color.blue(), color.alpha());
        if tw <= w {
            cr.move_to(if self.center { (w - tw) as f64 / 2.0 } else { 0.0 }, 0.0);
            pangocairo::functions::show_layout(cr, &lay);
            return;
        }
        let x = -self.offset(tw as f64);
        for at in [x, x + tw as f64 + GAP] {
            // the second copy closes the loop
            cr.move_to(at, 0.0);
            pangocairo::functions::show_layout(cr, &lay);
        }
    }
}

impl Drop for Marquee {
    fn drop(&mut self) {
        self.stop();
    }
}
