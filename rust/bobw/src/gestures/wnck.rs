//! The few libwnck calls Task View and window snapping use (libwnck has no Rust binding).
//! Opened at run time: without libwnck the gestures are left out, nothing else.

use std::ffi::CStr;
use std::os::raw::{c_char, c_int, c_ulong, c_void};
use std::sync::OnceLock;

use gdk::gdk_pixbuf::Pixbuf;
use glib::prelude::*;
use glib::translate::*;

type P = *mut c_void;

crate::dl_table!(Lib, "libwnck-3.so.0", {
    wnck_set_client_type: fn(c_int) -> ();
    wnck_screen_get_default: fn() -> P;
    wnck_screen_force_update: fn(P) -> ();
    wnck_screen_get_workspaces: fn(P) -> *mut glib::ffi::GList;
    wnck_screen_get_active_workspace: fn(P) -> P;
    wnck_screen_get_windows: fn(P) -> *mut glib::ffi::GList;
    wnck_screen_get_windows_stacked: fn(P) -> *mut glib::ffi::GList;
    wnck_screen_get_active_window: fn(P) -> P;
    wnck_screen_get_showing_desktop: fn(P) -> c_int;
    wnck_screen_toggle_showing_desktop: fn(P, c_int) -> ();
    wnck_workspace_get_number: fn(P) -> c_int;
    wnck_workspace_activate: fn(P, u32) -> ();
    wnck_window_get_xid: fn(P) -> c_ulong;
    wnck_window_get_name: fn(P) -> *const c_char;
    wnck_window_get_class_instance_name: fn(P) -> *const c_char;
    wnck_window_get_icon: fn(P) -> P;
    wnck_window_get_geometry: fn(P, *mut c_int, *mut c_int, *mut c_int, *mut c_int) -> ();
    wnck_window_set_geometry: fn(P, c_int, c_int, c_int, c_int, c_int, c_int) -> ();
    wnck_window_get_window_type: fn(P) -> c_int;
    wnck_window_is_skip_tasklist: fn(P) -> c_int;
    wnck_window_is_minimized: fn(P) -> c_int;
    wnck_window_is_maximized: fn(P) -> c_int;
    wnck_window_is_fullscreen: fn(P) -> c_int;
    wnck_window_set_fullscreen: fn(P, c_int) -> ();
    wnck_window_is_visible_on_workspace: fn(P, P) -> c_int;
    wnck_window_is_on_workspace: fn(P, P) -> c_int;
    wnck_window_close: fn(P, u32) -> ();
    wnck_window_activate: fn(P, u32) -> ();
    wnck_window_minimize: fn(P) -> ();
    wnck_window_unminimize: fn(P, u32) -> ();
    wnck_window_maximize: fn(P) -> ();
    wnck_window_unmaximize: fn(P) -> ();
    wnck_window_is_above: fn(P) -> c_int;
    wnck_window_get_transient: fn(P) -> P;
});

static LIB: OnceLock<Option<Lib>> = OnceLock::new();

pub fn available() -> bool {
    LIB.get_or_init(Lib::load).is_some()
}

fn lib() -> &'static Lib {
    LIB.get_or_init(Lib::load).as_ref().expect("libwnck checked by available()")
}

pub const TYPE_NORMAL: c_int = 0;
pub const TYPE_DIALOG: c_int = 3;
const CLIENT_TYPE_PAGER: c_int = 2;
const GRAVITY_STATIC: c_int = 10;
const GRAVITY_NORTHWEST: c_int = 1;
const MASK_ALL: c_int = 1 | 2 | 4 | 8; // X, Y, WIDTH, HEIGHT

/// A libwnck object, kept alive (referenced) for as long as it is held, as PyGObject did.
fn obj(p: P) -> Option<glib::Object> {
    (!p.is_null()).then(|| unsafe { from_glib_none(p as *mut glib::gobject_ffi::GObject) })
}

fn list<T>(mut l: *mut glib::ffi::GList, wrap: fn(glib::Object) -> T) -> Vec<T> {
    let mut out = Vec::new();
    while !l.is_null() {
        unsafe {
            if let Some(o) = obj((*l).data) {
                out.push(wrap(o));
            }
            l = (*l).next;
        }
    }
    out
}

fn text(p: *const c_char) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
    }
}

#[derive(Clone, PartialEq)]
pub struct Screen(glib::Object);
#[derive(Clone, PartialEq)]
pub struct Workspace(glib::Object);
#[derive(Clone, PartialEq)]
pub struct Window(glib::Object);

macro_rules! ptr {
    ($t:ty) => {
        impl $t {
            fn p(&self) -> P {
                ObjectType::as_ptr(&self.0) as P
            }
        }
    };
}
ptr!(Screen);
ptr!(Workspace);
ptr!(Window);

impl Screen {
    /// The GObject, for its signals.
    pub fn object(&self) -> &glib::Object {
        &self.0
    }
}

impl Window {
    pub fn object(&self) -> &glib::Object {
        &self.0
    }
    pub fn from_object(o: glib::Object) -> Window {
        Window(o)
    }
}

impl Screen {
    /// The default screen, after telling libwnck that we act for the user (a pager).
    pub fn get_default() -> Option<Screen> {
        unsafe {
            (lib().wnck_set_client_type)(CLIENT_TYPE_PAGER);
            obj((lib().wnck_screen_get_default)()).map(Screen)
        }
    }
    /// The default screen, libwnck left to say it acts for an application (as PyGObject
    /// programs that never set the client type do).
    pub fn get_default_app() -> Option<Screen> {
        unsafe { obj((lib().wnck_screen_get_default)()).map(Screen) }
    }
    pub fn force_update(&self) {
        unsafe { (lib().wnck_screen_force_update)(self.p()) }
    }
    pub fn workspaces(&self) -> Vec<Workspace> {
        list(unsafe { (lib().wnck_screen_get_workspaces)(self.p()) }, Workspace)
    }
    pub fn active_workspace(&self) -> Option<Workspace> {
        obj(unsafe { (lib().wnck_screen_get_active_workspace)(self.p()) }).map(Workspace)
    }
    pub fn windows(&self) -> Vec<Window> {
        list(unsafe { (lib().wnck_screen_get_windows)(self.p()) }, Window)
    }
    /// Bottom to top.
    pub fn windows_stacked(&self) -> Vec<Window> {
        list(unsafe { (lib().wnck_screen_get_windows_stacked)(self.p()) }, Window)
    }
    pub fn active_window(&self) -> Option<Window> {
        obj(unsafe { (lib().wnck_screen_get_active_window)(self.p()) }).map(Window)
    }
    pub fn showing_desktop(&self) -> bool {
        unsafe { (lib().wnck_screen_get_showing_desktop)(self.p()) != 0 }
    }
    pub fn toggle_showing_desktop(&self, show: bool) {
        unsafe { (lib().wnck_screen_toggle_showing_desktop)(self.p(), show as c_int) }
    }
}

impl Workspace {
    pub fn number(&self) -> i32 {
        unsafe { (lib().wnck_workspace_get_number)(self.p()) }
    }
    pub fn activate(&self, time: u32) {
        unsafe { (lib().wnck_workspace_activate)(self.p(), time) }
    }
}

/// Where a window is: (x, y, width, height) with its frame.
pub type Geometry = (i32, i32, i32, i32);

impl Window {
    pub fn xid(&self) -> u64 {
        unsafe { (lib().wnck_window_get_xid)(self.p()) as u64 }
    }
    pub fn name(&self) -> String {
        text(unsafe { (lib().wnck_window_get_name)(self.p()) })
    }
    pub fn class_instance_name(&self) -> String {
        text(unsafe { (lib().wnck_window_get_class_instance_name)(self.p()) })
    }
    pub fn icon(&self) -> Option<Pixbuf> {
        let p = unsafe { (lib().wnck_window_get_icon)(self.p()) };
        (!p.is_null()).then(|| unsafe { from_glib_none(p as *mut gdk::gdk_pixbuf::ffi::GdkPixbuf) })
    }
    pub fn geometry(&self) -> Geometry {
        let (mut x, mut y, mut w, mut h) = (0, 0, 0, 0);
        unsafe { (lib().wnck_window_get_geometry)(self.p(), &mut x, &mut y, &mut w, &mut h) };
        (x, y, w, h)
    }
    /// Move and resize, the frame's outside corner kept where asked (static gravity).
    pub fn set_geometry(&self, x: i32, y: i32, w: i32, h: i32) {
        unsafe { (lib().wnck_window_set_geometry)(self.p(), GRAVITY_STATIC, MASK_ALL, x, y, w, h) }
    }
    /// Move and resize, the frame's top-left corner where asked (north-west gravity).
    pub fn set_geometry_nw(&self, x: i32, y: i32, w: i32, h: i32) {
        unsafe { (lib().wnck_window_set_geometry)(self.p(), GRAVITY_NORTHWEST, MASK_ALL, x, y, w, h) }
    }
    pub fn is_above(&self) -> bool {
        unsafe { (lib().wnck_window_is_above)(self.p()) != 0 }
    }
    /// The window this one is a dialog of.
    pub fn transient(&self) -> Option<Window> {
        obj(unsafe { (lib().wnck_window_get_transient)(self.p()) }).map(Window)
    }
    pub fn window_type(&self) -> c_int {
        unsafe { (lib().wnck_window_get_window_type)(self.p()) }
    }
    pub fn is_skip_tasklist(&self) -> bool {
        unsafe { (lib().wnck_window_is_skip_tasklist)(self.p()) != 0 }
    }
    pub fn is_minimized(&self) -> bool {
        unsafe { (lib().wnck_window_is_minimized)(self.p()) != 0 }
    }
    pub fn is_maximized(&self) -> bool {
        unsafe { (lib().wnck_window_is_maximized)(self.p()) != 0 }
    }
    pub fn is_fullscreen(&self) -> bool {
        unsafe { (lib().wnck_window_is_fullscreen)(self.p()) != 0 }
    }
    pub fn set_fullscreen(&self, on: bool) {
        unsafe { (lib().wnck_window_set_fullscreen)(self.p(), on as c_int) }
    }
    pub fn is_visible_on_workspace(&self, ws: &Workspace) -> bool {
        unsafe { (lib().wnck_window_is_visible_on_workspace)(self.p(), ws.p()) != 0 }
    }
    pub fn is_on_workspace(&self, ws: &Workspace) -> bool {
        unsafe { (lib().wnck_window_is_on_workspace)(self.p(), ws.p()) != 0 }
    }
    pub fn close(&self, time: u32) {
        unsafe { (lib().wnck_window_close)(self.p(), time) }
    }
    pub fn activate(&self, time: u32) {
        unsafe { (lib().wnck_window_activate)(self.p(), time) }
    }
    pub fn minimize(&self) {
        unsafe { (lib().wnck_window_minimize)(self.p()) }
    }
    pub fn unminimize(&self, time: u32) {
        unsafe { (lib().wnck_window_unminimize)(self.p(), time) }
    }
    pub fn maximize(&self) {
        unsafe { (lib().wnck_window_maximize)(self.p()) }
    }
    pub fn unmaximize(&self) {
        unsafe { (lib().wnck_window_unmaximize)(self.p()) }
    }
}
