//! GtkStatusIcon (an icon in the top bar's system tray).
//!
//! gtk-rs 0.18 leaves out GtkStatusIcon because GTK marks it deprecated, but it is what
//! Xfce's tray (and the Python cc-tray) uses, so it is wrapped here over gtk-sys.

use std::ffi::CString;

use glib::translate::*;
use glib::prelude::*;

pub struct StatusIcon {
    obj: glib::Object,
}

impl StatusIcon {
    fn raw(&self) -> *mut gtk_sys::GtkStatusIcon {
        self.obj.as_ptr() as *mut gtk_sys::GtkStatusIcon
    }

    pub fn new() -> StatusIcon {
        let obj: glib::Object = unsafe {
            from_glib_full(gtk_sys::gtk_status_icon_new() as *mut glib::gobject_ffi::GObject)
        };
        StatusIcon { obj }
    }

    pub fn set_name(&self, name: &str) {
        let c = CString::new(name).unwrap_or_default();
        unsafe { gtk_sys::gtk_status_icon_set_name(self.raw(), c.as_ptr()) }
    }

    pub fn set_title(&self, title: &str) {
        let c = CString::new(title).unwrap_or_default();
        unsafe { gtk_sys::gtk_status_icon_set_title(self.raw(), c.as_ptr()) }
    }

    pub fn set_tooltip_text(&self, text: &str) {
        let c = CString::new(text).unwrap_or_default();
        unsafe { gtk_sys::gtk_status_icon_set_tooltip_text(self.raw(), c.as_ptr()) }
    }

    pub fn set_from_pixbuf(&self, pb: Option<&gdk::gdk_pixbuf::Pixbuf>) {
        unsafe { gtk_sys::gtk_status_icon_set_from_pixbuf(self.raw(), pb.to_glib_none().0) }
    }

    /// Where the icon is on screen: (x, y, width, height), or None when it is not shown.
    pub fn geometry(&self) -> Option<(i32, i32, i32, i32)> {
        let mut area = gdk::ffi::GdkRectangle { x: 0, y: 0, width: 0, height: 0 };
        let ok = unsafe {
            gtk_sys::gtk_status_icon_get_geometry(
                self.raw(),
                std::ptr::null_mut(),
                &mut area,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some((area.x, area.y, area.width, area.height))
    }

    /// Left click (or Enter on the focused icon).
    pub fn connect_activate<F: Fn() + 'static>(&self, f: F) {
        self.obj.connect_local("activate", false, move |_| {
            f();
            None
        });
    }

    /// Right click.
    pub fn connect_popup_menu<F: Fn() + 'static>(&self, f: F) {
        self.obj.connect_local("popup-menu", false, move |_| {
            f();
            None
        });
    }
}

impl Default for StatusIcon {
    fn default() -> Self {
        Self::new()
    }
}
