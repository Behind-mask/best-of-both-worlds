//! The pill at the top of the screen is its own app now: creative-island
//! (https://github.com/Behind-mask/creative-island). When it runs, the volume and brightness
//! levels and the charger, Bluetooth and Wi-Fi messages show there instead of here.
//!
//! It listens on 127.0.0.1:48651: one line of tab-separated fields in, and the reply line
//! "creative-island 1". `level` and `announce` say false when it does not answer (show the
//! popup or banner yourself then).

use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

const PORT: u16 = 48651;
const HELLO: &str = "creative-island 1";

fn send(fields: &[&str]) -> bool {
    let line: Vec<String> = fields.iter().map(|f| f.replace(['\t', '\n', '\r'], " ")).collect();
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, PORT));
    // on this machine: refused at once when nothing listens
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(200)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(500)));
    if writeln!(s, "{}", line.join("\t")).is_err() {
        return false;
    }
    let mut reply = String::new();
    BufReader::new(&s).read_line(&mut reply).is_ok() && reply.trim() == HELLO
}

/// A level bar ("volume" or "brightness", 0-100).
pub fn level(kind: &str, value: f64) -> bool {
    send(&["level", kind, &format!("{}", value.clamp(0.0, 100.0))])
}

/// A short message with an icon (a freedesktop icon name is fine) and a "#rrggbb" colour.
pub fn announce(icon: &str, colour: &str, title: &str, body: &str) -> bool {
    send(&["announce", title, body, icon, colour])
}
