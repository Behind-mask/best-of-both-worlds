//! The emoji grid: one drawing that paints only what shows (a button for each of 1,900
//! emojis would be slow to open).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gtk::prelude::*;
use gtk::{cairo, gdk};

use crate::emoji::Emoji;

pub const COLS: usize = 8;
const CELL: i32 = 38;
const TITLE: i32 = 28;

struct Section {
    title: String,
    items: Vec<&'static Emoji>,
    /// where the title and the first row are
    y: i32,
    /// number of its first emoji, counting from the top of the grid
    first: usize,
}

pub struct Grid {
    pub scroll: gtk::ScrolledWindow,
    area: gtk::DrawingArea,
    sections: RefCell<Vec<Section>>,
    selected: Cell<Option<usize>>,
    pictures: RefCell<HashMap<&'static str, cairo::ImageSurface>>,
    click: RefCell<Option<gtk::GestureMultiPress>>,
}

impl Grid {
    pub fn new(pick: impl Fn(&'static Emoji) + 'static) -> Rc<Grid> {
        let area = gtk::DrawingArea::new();
        area.add_events(gdk::EventMask::POINTER_MOTION_MASK | gdk::EventMask::LEAVE_NOTIFY_MASK
            | gdk::EventMask::BUTTON_PRESS_MASK | gdk::EventMask::BUTTON_RELEASE_MASK);
        area.set_has_tooltip(true);
        let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
        scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
        scroll.add(&area);
        let g = Rc::new(Grid {
            scroll,
            area: area.clone(),
            sections: RefCell::default(),
            selected: Cell::new(None),
            pictures: RefCell::default(),
            click: RefCell::default(),
        });
        let me = g.clone();
        area.connect_draw(move |_, cr| {
            me.draw(cr);
            glib::Propagation::Stop
        });
        let me = g.clone();
        area.connect_motion_notify_event(move |_, e| {
            let (x, y) = e.position();
            if let Some(i) = me.at(x, y) {
                me.select(Some(i));
            }
            glib::Propagation::Proceed
        });
        let me = g.clone();
        area.connect_query_tooltip(move |_, x, y, _, tip| {
            let name = me.at(x as f64, y as f64).and_then(|i| me.get(i)).map(|e| e.name);
            tip.set_text(name);
            name.is_some()
        });
        // a gesture, so that a finger that starts scrolling doesn't pick anything
        let click = gtk::GestureMultiPress::new(&area);
        let me = g.clone();
        click.connect_released(move |_, _, x, y| {
            if let Some(e) = me.at(x, y).and_then(|i| me.get(i)) {
                pick(e);
            }
        });
        g.click.replace(Some(click));
        g
    }

    pub fn fill(&self, list: Vec<(String, Vec<&'static Emoji>)>) {
        let (mut y, mut first) = (0, 0);
        let mut out = Vec::new();
        for (title, items) in list {
            if items.is_empty() {
                continue;
            }
            let n = items.len();
            out.push(Section { title, items, y, first });
            y += TITLE + n.div_ceil(COLS) as i32 * CELL;
            first += n;
        }
        self.sections.replace(out);
        self.area.set_size_request(COLS as i32 * CELL, y + 4);
        self.selected.set(None);
        self.scroll.vadjustment().set_value(0.0);
        self.area.queue_draw();
    }

    pub fn is_empty(&self) -> bool {
        self.sections.borrow().is_empty()
    }

    pub fn show_section(&self, title: &str) {
        let y = self.sections.borrow().iter().find(|s| s.title == title).map(|s| s.y);
        if let Some(y) = y {
            self.scroll.vadjustment().set_value(y as f64);
        }
    }

    /// The category at the top of what shows.
    pub fn section_in_view(&self) -> Option<String> {
        let y = self.scroll.vadjustment().value() as i32;
        self.sections.borrow().iter().rev().find(|s| s.y <= y + TITLE).map(|s| s.title.clone())
    }

    fn get(&self, i: usize) -> Option<&'static Emoji> {
        let s = self.sections.borrow();
        let s = s.iter().rev().find(|s| s.first <= i)?;
        s.items.get(i - s.first).copied()
    }

    pub fn chosen(&self) -> Option<&'static Emoji> {
        self.selected.get().and_then(|i| self.get(i))
    }

    fn at(&self, x: f64, y: f64) -> Option<usize> {
        let (x, y) = (x as i32, y as i32);
        let s = self.sections.borrow();
        let s = s.iter().rev().find(|s| s.y <= y)?;
        let (row, col) = ((y - s.y - TITLE).div_euclid(CELL), x.div_euclid(CELL));
        if row < 0 || !(0..COLS as i32).contains(&col) {
            return None;
        }
        let i = row as usize * COLS + col as usize;
        (i < s.items.len()).then_some(s.first + i)
    }

    /// Top left corner of an emoji's cell.
    fn place(&self, i: usize) -> Option<(i32, i32)> {
        let s = self.sections.borrow();
        let s = s.iter().rev().find(|s| s.first <= i)?;
        let n = i - s.first;
        Some(((n % COLS) as i32 * CELL, s.y + TITLE + (n / COLS) as i32 * CELL))
    }

    pub fn select(&self, i: Option<usize>) {
        if self.selected.replace(i) != i {
            self.area.queue_draw();
        }
    }

    /// Arrow keys: move the selection and keep it in view.
    pub fn step(&self, dx: i32, dy: i32) {
        let total: usize = self.sections.borrow().iter().map(|s| s.items.len()).sum();
        if total == 0 {
            return;
        }
        let next = match self.selected.get() {
            None => 0,
            Some(i) if dy == 0 => (i as i32 + dx).clamp(0, total as i32 - 1) as usize,
            Some(i) => self.below(i, dy).unwrap_or(i),
        };
        self.select(Some(next));
        if let Some((_, y)) = self.place(next) {
            let adj = self.scroll.vadjustment();
            adj.clamp_page((y - TITLE) as f64, (y + CELL) as f64);
        }
    }

    /// The emoji a row up or down, also across a category title.
    fn below(&self, i: usize, dy: i32) -> Option<usize> {
        let s = self.sections.borrow();
        let k = s.iter().rposition(|s| s.first <= i)?;
        let (n, len) = (i - s[k].first, s[k].items.len());
        let (row, col) = ((n / COLS) as i32 + dy, n % COLS);
        let last = |s: &Section| (s.items.len() - 1) / COLS;
        if row < 0 {
            let up = s.get(k.checked_sub(1)?)?;
            return Some(up.first + (last(up) * COLS + col).min(up.items.len() - 1));
        }
        if row as usize > last(&s[k]) {
            let down = s.get(k + 1)?;
            return Some(down.first + col.min(down.items.len() - 1));
        }
        Some(s[k].first + (row as usize * COLS + col).min(len - 1))
    }

    fn draw(&self, cr: &cairo::Context) {
        let Some((_, top, _, bottom)) = cr.clip_extents().ok() else { return };
        let dark = bobw::theme::is_dark();
        let ink = if dark { 1.0 } else { 0.0 };
        let layout = self.area.create_pango_layout(None);
        let sections = self.sections.borrow();
        for s in sections.iter() {
            if s.y as f64 > bottom {
                break;
            }
            layout.set_font_description(Some(&pango::FontDescription::from_string("Bold 8")));
            layout.set_text(&s.title);
            cr.set_source_rgba(ink, ink, ink, 0.5);
            cr.move_to(5.0, (s.y + 8) as f64);
            pangocairo::functions::show_layout(cr, &layout);
            for (n, e) in s.items.iter().enumerate() {
                let x = ((n % COLS) as i32 * CELL) as f64;
                let y = (s.y + TITLE + (n / COLS) as i32 * CELL) as f64;
                if y + (CELL as f64) < top || y > bottom {
                    continue;
                }
                if self.selected.get() == Some(s.first + n) {
                    let (r, c) = (7.0, CELL as f64);
                    let pi = std::f64::consts::PI;
                    cr.new_sub_path();
                    cr.arc(x + c - r - 1.0, y + r + 1.0, r, -pi / 2.0, 0.0);
                    cr.arc(x + c - r - 1.0, y + c - r - 1.0, r, 0.0, pi / 2.0);
                    cr.arc(x + r + 1.0, y + c - r - 1.0, r, pi / 2.0, pi);
                    cr.arc(x + r + 1.0, y + r + 1.0, r, pi, pi * 1.5);
                    cr.close_path();
                    cr.set_source_rgba(ink, ink, ink, 0.13);
                    let _ = cr.fill();
                }
                self.paint(cr, &layout, e.text, x, y);
            }
        }
    }

    /// Emoji pictures are slow to draw from the font: draw each once and keep it.
    fn paint(&self, cr: &cairo::Context, layout: &pango::Layout, e: &'static str, x: f64, y: f64) {
        let mut pics = self.pictures.borrow_mut();
        if !pics.contains_key(e) {
            let scale = self.area.scale_factor();
            let Ok(pic) = cairo::ImageSurface::create(cairo::Format::ARgb32, CELL * scale, CELL * scale) else { return };
            pic.set_device_scale(scale as f64, scale as f64);
            if let Ok(c) = cairo::Context::new(&pic) {
                layout.set_font_description(Some(&crate::emoji::font(17)));
                layout.set_text(e);
                let (w, h) = layout.pixel_size();
                let ink = if bobw::theme::is_dark() { 1.0 } else { 0.1 };
                c.set_source_rgb(ink, ink, ink); // the few that have no colours of their own
                c.move_to(((CELL - w) / 2) as f64, ((CELL - h) / 2) as f64);
                pangocairo::functions::show_layout(&c, layout);
            }
            pics.insert(e, pic);
        }
        if let Some(p) = pics.get(e) {
            if cr.set_source_surface(p, x, y).is_ok() {
                let _ = cr.paint();
            }
        }
    }

    /// Light or dark mode or the text size changed: draw everything again.
    pub fn restyle(&self) {
        self.pictures.borrow_mut().clear();
        self.area.queue_draw();
    }
}
