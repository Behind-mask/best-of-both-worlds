//! The key pipes in $XDG_RUNTIME_DIR (volume-hud.fifo, control-center.fifo).
//!
//! Small shell scripts (volume-key, cc-open) write one request per line into a FIFO that an
//! always-running helper reads, which is much faster than starting a program per key press.

use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;

use glib::{ControlFlow, IOCondition};

fn cpath(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}

fn is_fifo(path: &Path) -> bool {
    std::fs::metadata(path).map(|m| m.file_type().is_fifo()).unwrap_or(false)
}

/// Make the FIFO (replacing anything else with that name), open it for reading without
/// blocking, and keep a writer open ourselves so readers never see end-of-file when a
/// writer closes. `on_data` gets each chunk that arrives.
pub fn listen<F: FnMut(&[u8]) + 'static>(path: &Path, mut on_data: F) -> io::Result<()> {
    if path.symlink_metadata().is_ok() && !is_fifo(path) {
        std::fs::remove_file(path)?;
    }
    let c = cpath(path)?;
    if path.symlink_metadata().is_err() && unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // kept open for the life of the program: no EOF when writers close
    let keep = unsafe { libc::open(c.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if keep < 0 {
        let e = io::Error::last_os_error();
        unsafe { libc::close(fd) };
        return Err(e);
    }
    let mut buf = [0u8; 4096];
    glib::source::unix_fd_add_local(fd, IOCondition::IN, move |fd, _| {
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n > 0 {
            on_data(&buf[..n as usize]);
        }
        ControlFlow::Continue
    });
    Ok(())
}

/// Like `listen`, but hands over whole lines (bytes kept until their newline arrives).
pub fn listen_lines<F: FnMut(&str) + 'static>(path: &Path, mut on_line: F) -> io::Result<()> {
    let mut pending: Vec<u8> = Vec::new();
    listen(path, move |data| {
        pending.extend_from_slice(data);
        while let Some(i) = pending.iter().position(|b| *b == b'\n') {
            let line: Vec<u8> = pending.drain(..=i).collect();
            on_line(&String::from_utf8_lossy(&line[..line.len() - 1]));
        }
    })
}

/// Write one line to a FIFO someone is reading. Fails (without waiting) when nobody reads it.
pub fn send_line(path: &Path, line: &str) -> io::Result<()> {
    if !is_fifo(path) {
        return Err(io::ErrorKind::NotFound.into());
    }
    let c = cpath(path)?;
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_WRONLY | libc::O_NONBLOCK | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error()); // ENXIO: no reader
    }
    let data = format!("{line}\n");
    let n = unsafe { libc::write(fd, data.as_ptr().cast(), data.len()) };
    let e = io::Error::last_os_error();
    unsafe { libc::close(fd) };
    if n == data.len() as isize {
        Ok(())
    } else {
        Err(e)
    }
}
