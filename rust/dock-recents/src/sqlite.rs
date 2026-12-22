//! One value out of an SQLite database, through the system's libsqlite3 (what Python's
//! sqlite3 module uses), loaded only when VS Code's history is asked for.

use std::ffi::{c_char, c_int, c_void, CStr, CString};

pub enum Cell {
    Text(Vec<u8>),
    Blob(Vec<u8>),
    Other(&'static str),
}

type Db = *mut c_void;
type Stmt = *mut c_void;

const SQLITE_OPEN_READWRITE: c_int = 0x2;
const SQLITE_OPEN_CREATE: c_int = 0x4;
const SQLITE_OPEN_URI: c_int = 0x40;
const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;

struct Lib(*mut c_void);

impl Lib {
    fn f<T: Copy>(&self, name: &str) -> Result<T, String> {
        let n = CString::new(name).unwrap();
        let p = unsafe { libc::dlsym(self.0, n.as_ptr()) };
        if p.is_null() {
            return Err(format!("libsqlite3 has no {name}"));
        }
        Ok(unsafe { std::mem::transmute_copy::<*mut c_void, T>(&p) })
    }
}

/// The first column of the first row `sql` gives, None if there is no row. Opened as Python's
/// `sqlite3.connect(uri, uri=True, timeout=0.3)` opens it.
pub fn query_one(uri: &str, sql: &str) -> Result<Option<Cell>, String> {
    let h = unsafe { libc::dlopen(c"libsqlite3.so.0".as_ptr(), libc::RTLD_NOW) };
    if h.is_null() {
        return Err("libsqlite3.so.0 not found".into());
    }
    let lib = Lib(h);
    let open: extern "C" fn(*const c_char, *mut Db, c_int, *const c_char) -> c_int = lib.f("sqlite3_open_v2")?;
    let busy: extern "C" fn(Db, c_int) -> c_int = lib.f("sqlite3_busy_timeout")?;
    let errmsg: extern "C" fn(Db) -> *const c_char = lib.f("sqlite3_errmsg")?;
    let prepare: extern "C" fn(Db, *const c_char, c_int, *mut Stmt, *mut *const c_char) -> c_int = lib.f("sqlite3_prepare_v2")?;
    let step: extern "C" fn(Stmt) -> c_int = lib.f("sqlite3_step")?;
    let ctype: extern "C" fn(Stmt, c_int) -> c_int = lib.f("sqlite3_column_type")?;
    let blob: extern "C" fn(Stmt, c_int) -> *const c_void = lib.f("sqlite3_column_blob")?;
    let text: extern "C" fn(Stmt, c_int) -> *const u8 = lib.f("sqlite3_column_text")?;
    let bytes: extern "C" fn(Stmt, c_int) -> c_int = lib.f("sqlite3_column_bytes")?;
    let finalize: extern "C" fn(Stmt) -> c_int = lib.f("sqlite3_finalize")?;
    let close: extern "C" fn(Db) -> c_int = lib.f("sqlite3_close_v2")?;

    let u = CString::new(uri).map_err(|_| "embedded null character".to_string())?;
    let q = CString::new(sql).unwrap();
    let mut db: Db = std::ptr::null_mut();
    let msg = |db: Db| unsafe { CStr::from_ptr(errmsg(db)) }.to_string_lossy().into_owned();
    if open(u.as_ptr(), &mut db, SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE | SQLITE_OPEN_URI, std::ptr::null()) != 0 {
        let m = if db.is_null() { "unable to open database file".into() } else { msg(db) };
        close(db);
        return Err(m);
    }
    busy(db, 300);
    let mut st: Stmt = std::ptr::null_mut();
    if prepare(db, q.as_ptr(), -1, &mut st, std::ptr::null_mut()) != 0 {
        let m = msg(db);
        close(db);
        return Err(m);
    }
    let out = match step(st) {
        SQLITE_ROW => {
            let n = bytes(st, 0).max(0) as usize;
            let copy = |p: *const u8| if p.is_null() || n == 0 { Vec::new() } else { unsafe { std::slice::from_raw_parts(p, n) }.to_vec() };
            Ok(Some(match ctype(st, 0) {
                3 => Cell::Text(copy(text(st, 0))),
                4 => Cell::Blob(copy(blob(st, 0) as *const u8)),
                1 => Cell::Other("int"),
                2 => Cell::Other("float"),
                _ => Cell::Other("NoneType"),
            }))
        }
        SQLITE_DONE => Ok(None),
        _ => Err(msg(db)),
    };
    finalize(st);
    close(db);
    out
}
