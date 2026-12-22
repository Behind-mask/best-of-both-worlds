//! LightDM's greeter library (loaded at run time, as the Python greeter got it through
//! GObject introspection), and the pretend LightDM used by --preview.

use glib::translate::{FromGlibPtrFull, FromGlibPtrNone, ToGlibPtr};
use glib::prelude::*;
use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::ptr::null_mut;
use std::time::Duration;

type Err = *mut *mut glib::ffi::GError;

bobw::dl_table!(Lib, "liblightdm-gobject-1.so.0", {
    lightdm_greeter_new: fn() -> *mut c_void;
    lightdm_greeter_connect_to_daemon_sync: fn(*mut c_void, Err) -> c_int;
    lightdm_greeter_get_lock_hint: fn(*mut c_void) -> c_int;
    lightdm_greeter_get_select_user_hint: fn(*mut c_void) -> *const c_char;
    lightdm_greeter_get_hide_users_hint: fn(*mut c_void) -> c_int;
    lightdm_greeter_get_in_authentication: fn(*mut c_void) -> c_int;
    lightdm_greeter_get_is_authenticated: fn(*mut c_void) -> c_int;
    lightdm_greeter_cancel_authentication: fn(*mut c_void, Err) -> c_int;
    lightdm_greeter_authenticate: fn(*mut c_void, *const c_char, Err) -> c_int;
    lightdm_greeter_respond: fn(*mut c_void, *const c_char, Err) -> c_int;
    lightdm_greeter_start_session_sync: fn(*mut c_void, *const c_char, Err) -> c_int;
    lightdm_user_list_get_instance: fn() -> *mut c_void;
    lightdm_user_list_get_users: fn(*mut c_void) -> *mut glib::ffi::GList;
    lightdm_user_get_name: fn(*mut c_void) -> *const c_char;
    lightdm_user_get_display_name: fn(*mut c_void) -> *const c_char;
    lightdm_user_get_image: fn(*mut c_void) -> *const c_char;
    lightdm_suspend: fn(Err) -> c_int;
    lightdm_restart: fn(Err) -> c_int;
    lightdm_shutdown: fn(Err) -> c_int;
});

pub fn lib() -> Option<&'static Lib> {
    thread_local!(static LIB: Option<&'static Lib> = Lib::load().map(|l| &*Box::leak(Box::new(l))));
    LIB.with(|l| *l)
}

/// A GError as PyGObject shows it: "domain: message (code)"
fn gerror(e: *mut glib::ffi::GError) -> String {
    unsafe {
        let dom = glib::ffi::g_quark_to_string((*e).domain);
        let dom = if dom.is_null() { String::new() } else { CStr::from_ptr(dom).to_string_lossy().into_owned() };
        let msg = if (*e).message.is_null() { String::new() } else { CStr::from_ptr((*e).message).to_string_lossy().into_owned() };
        let s = format!("{dom}: {msg} ({})", (*e).code);
        glib::ffi::g_error_free(e);
        s
    }
}

/// Calls a LightDM function that can fail; the error is the line Python's traceback ended in.
fn throws(f: impl FnOnce(Err) -> c_int) -> Result<bool, String> {
    let mut e: *mut glib::ffi::GError = null_mut();
    let ok = f(&mut e) != 0;
    if e.is_null() { Ok(ok) } else { Err(format!("gi.repository.GLib.GError: {}", gerror(e))) }
}

fn opt_str(p: *const c_char) -> Option<String> {
    (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap_or_default()
}

/// What the screen hears from LightDM (or the pretend one).
pub enum Signal {
    Prompt(Option<String>, i32),
    Message(Option<String>),
    Complete,
}

thread_local!(static HANDLER: RefCell<Option<Box<dyn Fn(Signal)>>> = RefCell::new(None));

pub fn set_handler(f: impl Fn(Signal) + 'static) {
    HANDLER.with(|h| *h.borrow_mut() = Some(Box::new(f)));
}

fn emit(s: Signal) {
    HANDLER.with(|h| {
        if let Some(f) = h.borrow().as_ref() {
            f(s)
        }
    })
}

pub enum Greeter {
    Real(&'static Lib, glib::Object),
    Fake { lock: bool, user: RefCell<Option<String>> },
}

impl Greeter {
    /// LightDM.Greeter(), connected to the daemon (an error there ended the Python greeter)
    pub fn real(lib: &'static Lib) -> Result<Greeter, String> {
        let obj: glib::Object = unsafe { glib::Object::from_glib_full((lib.lightdm_greeter_new)() as *mut glib::gobject_ffi::GObject) };
        let p = obj.as_ptr() as *mut c_void;
        throws(|e| unsafe { (lib.lightdm_greeter_connect_to_daemon_sync)(p, e) })?;
        obj.connect_local("show-prompt", false, |v| {
            let text = v[1].get::<Option<String>>().ok().flatten();
            let ty = unsafe { glib::gobject_ffi::g_value_get_enum(v[2].to_glib_none().0) };
            emit(Signal::Prompt(text, ty));
            None
        });
        obj.connect_local("show-message", false, |v| {
            emit(Signal::Message(v[1].get::<Option<String>>().ok().flatten()));
            None
        });
        obj.connect_local("authentication-complete", false, |_| {
            emit(Signal::Complete);
            None
        });
        Ok(Greeter::Real(lib, obj))
    }

    fn p(&self) -> (&'static Lib, *mut c_void) {
        match self {
            Greeter::Real(l, o) => (l, o.as_ptr() as *mut c_void),
            Greeter::Fake { .. } => unreachable!(),
        }
    }

    pub fn lock_hint(&self) -> bool {
        match self {
            Greeter::Fake { lock, .. } => *lock,
            _ => { let (l, p) = self.p(); unsafe { (l.lightdm_greeter_get_lock_hint)(p) != 0 } }
        }
    }

    pub fn select_user_hint(&self) -> Option<String> {
        match self {
            Greeter::Fake { lock, .. } => lock.then(|| std::env::var_os("USER").map(|v| v.to_string_lossy().into_owned()).unwrap_or_else(|| "user".into())),
            _ => { let (l, p) = self.p(); opt_str(unsafe { (l.lightdm_greeter_get_select_user_hint)(p) }) }
        }
    }

    pub fn hide_users_hint(&self) -> bool {
        match self {
            Greeter::Fake { .. } => false,
            _ => { let (l, p) = self.p(); unsafe { (l.lightdm_greeter_get_hide_users_hint)(p) != 0 } }
        }
    }

    pub fn in_authentication(&self) -> bool {
        match self {
            Greeter::Fake { user, .. } => user.borrow().is_some(),
            _ => { let (l, p) = self.p(); unsafe { (l.lightdm_greeter_get_in_authentication)(p) != 0 } }
        }
    }

    pub fn is_authenticated(&self) -> bool {
        match self {
            Greeter::Fake { .. } => false,
            _ => { let (l, p) = self.p(); unsafe { (l.lightdm_greeter_get_is_authenticated)(p) != 0 } }
        }
    }

    pub fn cancel_authentication(&self) -> Result<(), String> {
        match self {
            Greeter::Fake { user, .. } => { *user.borrow_mut() = None; Ok(()) }
            _ => { let (l, p) = self.p(); throws(|e| unsafe { (l.lightdm_greeter_cancel_authentication)(p, e) }).map(|_| ()) }
        }
    }

    pub fn authenticate(&self, name: &str) -> Result<(), String> {
        match self {
            Greeter::Fake { user, .. } => {
                *user.borrow_mut() = Some(name.to_string());
                glib::timeout_add_local_once(Duration::from_millis(50), || emit(Signal::Prompt(Some("Password: ".into()), 1)));
                Ok(())
            }
            _ => {
                let (l, p) = self.p();
                let n = cstr(name);
                throws(|e| unsafe { (l.lightdm_greeter_authenticate)(p, n.as_ptr(), e) }).map(|_| ())
            }
        }
    }

    pub fn respond(&self, text: &str) -> Result<(), String> {
        match self {
            Greeter::Fake { .. } => {
                glib::timeout_add_local_once(Duration::from_millis(700), || emit(Signal::Complete));
                Ok(())
            }
            _ => {
                let (l, p) = self.p();
                let t = cstr(text);
                throws(|e| unsafe { (l.lightdm_greeter_respond)(p, t.as_ptr(), e) }).map(|_| ())
            }
        }
    }

    /// Err: the error as Python printed it ("domain: message (code)")
    pub fn start_session_sync(&self) -> Result<bool, String> {
        match self {
            Greeter::Fake { .. } => Ok(true),
            _ => {
                let (l, p) = self.p();
                let mut e: *mut glib::ffi::GError = null_mut();
                let ok = unsafe { (l.lightdm_greeter_start_session_sync)(p, std::ptr::null(), &mut e) } != 0;
                if e.is_null() { Ok(ok) } else { Err(gerror(e)) }
            }
        }
    }
}

pub enum User {
    Real(&'static Lib, glib::Object),
    Fake { name: String, real: String },
}

impl User {
    pub fn name(&self) -> String {
        match self {
            User::Fake { name, .. } => name.clone(),
            User::Real(l, o) => opt_str(unsafe { (l.lightdm_user_get_name)(o.as_ptr() as _) }).unwrap_or_default(),
        }
    }
    pub fn display_name(&self) -> String {
        match self {
            User::Fake { real, .. } => real.clone(),
            User::Real(l, o) => opt_str(unsafe { (l.lightdm_user_get_display_name)(o.as_ptr() as _) }).unwrap_or_default(),
        }
    }
    pub fn image(&self) -> Option<String> {
        match self {
            User::Fake { .. } => None,
            User::Real(l, o) => opt_str(unsafe { (l.lightdm_user_get_image)(o.as_ptr() as _) }),
        }
    }
}

/// LightDM.UserList.get_instance().get_users()
pub fn users(lib: &'static Lib) -> Vec<User> {
    let mut out = Vec::new();
    unsafe {
        let mut l = (lib.lightdm_user_list_get_users)((lib.lightdm_user_list_get_instance)());
        while !l.is_null() {
            let o = glib::Object::from_glib_none((*l).data as *mut glib::gobject_ffi::GObject);
            out.push(User::Real(lib, o));
            l = (*l).next;
        }
    }
    out
}

/// The preview's one user: the one running it
pub fn fake_users() -> Vec<User> {
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() {
            crate::py::crash("KeyError: 'getpwuid(): uid not found'");
        }
        let name = CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned();
        let gecos = CStr::from_ptr((*pw).pw_gecos).to_string_lossy().into_owned();
        let real = gecos.split(',').next().unwrap_or("").to_string();
        let real = if real.is_empty() { name.clone() } else { real };
        vec![User::Fake { name, real }]
    }
}

/// Sleep / restart / shut down from the login window (LightDM asks logind)
pub fn power(action: &str) {
    let Some(l) = lib() else {
        eprintln!("power action failed: Namespace LightDM not available");
        return;
    };
    let f = match action {
        "sleep" => l.lightdm_suspend,
        "restart" => l.lightdm_restart,
        _ => l.lightdm_shutdown,
    };
    let mut e: *mut glib::ffi::GError = null_mut();
    unsafe { f(&mut e) };
    if !e.is_null() {
        eprintln!("power action failed: {}", gerror(e));
    }
}
