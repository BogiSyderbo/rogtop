//! Zero-allocation CPU utilisation (/proc/stat deltas), frequencies, load, memory, uptime.

use crate::util::*;

pub struct ProcReader {
    stat_fd: Option<OpenFile>,
    load_fd: Option<OpenFile>,
    mem_fd: Option<OpenFile>,
    uptime_fd: Option<OpenFile>,
    freq_fds: Vec<Option<OpenFile>>,
    /// (total, idle) jiffies; index 0 = aggregate, 1.. = cpuN
    prev: Vec<(u64, u64)>,
    cur: Vec<(u64, u64)>,
    stat_buf: Vec<u8>,
}

impl ProcReader {
    pub fn new(ncpu: usize) -> Self {
        let freq_fds = (0..ncpu)
            .map(|c| {
                OpenFile::open(format!(
                    "/sys/devices/system/cpu/cpu{c}/cpufreq/scaling_cur_freq"
                ))
            })
            .collect();
        ProcReader {
            stat_fd: OpenFile::open("/proc/stat"),
            load_fd: OpenFile::open("/proc/loadavg"),
            mem_fd: OpenFile::open("/proc/meminfo"),
            uptime_fd: OpenFile::open("/proc/uptime"),
            freq_fds,
            prev: Vec::with_capacity(ncpu + 1),
            cur: Vec::with_capacity(ncpu + 1),
            stat_buf: vec![0u8; 4096],
        }
    }

    pub fn uptime_s(&self) -> f64 {
        let mut buf = [0u8; 64];
        let Some(f) = &self.uptime_fd else {
            return uptime_s();
        };
        let Some(b) = f.pread_trimmed(&mut buf) else {
            return 0.0;
        };
        std::str::from_utf8(b)
            .ok()
            .and_then(|s| s.split_whitespace().next())
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0)
    }

    /// Parse `/proc/stat` cpu lines without allocating per line.
    pub fn sample_cpu(&mut self, out_per_cpu: &mut Vec<f64>) -> Option<f64> {
        out_per_cpu.clear();
        self.cur.clear();
        let Some(fd) = &self.stat_fd else {
            return None;
        };
        let raw = fd.pread_raw(&mut self.stat_buf)?;
        let Ok(s) = std::str::from_utf8(raw) else {
            return None;
        };
        for l in s.lines() {
            if !l.starts_with("cpu") {
                break;
            }
            let mut total = 0u64;
            let mut idle = 0u64;
            for (idx, tok) in l.split_whitespace().skip(1).take(8).enumerate() {
                let v = parse_i64_bytes(tok.as_bytes()).unwrap_or(0).max(0) as u64;
                total += v;
                if idx == 3 || idx == 4 {
                    idle += v;
                }
            }
            self.cur.push((total, idle));
        }
        if self.prev.len() != self.cur.len() {
            self.prev.clear();
            self.prev.extend_from_slice(&self.cur);
            return None;
        }
        let mut agg = None;
        for (i, (&(t, id), &(pt, pid))) in self.cur.iter().zip(&self.prev).enumerate() {
            let dt = t.saturating_sub(pt) as f64;
            let di = id.saturating_sub(pid) as f64;
            let u = if dt <= 0.0 {
                0.0
            } else {
                (100.0 * (1.0 - di / dt)).clamp(0.0, 100.0)
            };
            if i == 0 {
                agg = Some(u);
            } else {
                out_per_cpu.push(u);
            }
        }
        self.prev.clear();
        self.prev.extend_from_slice(&self.cur);
        agg
    }

    pub fn freqs_mhz(&self, out: &mut Vec<f64>) {
        out.clear();
        for f in &self.freq_fds {
            let khz = f.as_ref().and_then(OpenFile::pread_i64).unwrap_or(0);
            out.push(khz as f64 / 1000.0);
        }
    }

    pub fn loadavg(&self) -> [f64; 3] {
        let mut buf = [0u8; 64];
        let b = match &self.load_fd {
            Some(f) => f.pread_trimmed(&mut buf),
            None => None,
        };
        let Some(s) = b.and_then(|b| std::str::from_utf8(b).ok()) else {
            return [0.0; 3];
        };
        let mut it = s.split_whitespace().map(|v| v.parse().unwrap_or(0.0));
        [
            it.next().unwrap_or(0.0),
            it.next().unwrap_or(0.0),
            it.next().unwrap_or(0.0),
        ]
    }

    /// (MemTotal, MemAvailable) in kB, single pass over first 1 KiB.
    pub fn meminfo(&self) -> (u64, u64) {
        let mut buf = [0u8; 1024];
        let Some(f) = &self.mem_fd else {
            return meminfo_once();
        };
        let Some(raw) = f.pread_raw(&mut buf) else {
            return (0, 0);
        };
        parse_meminfo(raw)
    }
}

pub fn meminfo_once() -> (u64, u64) {
    let mut buf = [0u8; 1024];
    let Some(n) = read_bytes_buf("/proc/meminfo", &mut buf) else {
        return (0, 0);
    };
    parse_meminfo(&buf[..n])
}

fn parse_meminfo(raw: &[u8]) -> (u64, u64) {
    let Ok(s) = std::str::from_utf8(raw) else {
        return (0, 0);
    };
    let mut total = None;
    let mut avail = None;
    for l in s.lines() {
        if let Some(r) = l.strip_prefix("MemTotal:") {
            total = parse_kb(r);
        } else if let Some(r) = l.strip_prefix("MemAvailable:") {
            avail = parse_kb(r);
        }
        if total.is_some() && avail.is_some() {
            break;
        }
    }
    (total.unwrap_or(0), avail.unwrap_or(0))
}

fn parse_kb(s: &str) -> Option<u64> {
    let tok = s.split_whitespace().next()?;
    parse_i64_bytes(tok.as_bytes()).map(|v| v.max(0) as u64)
}
