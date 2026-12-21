//! power-key-watch: shows the macOS-style shut down dialog (`mac-power power`) when the power
//! button is pressed. xfce4-power-manager keeps the power key to itself (its action is set to
//! "do nothing"), so this only listens to the key's raw event, which X sends to everyone.
//! Tiny, 0 % CPU idle. Autostart: ~/.config/autostart/power-key-watch.desktop
//!
//! The same program as the Python `power-key-watch` it replaces.

use std::os::unix::process::CommandExt;
use std::process::Command;
use std::time::{Duration, Instant};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::ConnectionExt as _;
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;

/// XF86PowerOff
const POWER_KEYSYM: u32 = 0x1008_FF2A;

fn die(msg: &str) -> ! {
    eprintln!("power-key-watch: {msg}");
    std::process::exit(1)
}

/// The key that gives `keysym`, as XKeysymToKeycode finds it: the lowest keycode with it in the
/// first column, then the second, and so on.
fn keycode(c: &RustConnection, keysym: u32) -> Option<u8> {
    let s = c.setup();
    let (min, max) = (s.min_keycode, s.max_keycode);
    let map = c.get_keyboard_mapping(min, max - min + 1).ok()?.reply().ok()?;
    let per = map.keysyms_per_keycode as usize;
    (0..per).find_map(|col| {
        (0..=(max - min) as usize).find(|i| map.keysyms[i * per + col] == keysym).map(|i| min + i as u8)
    })
}

fn main() {
    let Ok((c, n)) = RustConnection::connect(None) else { die("no display") };
    let root = c.setup().roots[n].root;
    if c.extension_information(xinput::X11_EXTENSION_NAME).ok().flatten().is_none() {
        die("no XInput");
    }
    // as libXi does: announce XI 2.4, so raw events come even while another client grabs the key
    let _ = c.xinput_xi_query_version(2, 4).ok().and_then(|ck| ck.reply().ok());
    let key = keycode(&c, POWER_KEYSYM).filter(|&k| k != 0).unwrap_or(124);
    let mask = xinput::EventMask { deviceid: xinput::Device::ALL_MASTER.into(), mask: vec![xinput::XIEventMask::RAW_KEY_PRESS] };
    if let Ok(ck) = c.xinput_xi_select_events(root, &[mask]) {
        ck.ignore_error();
    }
    let _ = c.flush();
    let mac_power = format!("{}/.local/bin/mac-power", std::env::var("HOME").unwrap_or_default());

    let mut last: Option<Instant> = None;
    loop {
        let ev = match c.wait_for_event() {
            Ok(ev) => ev,
            Err(_) => die("lost the connection to the X server"),
        };
        let Event::XinputRawKeyPress(raw) = ev else { continue };
        let now = Instant::now();
        if raw.detail == u32::from(key) && last.is_none_or(|t| now - t > Duration::from_secs(1)) {
            last = Some(now);
            let mut cmd = Command::new(&mac_power);
            cmd.arg("power");
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    // the dialog starts with SIGCHLD ignored, as it did from the Python one
                    libc::signal(libc::SIGCHLD, libc::SIG_IGN);
                    Ok(())
                });
            }
            // no zombies from the dialogs; a missing mac-power is skipped (the Python one ended)
            if let Ok(mut child) = cmd.spawn() {
                std::thread::spawn(move || child.wait());
            }
        }
    }
}
