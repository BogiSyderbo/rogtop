//! Zero-allocation sysfs/procfs helpers, persistent fd readers, paths, local time formatting.

use crate::sys;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub type Result<T> = std::result::Result<T, String>;

pub trait Ctx<T> {
    fn ctx(self, msg: &str) -> Result<T>;
}

impl<T, E: std::fmt::Display> Ctx<T> for std::result::Result<T, E> {
    fn ctx(self, msg: &str) -> Result<T> {
        self.map_err(|e| format!("{msg}: {e}"))
    }
}

/// Trim ASCII whitespace and trailing NUL bytes from a byte slice.
pub fn trim_bytes(mut b: &[u8]) -> &[u8] {
    while let Some(&c) = b.first() {
        if c.is_ascii_whitespace() || c == 0 {
            b = &b[1..];
        } else {
            break;
        }
    }
    while let Some(&c) = b.last() {
        if c.is_ascii_whitespace() || c == 0 {
            b = &b[..b.len() - 1];
        } else {
            break;
        }
    }
    b
}

/// Fast ASCII integer parser directly on bytes (zero UTF-8 validation or String alloc).
pub fn parse_i64_bytes(b: &[u8]) -> Option<i64> {
    let b = trim_bytes(b);
    if b.is_empty() {
        return None;
    }
    let (neg, digits) = if b[0] == b'-' {
        (true, &b[1..])
    } else if b[0] == b'+' {
        (false, &b[1..])
    } else {
        (false, b)
    };
    if digits.is_empty() {
        return None;
    }
    let mut val: i64 = 0;
    for &c in digits {
        if !c.is_ascii_digit() {
            return None;
        }
        val = val.checked_mul(10)?.checked_add((c - b'0') as i64)?;
    }
    Some(if neg { -val } else { val })
}

/// Single open+read+close into a caller-provided stack buffer (zero heap allocations).
pub fn read_small<P: AsRef<Path>>(p: P, buf: &mut [u8]) -> Option<&[u8]> {
    let mut f = File::open(p).ok()?;
    let n = f.read(buf).ok()?;
    Some(trim_bytes(&buf[..n]))
}

pub fn read_bytes_buf<P: AsRef<Path>>(p: P, buf: &mut [u8]) -> Option<usize> {
    let mut f = File::open(p).ok()?;
    f.read(buf).ok()
}

pub fn read_str<P: AsRef<Path>>(p: P) -> Option<String> {
    let mut buf = [0u8; 256];
    let mut f = File::open(p).ok()?;
    let n = f.read(&mut buf).ok()?;
    if n < buf.len() {
        let s = trim_bytes(&buf[..n]);
        return Some(String::from_utf8_lossy(s).into_owned());
    }
    let mut all = Vec::from(&buf[..n]);
    let _ = f.read_to_end(&mut all);
    let s = trim_bytes(&all);
    Some(String::from_utf8_lossy(s).into_owned())
}

pub fn read_i64<P: AsRef<Path>>(p: P) -> Option<i64> {
    let mut buf = [0u8; 64];
    parse_i64_bytes(read_small(p, &mut buf)?)
}

/// millidegree / millivolt style value -> unit / 1000
pub fn read_milli<P: AsRef<Path>>(p: P) -> Option<f64> {
    read_i64(p).map(|v| v as f64 / 1000.0)
}

/// micro-unit value (µW, µV, µWh) -> unit
pub fn read_micro<P: AsRef<Path>>(p: P) -> Option<f64> {
    read_i64(p).map(|v| v as f64 / 1_000_000.0)
}

pub fn read_hex<P: AsRef<Path>>(p: P) -> Option<u32> {
    let mut buf = [0u8; 32];
    let b = read_small(p, &mut buf)?;
    let s = std::str::from_utf8(b).ok()?;
    u32::from_str_radix(s.trim_start_matches("0x"), 16).ok()
}

/// Persistent read-only fd for always-on procfs/sysfs nodes; reads via `pread(fd, buf, len, 0)`.
pub struct OpenFile(File);

impl OpenFile {
    pub fn open<P: AsRef<Path>>(p: P) -> Option<Self> {
        File::open(p).ok().map(OpenFile)
    }

    pub fn pread_raw<'a>(&self, buf: &'a mut [u8]) -> Option<&'a [u8]> {
        let n = sys::pread_zero(self.0.as_raw_fd(), buf)?;
        Some(&buf[..n])
    }

    pub fn pread_trimmed<'a>(&self, buf: &'a mut [u8]) -> Option<&'a [u8]> {
        Some(trim_bytes(self.pread_raw(buf)?))
    }

    pub fn pread_i64(&self) -> Option<i64> {
        let mut buf = [0u8; 64];
        parse_i64_bytes(self.pread_trimmed(&mut buf)?)
    }

    pub fn pread_milli(&self) -> Option<f64> {
        self.pread_i64().map(|v| v as f64 / 1000.0)
    }

    pub fn pread_micro(&self) -> Option<f64> {
        self.pread_i64().map(|v| v as f64 / 1_000_000.0)
    }

    pub fn pread_str(&self) -> Option<String> {
        let mut buf = [0u8; 128];
        let b = self.pread_trimmed(&mut buf)?;
        Some(String::from_utf8_lossy(b).into_owned())
    }
}

fn env_dir(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() && Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => {
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("/tmp"));
            home.join(fallback)
        }
    }
}

/// $XDG_STATE_HOME/rogtop (default ~/.local/state/rogtop): where the logger writes.
pub fn default_log_dir() -> PathBuf {
    env_dir("XDG_STATE_HOME", ".local/state").join("rogtop")
}

pub fn config_home() -> PathBuf {
    env_dir("XDG_CONFIG_HOME", ".config")
}

/// Current boot id as journald prints it (32 hex chars, no dashes).
pub fn boot_id() -> String {
    read_str("/proc/sys/kernel/random/boot_id")
        .unwrap_or_default()
        .replace('-', "")
}

/// Boot time (unix seconds) from /proc/stat btime.
pub fn boot_time_unix() -> Option<i64> {
    let s = fs::read_to_string("/proc/stat").ok()?;
    s.lines()
        .find_map(|l| l.strip_prefix("btime "))
        .and_then(|v| v.trim().parse().ok())
}

pub fn uptime_s() -> f64 {
    let mut buf = [0u8; 64];
    let Some(b) = read_small("/proc/uptime", &mut buf) else {
        return 0.0;
    };
    std::str::from_utf8(b)
        .ok()
        .and_then(|s| s.split_whitespace().next())
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0)
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn now_s() -> f64 {
    now_ms() as f64 / 1000.0
}

/// Compact duration: 45s, 5m12s, 1h23m, 3d04h.
pub fn fmt_dur(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "?".into();
    }
    let s = secs as u64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else if s < 86400 {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    } else {
        format!("{}d{:02}h", s / 86400, (s % 86400) / 3600)
    }
}

pub fn fmt_hms(unix_s: f64) -> String {
    match sys::localtime(unix_s.floor() as i64) {
        Some(t) => format!("{:02}:{:02}:{:02}", t.hour, t.min, t.sec),
        None => "?".into(),
    }
}

pub fn fmt_ymd_hms(unix_s: f64) -> String {
    match sys::localtime(unix_s.floor() as i64) {
        Some(t) => format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            t.year, t.mon, t.day, t.hour, t.min, t.sec
        ),
        None => "?".into(),
    }
}

pub fn fmt_md_hms(unix_s: f64) -> String {
    match sys::localtime(unix_s.floor() as i64) {
        Some(t) => format!(
            "{:02}-{:02} {:02}:{:02}:{:02}",
            t.mon, t.day, t.hour, t.min, t.sec
        ),
        None => "?".into(),
    }
}

pub fn fmt_iso(unix_s: f64) -> String {
    match sys::localtime(unix_s.floor() as i64) {
        Some(t) => {
            let sign = if t.gmtoff < 0 { '-' } else { '+' };
            let off = t.gmtoff.unsigned_abs();
            format!(
                "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}{sign}{:02}{:02}",
                t.year,
                t.mon,
                t.day,
                t.hour,
                t.min,
                t.sec,
                off / 3600,
                (off % 3600) / 60
            )
        }
        None => "?".into(),
    }
}

pub fn fmt_file_ts(unix_s: i64) -> String {
    match sys::localtime(unix_s) {
        Some(t) => format!(
            "{:04}{:02}{:02}-{:02}{:02}{:02}",
            t.year, t.mon, t.day, t.hour, t.min, t.sec
        ),
        None => "00000000-000000".into(),
    }
}

pub fn write_hms_ms(out: &mut String, ts_ms: i64) {
    let secs = ts_ms.div_euclid(1000);
    let ms = ts_ms.rem_euclid(1000);
    match sys::localtime(secs) {
        Some(t) => {
            let _ = write!(out, "{:02}:{:02}:{:02}.{:03}", t.hour, t.min, t.sec, ms);
        }
        None => out.push('?'),
    }
}

/// Append Option<f64> with fixed precision (nothing when missing).
pub fn write_csv_f(out: &mut String, v: Option<f64>, prec: usize) {
    if let Some(x) = v
        && x.is_finite()
    {
        let _ = write!(out, "{x:.prec$}");
    }
}

pub fn human_bytes(b: u64) -> String {
    let b = b as f64;
    if b >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} GiB", b / (1024.0 * 1024.0 * 1024.0))
    } else if b >= 1024.0 * 1024.0 {
        format!("{:.1} MiB", b / (1024.0 * 1024.0))
    } else if b >= 1024.0 {
        format!("{:.0} KiB", b / 1024.0)
    } else {
        format!("{b:.0} B")
    }
}

/// Tiny insertion sort for small sysfs/boot lists (avoids instantiating multiple 8 KB driftsorts).
pub fn small_sort_by<T>(v: &mut [T], mut cmp: impl FnMut(&T, &T) -> std::cmp::Ordering) {
    for i in 1..v.len() {
        let mut j = i;
        while j > 0 && cmp(&v[j], &v[j - 1]) == std::cmp::Ordering::Less {
            v.swap(j, j - 1);
            j -= 1;
        }
    }
}
