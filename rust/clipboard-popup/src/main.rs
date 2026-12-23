//! clipboard-popup: Super+V, what you copied and emojis in one panel, as on Windows.
//!   clipboard-popup            show the panel at the pointer (again: hide it)
//!   clipboard-popup --start    only start keeping what is copied (at login)
//!
//! One program does both: it notices copies, keeps the last 50 (10 pictures), and pastes the
//! one you pick into the window you were in. If it isn't running, Super+V starts it.
//! Type to search. Tab switches between Clipboard and Emoji, arrows and Return pick,
//! Delete removes a copied item, Esc closes.

mod clip;
mod emoji;
mod grid;
mod store;
mod x;

use std::cell::{Cell, OnceCell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use glib::translate::ToGlibPtr;
use gtk::gdk::keys::constants as key;
use gtk::prelude::*;
use gtk::{cairo, gdk, gio};

use clip::{Clip, Copied};
use emoji::Emoji;
use grid::Grid;
use store::{Item, Store};

const APP_ID: &str = "local.bobw.Clipboard";
const WIDTH: i32 = 332;
const HEIGHT: i32 = 422;
/// Room around the panel for its shadow (the margin in CSS).
const SHADOW: i32 = 24;
const RECENT: &str = "Recent";

const CSS: &str = "
window.clip-panel { background: transparent; }
.clip-panel .panel { background-color: @p_bg; border: 1px solid @p_edge; border-radius: 12px; color: @p_fg;
  margin: 24px; box-shadow: 0 6px 20px rgba(0,0,0,0.34), 0 0 1px rgba(0,0,0,0.5); }
.clip-panel label { color: @p_fg; font-size: 10pt; font-weight: 400; }
.clip-panel scrolledwindow, .clip-panel viewport, .clip-panel list { background: transparent; border: none; }
.clip-panel scrolledwindow undershoot, .clip-panel scrolledwindow overshoot { background: none; }
.clip-panel separator { background-color: @p_line; min-height: 1px; }
.clip-panel button { background: none; border: none; box-shadow: none; outline: none; text-shadow: none;
  min-height: 0; min-width: 0; padding: 3px 8px; border-radius: 6px; color: @p_dim; }
.clip-panel .tabs { background-color: @p_field; border-radius: 7px; padding: 2px; }
.clip-panel .tabs button { padding: 2px 8px; border-radius: 6px; }
.clip-panel .tabs button:checked { background-color: @p_thumb; box-shadow: 0 1px 2px rgba(0,0,0,0.22); }
.clip-panel .tabs button:checked label { font-weight: 500; }
.clip-panel entry { background-image: none; background-color: @p_field; border: none; box-shadow: none;
  border-radius: 7px; min-height: 28px; padding: 0 7px; font-size: 10pt; color: @p_fg; caret-color: @p_accent; }
.clip-panel entry image { color: @p_dim; }
.clip-panel row { background: none; padding: 0; margin: 0; border-radius: 7px; outline: none; }
.clip-panel row .item { padding: 7px 4px 7px 9px; min-height: 22px; }
.clip-panel row image.kind { color: @p_dim; }
.clip-panel row button { padding: 3px; border-radius: 99px; opacity: 0; }
.clip-panel row:hover { background-color: @p_hover; }
.clip-panel row:hover button, .clip-panel row:selected button { opacity: 1; }
.clip-panel row button:hover { background-color: @p_hover; }
.clip-panel row:selected { background-color: @p_accent; }
.clip-panel row:selected label, .clip-panel row:selected button, .clip-panel row:selected image.kind { color: #ffffff; }
.clip-panel .foot { min-height: 34px; padding: 0 8px; }
.clip-panel .foot label { color: @p_dim; font-size: 9pt; }
.clip-panel .foot button { padding: 5px; }
.clip-panel .foot button:hover, .clip-panel .foot button:hover label { color: @p_fg; }
.clip-panel .foot button.here { color: @p_accent; }
.clip-panel .empty { color: @p_dim; }
";

const DARK: &str = "
@define-color p_bg rgba(43,43,45,0.985); @define-color p_edge rgba(255,255,255,0.14); @define-color p_line rgba(255,255,255,0.09);
@define-color p_fg #ececee; @define-color p_dim rgba(235,235,245,0.55); @define-color p_accent #0a84ff;
@define-color p_field rgba(255,255,255,0.08); @define-color p_thumb rgba(255,255,255,0.20); @define-color p_hover rgba(255,255,255,0.08);
";
const LIGHT: &str = "
@define-color p_bg rgba(246,246,246,0.99); @define-color p_edge rgba(0,0,0,0.13); @define-color p_line rgba(0,0,0,0.09);
@define-color p_fg #262628; @define-color p_dim rgba(60,60,67,0.62); @define-color p_accent #007aff;
@define-color p_field rgba(0,0,0,0.06); @define-color p_thumb #ffffff; @define-color p_hover rgba(0,0,0,0.055);
";

extern "C" {
    fn gdk_x11_window_get_xid(w: *mut gdk::ffi::GdkWindow) -> std::ffi::c_ulong;
}

struct Panel {
    win: gtk::Window,
    entry: gtk::SearchEntry,
    stack: gtk::Stack,
    tabs: [gtk::RadioButton; 2],
    list: gtk::ListBox,
    list_empty: gtk::Label,
    shown: RefCell<Vec<Item>>,
    grid: Rc<Grid>,
    grid_empty: gtk::Label,
    groups: Vec<(&'static str, gtk::Button)>,
    emojis: OnceCell<&'static [Emoji]>,
    store: Rc<RefCell<Store>>,
    clip: OnceCell<Rc<Clip>>,
    /// the window you were in when the panel opened
    from: Cell<Option<u32>>,
    hidden_at: Cell<Option<Instant>>,
}

fn label(text: &str) -> gtk::Label {
    gtk::Label::new(Some(text))
}

/// "No items" text over an empty list or grid, which it hides.
fn with_empty(child: &gtk::ScrolledWindow) -> (gtk::Overlay, gtk::Label) {
    let o = gtk::Overlay::new();
    let l = label("");
    l.style_context().add_class("empty");
    l.set_justify(gtk::Justification::Center);
    l.set_no_show_all(true);
    l.set_halign(gtk::Align::Center);
    l.set_valign(gtk::Align::Center);
    o.add(child);
    o.add_overlay(&l);
    o.set_overlay_pass_through(&l, true);
    (o, l)
}

/// The strip along the bottom of a page.
fn foot() -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    b.style_context().add_class("foot");
    b
}

fn page(body: &gtk::Overlay, foot: &gtk::Box, side: i32) -> gtk::Box {
    let p = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.set_margin_start(side);
    body.set_margin_end(side);
    p.pack_start(body, true, true, 0);
    p.pack_start(&gtk::Separator::new(gtk::Orientation::Horizontal), false, false, 0);
    p.pack_start(foot, false, false, 0);
    p
}

/// The little picture in front of a copied text.
fn kind(text: &str) -> &'static str {
    let t = text.trim();
    let link = ["http://", "https://", "www."].iter().any(|p| t.starts_with(p));
    if link && !t.contains(char::is_whitespace) { "insert-link-symbolic" } else { "text-x-generic-symbolic" }
}

fn say(l: &gtk::Label, text: Option<&str>) {
    l.set_text(text.unwrap_or_default());
    l.set_visible(text.is_some());
}

impl Panel {
    fn new(app: &gtk::Application, store: Rc<RefCell<Store>>) -> Rc<Panel> {
        Rc::new_cyclic(|weak: &std::rc::Weak<Panel>| {
            let win = gtk::Window::new(gtk::WindowType::Toplevel);
            win.set_application(Some(app));
            win.set_title("Clipboard and emoji");
            win.style_context().add_class("clip-panel");
            if let Some(v) = WidgetExt::screen(&win).and_then(|s| s.rgba_visual()) {
                win.set_visual(Some(&v));
            }
            win.set_app_paintable(true);
            win.set_decorated(false);
            win.set_resizable(false);
            win.set_keep_above(true);
            win.set_skip_taskbar_hint(true);
            win.set_skip_pager_hint(true);
            win.set_type_hint(gdk::WindowTypeHint::Dialog);

            let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
            panel.style_context().add_class("panel");
            panel.set_size_request(WIDTH + 2 * SHADOW, HEIGHT + 2 * SHADOW);
            // the shadow lets clicks through
            win.connect_realize(|w| {
                let r = cairo::RectangleInt::new(SHADOW, SHADOW, WIDTH, HEIGHT);
                w.input_shape_combine_region(Some(&cairo::Region::create_rectangle(&r)));
            });

            let tabs_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            tabs_box.style_context().add_class("tabs");
            tabs_box.set_homogeneous(true);
            let clip_tab = gtk::RadioButton::with_label("Clipboard");
            let emoji_tab = gtk::RadioButton::with_label_from_widget(&clip_tab, "Emoji");
            for (b, page) in [(&clip_tab, "clip"), (&emoji_tab, "emoji")] {
                b.set_mode(false);
                b.set_can_focus(false);
                tabs_box.pack_start(b, true, true, 0);
                let w = weak.clone();
                b.connect_toggled(move |b| {
                    if let (true, Some(p)) = (b.is_active(), w.upgrade()) {
                        p.show_page(page);
                    }
                });
            }
            let entry = gtk::SearchEntry::new();
            let w = weak.clone();
            entry.connect_changed(move |_| {
                if let Some(p) = w.upgrade() {
                    p.refill();
                }
            });
            for c in [tabs_box.upcast_ref::<gtk::Widget>(), entry.upcast_ref()] {
                c.set_margin_start(12);
                c.set_margin_end(12);
                panel.pack_start(c, false, false, 0);
            }
            tabs_box.set_margin_top(12);
            entry.set_margin_top(8);
            entry.set_margin_bottom(6);

            // --- Clipboard page
            let list = gtk::ListBox::new();
            list.set_selection_mode(gtk::SelectionMode::Browse);
            let w = weak.clone();
            list.connect_row_activated(move |_, r| {
                if let Some(p) = w.upgrade() {
                    p.pick_item(r.index());
                }
            });
            let scroll = gtk::ScrolledWindow::new(gtk::Adjustment::NONE, gtk::Adjustment::NONE);
            scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            scroll.add(&list);
            let (list_over, list_empty) = with_empty(&scroll);
            let clear = gtk::Button::with_label("Clear All");
            clear.set_can_focus(false);
            clear.set_halign(gtk::Align::End);
            let w = weak.clone();
            clear.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.store.borrow_mut().clear();
                    p.refill();
                }
            });
            let clear_foot = foot();
            clear_foot.pack_end(&clear, false, false, 0);
            let clip_page = page(&list_over, &clear_foot, 6);

            // --- Emoji page
            let w = weak.clone();
            let grid = Grid::new(move |e| {
                if let Some(p) = w.upgrade() {
                    p.pick_emoji(e);
                }
            });
            let (grid_over, grid_empty) = with_empty(&grid.scroll);
            let groups = foot();
            groups.set_homogeneous(true);
            let mut group_buttons = Vec::new();
            for (icon, title) in std::iter::once(("emoji-recent", RECENT)).chain(emoji::GROUPS.iter().map(|g| (g.2, g.1))) {
                let b = gtk::Button::from_icon_name(Some(&format!("{icon}-symbolic")), gtk::IconSize::Menu);
                b.set_can_focus(false);
                b.set_tooltip_text(Some(title));
                let w = weak.clone();
                b.connect_clicked(move |_| {
                    if let Some(p) = w.upgrade() {
                        p.entry.set_text("");
                        p.grid.show_section(title);
                    }
                });
                groups.pack_start(&b, true, true, 0);
                group_buttons.push((title, b));
            }
            // the category in view is blue
            let w = weak.clone();
            grid.scroll.vadjustment().connect_value_changed(move |_| {
                if let Some(p) = w.upgrade() {
                    p.mark_group();
                }
            });
            let emoji_page = page(&grid_over, &groups, 13);

            let stack = gtk::Stack::new();
            stack.add_named(&clip_page, "clip");
            stack.add_named(&emoji_page, "emoji");
            panel.pack_start(&stack, true, true, 0);
            win.add(&panel);
            panel.show_all();

            let w = weak.clone();
            win.connect_key_press_event(move |_, e| match w.upgrade() {
                Some(p) if p.key(e) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            });
            let w = weak.clone();
            win.connect_delete_event(move |_, _| {
                if let Some(p) = w.upgrade() {
                    p.hide();
                }
                glib::Propagation::Stop
            });
            // Clicking anywhere else closes it. A shortcut takes the keyboard for a moment
            // too, so look again before closing.
            let w = weak.clone();
            win.connect_focus_out_event(move |_, _| {
                let w = w.clone();
                glib::timeout_add_local_once(Duration::from_millis(80), move || {
                    if let Some(p) = w.upgrade() {
                        if p.win.is_visible() && !p.win.is_active() {
                            p.hide();
                        }
                    }
                });
                glib::Propagation::Proceed
            });

            Panel {
                win, entry, stack, tabs: [clip_tab, emoji_tab], list, list_empty, groups: group_buttons,
                shown: RefCell::default(), grid, grid_empty, emojis: OnceCell::new(), store,
                clip: OnceCell::new(), from: Cell::new(None), hidden_at: Cell::new(None),
            }
        })
    }

    fn emojis(&self) -> &'static [Emoji] {
        // kept for as long as the program runs
        self.emojis.get_or_init(|| Box::leak(emoji::load(&self.win.pango_context()).into_boxed_slice()))
    }

    fn on_emoji(&self) -> bool {
        self.stack.visible_child_name().as_deref() == Some("emoji")
    }

    fn show_page(&self, page: &str) {
        self.stack.set_visible_child_name(page);
        let hint = if page == "emoji" { "Search emojis" } else { "Search what you copied" };
        self.entry.set_placeholder_text(Some(hint));
        if self.entry.text().is_empty() {
            self.refill();
        } else {
            self.entry.set_text(""); // refills
        }
    }

    fn refill(&self) {
        if self.on_emoji() {
            self.fill_grid();
        } else {
            self.fill_list();
        }
    }

    fn fill_grid(&self) {
        let all = self.emojis();
        let pick = |v: Vec<usize>| v.into_iter().map(|i| &all[i]).collect::<Vec<_>>();
        let q = self.entry.text();
        if q.trim().is_empty() {
            let store = self.store.borrow();
            let recent = store.recent.iter().filter_map(|r| all.iter().find(|e| e.text == r)).collect();
            let mut s = vec![(RECENT.to_string(), recent)];
            s.extend(emoji::GROUPS.iter().map(|g| (g.1.to_string(), pick(emoji::in_group(all, g.0)))));
            self.grid.fill(s);
        } else {
            self.grid.fill(vec![("Results".into(), pick(emoji::search(all, &q)))]);
            if !self.grid.is_empty() {
                self.grid.select(Some(0));
            }
        }
        self.mark_group();
        say(&self.grid_empty, self.grid.is_empty().then_some("No emoji found"));
    }

    fn mark_group(&self) {
        let now = self.grid.section_in_view();
        for (title, b) in &self.groups {
            let c = b.style_context();
            if now.as_deref() == Some(*title) { c.add_class("here") } else { c.remove_class("here") }
        }
    }

    fn fill_list(&self) {
        for c in self.list.children() {
            self.list.remove(&c);
        }
        let q = self.entry.text().trim().to_lowercase();
        let store = self.store.borrow();
        let items: Vec<Item> = store
            .items
            .iter()
            .filter(|i| match i {
                Item::Text(t) => q.is_empty() || t.to_lowercase().contains(&q),
                Item::Image(_) => q.is_empty(),
            })
            .cloned()
            .collect();
        for i in &items {
            self.list.add(&self.card(i));
        }
        self.list.show_all();
        self.list.select_row(self.list.row_at_index(0).as_ref());
        let none = if q.is_empty() { "Nothing copied yet" } else { "Nothing found" };
        say(&self.list_empty, items.is_empty().then_some(none));
        self.shown.replace(items);
    }

    fn card(&self, item: &Item) -> gtk::Box {
        let card = gtk::Box::new(gtk::Orientation::Horizontal, 9);
        card.style_context().add_class("item");
        let body: gtk::Widget = match item {
            Item::Text(t) => {
                let i = gtk::Image::from_icon_name(Some(kind(t)), gtk::IconSize::Menu);
                i.style_context().add_class("kind");
                card.pack_start(&i, false, false, 0);
                // enough for two lines
                let short: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty()).take(2).collect();
                let short: String = short.join("\n").trim().chars().take(300).collect();
                let l = label(&short);
                l.set_xalign(0.0);
                l.set_lines(2);
                l.set_line_wrap(true);
                l.set_line_wrap_mode(pango::WrapMode::WordChar);
                l.set_ellipsize(pango::EllipsizeMode::End);
                l.set_max_width_chars(1); // as wide as the card, whatever the text
                l.upcast()
            }
            Item::Image(p) => {
                let pic = gdk::gdk_pixbuf::Pixbuf::from_file(p).ok().and_then(|p| {
                    let k = (250.0 / p.width() as f64).min(72.0 / p.height() as f64).min(1.0);
                    let size = |n: i32| ((n as f64 * k) as i32).max(1);
                    p.scale_simple(size(p.width()), size(p.height()), gdk::gdk_pixbuf::InterpType::Bilinear)
                });
                let i = gtk::Image::from_pixbuf(pic.as_ref());
                i.set_halign(gtk::Align::Start);
                i.upcast()
            }
        };
        card.pack_start(&body, true, true, 0);
        let x = gtk::Button::from_icon_name(Some("window-close-symbolic"), gtk::IconSize::Menu);
        x.set_can_focus(false);
        x.set_valign(gtk::Align::Center);
        x.set_tooltip_text(Some("Remove"));
        let (store, item, list) = (self.store.clone(), item.clone(), self.entry.clone());
        x.connect_clicked(move |_| {
            store.borrow_mut().remove(&item);
            list.emit_by_name::<()>("changed", &[]); // fills the list again
        });
        card.pack_start(&x, false, false, 0);
        card
    }

    fn pick_item(&self, index: i32) {
        let item = self.shown.borrow().get(index as usize).cloned();
        if let (Some(i), Some(c)) = (item, self.clip.get()) {
            self.hide();
            c.paste(&i, self.from.get());
            self.store.borrow_mut().push(i);
        }
    }

    fn pick_emoji(&self, e: &'static Emoji) {
        if let Some(c) = self.clip.get() {
            self.hide();
            c.insert(e.text.into(), self.from.get());
            self.store.borrow_mut().used_emoji(e.text);
        }
    }

    /// Keys the panel handles itself; the rest is typed into the search box.
    fn key(&self, e: &gdk::EventKey) -> bool {
        let k = e.keyval();
        let emoji = self.on_emoji();
        match k {
            key::Escape => self.hide(),
            key::Tab | key::ISO_Left_Tab => self.tabs[!emoji as usize].set_active(true),
            key::Return | key::KP_Enter if emoji => {
                if let Some(e) = self.grid.chosen() {
                    self.pick_emoji(e);
                }
            }
            key::Return | key::KP_Enter => {
                if let Some(r) = self.list.selected_row() {
                    self.pick_item(r.index());
                }
            }
            key::Up | key::Down if emoji => self.grid.step(0, if k == key::Up { -1 } else { 1 }),
            key::Left | key::Right if emoji => self.grid.step(if k == key::Left { -1 } else { 1 }, 0),
            key::Up | key::Down => self.move_row(if k == key::Up { -1 } else { 1 }),
            key::Delete if !emoji && self.entry.text().is_empty() => {
                let at = self.list.selected_row().map(|r| r.index());
                let item = at.and_then(|i| self.shown.borrow().get(i as usize).cloned());
                if let (Some(i), Some(item)) = (at, item) {
                    self.store.borrow_mut().remove(&item);
                    self.fill_list();
                    let next = self.list.row_at_index(i).or_else(|| self.list.row_at_index(i - 1));
                    self.list.select_row(next.as_ref());
                }
            }
            _ => return false,
        }
        true
    }

    fn move_row(&self, by: i32) {
        let at = self.list.selected_row().map(|r| r.index()).unwrap_or(-1);
        let Some(row) = self.list.row_at_index((at + by).max(0)) else { return };
        self.list.select_row(Some(&row));
        let adj = self.list.adjustment();
        if let Some(adj) = adj {
            let a = row.allocation();
            adj.clamp_page(a.y() as f64, (a.y() + a.height()) as f64);
        }
    }

    fn hide(&self) {
        if self.win.is_visible() {
            self.win.hide();
            self.hidden_at.set(Some(Instant::now()));
        }
    }

    fn toggle(self: &Rc<Self>) {
        // the shortcut itself may just have closed it (see focus-out above)
        let just_hidden = self.hidden_at.take().is_some_and(|t| t.elapsed() < Duration::from_millis(250));
        if self.win.is_visible() {
            self.hide();
        } else if !just_hidden {
            self.show();
        }
    }

    fn show(self: &Rc<Self>) {
        self.from.set(x::active_window());
        self.tabs[0].set_active(true);
        self.show_page("clip");
        self.entry.grab_focus();
        self.place();
        self.win.show();
        self.place();
        self.take_focus(8);
    }

    /// At the pointer, inside its screen and clear of the bars.
    fn place(&self) {
        let Some(d) = gdk::Display::default() else { return };
        let Some((_, x, y)) = d.default_seat().and_then(|s| s.pointer()).map(|p| p.position()) else { return };
        let Some(area) = d.monitor_at_point(x, y).map(|m| m.workarea()) else { return };
        let fit = |at: i32, start: i32, len: i32, size: i32| at.min(start + len - size - 8).max(start + 8);
        self.win.move_(fit(x, area.x(), area.width(), WIDTH) - SHADOW, fit(y, area.y(), area.height(), HEIGHT) - SHADOW);
    }

    fn take_focus(self: &Rc<Self>, tries: u32) {
        let Some(w) = self.win.window() else { return };
        if let Some(d) = gdk::Display::default() {
            d.sync();
        }
        x::activate(unsafe { gdk_x11_window_get_xid(w.to_glib_none().0) } as u32);
        let me = self.clone();
        glib::timeout_add_local_once(Duration::from_millis(60), move || {
            if tries > 0 && me.win.is_visible() && !me.win.is_active() {
                me.take_focus(tries - 1);
            }
        });
    }
}

fn load_css(p: &gtk::CssProvider) {
    let colors = if bobw::theme::is_dark() { DARK } else { LIGHT };
    if let Err(e) = p.load_from_data(format!("{colors}{CSS}").as_bytes()) {
        eprintln!("clipboard-popup: {e}");
    }
}

fn start(app: &gtk::Application) -> Rc<Panel> {
    let css = gtk::CssProvider::new();
    load_css(&css);
    if let Some(s) = gdk::Screen::default() {
        gtk::StyleContext::add_provider_for_screen(&s, &css, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
    }
    let store = Rc::new(RefCell::new(Store::open(
        glib::user_data_dir().join("clipboard-popup"),
        &glib::user_cache_dir().join("xfce4/clipman"),
    )));
    let panel = Panel::new(app, store.clone());
    let weak = Rc::downgrade(&panel);
    let clip = Clip::new(move |c| {
        let item = match c {
            Copied::Text(t) => Item::Text(t),
            Copied::Png(b) => store.borrow().image(&b)?,
        };
        store.borrow_mut().push(item.clone());
        if let Some(p) = weak.upgrade() {
            if p.win.is_visible() && !p.on_emoji() {
                p.fill_list();
            }
        }
        Some(item)
    });
    let _ = panel.clip.set(clip);
    if let Some(s) = gtk::Settings::default() {
        let p = panel.clone();
        s.connect_gtk_theme_name_notify(move |_| {
            load_css(&css);
            p.grid.restyle();
        });
        let p = panel.clone();
        s.connect_gtk_xft_dpi_notify(move |_| p.grid.restyle());
    }
    // find out which emojis can be drawn before they are asked for
    let p = panel.clone();
    glib::idle_add_local_once(move || {
        p.emojis();
    });
    panel
}

fn main() -> glib::ExitCode {
    gdk::set_allowed_backends("x11");
    let app = gtk::Application::new(Some(APP_ID), gio::ApplicationFlags::HANDLES_COMMAND_LINE);
    let panel: Rc<OnceCell<Rc<Panel>>> = Rc::default();
    app.connect_command_line(move |app, cl| {
        let args = cl.arguments();
        let first = panel.get().is_none();
        let p = panel.get_or_init(|| start(app));
        if first {
            std::mem::forget(app.hold()); // stays running
        }
        match args.get(1).and_then(|a| a.to_str()) {
            None => p.toggle(),
            Some("--start") => {}
            Some(_) => {
                eprintln!("usage: clipboard-popup [--start]");
                return 2;
            }
        }
        0
    });
    app.run()
}
