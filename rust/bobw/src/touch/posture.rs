//! Laptop or tablet, from the accelerometer in the screen. This Yoga's firmware never says
//! when it is folded back, so judge by how the screen is held: upright as in a laptop, or
//! sideways, upside down (tent), or leaning back past TILT_IN (held like a tablet, or lying
//! flat). Changes count once they have lasted a second.

use std::path::PathBuf;

/// Screen leaning back this far (degrees): held like a tablet...
const TILT_IN: f64 = 55.0;
/// ...and back to a laptop below this.
const TILT_OUT: f64 = 45.0;
/// Share of gravity across the screen: held sideways.
const SIDEWAYS: f64 = 0.6;

pub struct Posture {
    dev: Option<PathBuf>,
    pub tablet: bool,
    seen: bool,
    since: f64,
}

impl Posture {
    pub fn new() -> Posture {
        let mut dev = None;
        let base = PathBuf::from("/sys/bus/iio/devices");
        let mut names: Vec<String> = std::fs::read_dir(&base)
            .map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        names.sort();
        for name in names {
            let d = base.join(name);
            if let Ok(n) = std::fs::read_to_string(d.join("name")) {
                if n.contains("accel") && d.join("in_accel_z_raw").exists() {
                    dev = Some(d);
                    break;
                }
            }
        }
        Posture { dev, tablet: false, seen: false, since: 0.0 }
    }

    fn read(&self) -> Option<[i64; 3]> {
        let d = self.dev.as_ref()?;
        let mut v = [0i64; 3];
        for (i, a) in ["x", "y", "z"].iter().enumerate() {
            v[i] = std::fs::read_to_string(d.join(format!("in_accel_{a}_raw"))).ok()?.trim().parse().ok()?;
        }
        Some(v)
    }

    pub fn judge(x: f64, y: f64, z: f64, was: bool) -> bool {
        let g = (x * x + y * y + z * z).sqrt();
        if g < 1.0 {
            return was;
        }
        if x.abs() > SIDEWAYS * g || y > SIDEWAYS * g {
            return true; // sideways, or upside down
        }
        let tilt = (-z).atan2(-y).to_degrees(); // 0: upright, 90: flat, face up
        if tilt > TILT_IN {
            return true;
        }
        if tilt < TILT_OUT {
            return false;
        }
        was
    }

    /// Returns true when the posture has just changed (and logs it).
    pub fn poll(&mut self, now: f64) -> bool {
        let Some(v) = self.read() else { return false };
        let seen = Self::judge(v[0] as f64, v[1] as f64, v[2] as f64, self.tablet);
        if seen != self.seen {
            self.seen = seen;
            self.since = now;
        } else if seen != self.tablet && now - self.since >= 1.0 {
            self.tablet = seen;
            super::log(&format!(
                "posture: {} (accel [{}, {}, {}])",
                if seen { "tablet" } else { "laptop" },
                v[0],
                v[1],
                v[2]
            ));
            return true;
        }
        false
    }

    /// A new posture has been seen but has not lasted long enough yet.
    pub fn changing(&self) -> bool {
        self.seen != self.tablet
    }
}
