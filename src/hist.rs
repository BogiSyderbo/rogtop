//! Compact time-series points for charts, built from live samples or logger CSV files.

use crate::sample::{GpuState, Sample};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Clone, Debug, Default)]
pub struct HistPoint {
    /// unix seconds
    pub t: f64,
    pub tctl: Option<f32>,
    pub core_tmax: Option<f32>,
    pub acpi: Option<f32>,
    pub junction: Option<f32>,
    pub edge: Option<f32>,
    pub mem: Option<f32>,
    pub igpu: Option<f32>,
    pub apu_w: Option<f32>,
    pub dgpu_w: Option<f32>,
    pub fan_cpu: Option<f32>,
    pub fan_gpu: Option<f32>,
    pub cpu_util: Option<f32>,
    pub dgpu_busy: Option<f32>,
    pub dgpu_sclk: Option<f32>,
    pub bat_w: Option<f32>,
    pub dgpu_state: GpuState,
    pub dgpu_throttle: String,
    pub apu_throttle: String,
    pub profile: String,
    pub ac: Option<bool>,
}

fn f32o(v: Option<f64>) -> Option<f32> {
    v.map(|x| x as f32)
}

impl HistPoint {
    pub fn from_sample(s: &Sample) -> HistPoint {
        let dg = s.dgpu_active();
        HistPoint {
            t: s.ts_ms as f64 / 1000.0,
            tctl: f32o(s.cpu.tctl),
            core_tmax: f32o(s.apu.as_ref().and_then(|a| a.core_tmax())),
            acpi: f32o(s.acpi_temp),
            junction: f32o(dg.and_then(|g| g.junction)),
            edge: f32o(dg.and_then(|g| g.edge)),
            mem: f32o(dg.and_then(|g| g.mem)),
            igpu: f32o(s.igpu.as_ref().and_then(|g| g.edge)),
            apu_w: f32o(
                s.apu
                    .as_ref()
                    .and_then(|a| a.socket_w)
                    .or(s.igpu.as_ref().and_then(|g| g.power_w)),
            ),
            dgpu_w: f32o(dg.and_then(|g| g.power_w)),
            fan_cpu: s.fan_cpu.map(|v| v as f32),
            fan_gpu: s.fan_gpu.map(|v| v as f32),
            cpu_util: f32o(s.cpu.util),
            dgpu_busy: f32o(dg.and_then(|g| g.busy)),
            dgpu_sclk: f32o(dg.and_then(|g| g.sclk)),
            bat_w: f32o(s.power.bat_w),
            dgpu_state: s.dgpu.as_ref().map(|g| g.state).unwrap_or_default(),
            dgpu_throttle: dg
                .filter(|g| !g.throttle.is_empty())
                .map(|g| g.throttle.join("|"))
                .unwrap_or_default(),
            apu_throttle: if s.apu_throttle.is_empty() {
                String::new()
            } else {
                s.apu_throttle.join("|")
            },
            profile: s.profile.clone().unwrap_or_default(),
            ac: s.power.ac_online,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct LogTail {
    pub rows: Vec<HistPoint>,
    /// last "# start" / "# stop" marker seen in the parsed region
    pub last_marker: Option<String>,
    /// the file ends with a "# stop" marker (logger got SIGTERM = orderly shutdown)
    pub ended_with_stop: bool,
}

const TAIL_BYTES: u64 = 3 * 1024 * 1024;

#[derive(Default)]
struct ColIdx {
    ts_ms: Option<usize>,
    cpu_tctl: Option<usize>,
    cpu_core_tmax: Option<usize>,
    cpu_acpi: Option<usize>,
    dgpu_junction: Option<usize>,
    dgpu_edge: Option<usize>,
    dgpu_mem: Option<usize>,
    igpu_edge: Option<usize>,
    apu_w: Option<usize>,
    dgpu_w: Option<usize>,
    fan_cpu: Option<usize>,
    fan_gpu: Option<usize>,
    cpu_util: Option<usize>,
    dgpu_busy: Option<usize>,
    dgpu_sclk: Option<usize>,
    bat_w: Option<usize>,
    dgpu_state: Option<usize>,
    dgpu_throttle: Option<usize>,
    apu_throttle: Option<usize>,
    profile: Option<usize>,
    ac: Option<usize>,
}

/// Parse the last `max_secs` seconds of a logger CSV.
pub fn parse_log_tail(path: &Path, max_secs: f64) -> std::io::Result<LogTail> {
    let mut f = File::open(path)?;
    let len = f.metadata()?.len();
    let mut head = vec![0u8; 8192.min(len as usize)];
    f.read_exact(&mut head)?;
    let head = String::from_utf8_lossy(&head);
    let mut ci = ColIdx::default();
    if let Some(hdr) = head.lines().find(|l| l.starts_with("ts_ms,")) {
        for (i, c) in hdr.split(',').enumerate() {
            match c {
                "ts_ms" => ci.ts_ms = Some(i),
                "cpu_tctl" => ci.cpu_tctl = Some(i),
                "cpu_core_tmax" => ci.cpu_core_tmax = Some(i),
                "cpu_acpi" => ci.cpu_acpi = Some(i),
                "dgpu_junction" => ci.dgpu_junction = Some(i),
                "dgpu_edge" => ci.dgpu_edge = Some(i),
                "dgpu_mem" => ci.dgpu_mem = Some(i),
                "igpu_edge" => ci.igpu_edge = Some(i),
                "apu_w" => ci.apu_w = Some(i),
                "dgpu_w" => ci.dgpu_w = Some(i),
                "fan_cpu" => ci.fan_cpu = Some(i),
                "fan_gpu" => ci.fan_gpu = Some(i),
                "cpu_util" => ci.cpu_util = Some(i),
                "dgpu_busy" => ci.dgpu_busy = Some(i),
                "dgpu_sclk" => ci.dgpu_sclk = Some(i),
                "bat_w" => ci.bat_w = Some(i),
                "dgpu_state" => ci.dgpu_state = Some(i),
                "dgpu_throttle" => ci.dgpu_throttle = Some(i),
                "apu_throttle" => ci.apu_throttle = Some(i),
                "profile" => ci.profile = Some(i),
                "ac" => ci.ac = Some(i),
                _ => {}
            }
        }
    }

    let start = len.saturating_sub(TAIL_BYTES);
    f.seek(SeekFrom::Start(start))?;
    let mut buf = Vec::with_capacity((len - start) as usize);
    f.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines();
    if start > 0 {
        lines.next(); // partial line
    }
    let mut out = LogTail::default();
    let mut fields: Vec<&str> = Vec::with_capacity(40);
    for l in lines {
        if let Some(m) = l.strip_prefix("# ") {
            if m.starts_with("start") || m.starts_with("stop") {
                out.last_marker = Some(m.to_string());
                out.ended_with_stop = m.starts_with("stop");
            }
            continue;
        }
        if !l.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
            continue;
        }
        fields.clear();
        fields.extend(l.split(','));
        let get = |idx: Option<usize>| idx.and_then(|i| fields.get(i)).copied().unwrap_or("");
        let num = |idx: Option<usize>| {
            let s = get(idx);
            if s.is_empty() {
                None
            } else {
                s.parse::<f32>().ok()
            }
        };
        let Some(ts) = get(ci.ts_ms).parse::<f64>().ok() else {
            continue;
        };
        out.ended_with_stop = false;
        let dg_thr = get(ci.dgpu_throttle);
        let apu_thr = get(ci.apu_throttle);
        let prof = get(ci.profile);
        out.rows.push(HistPoint {
            t: ts / 1000.0,
            tctl: num(ci.cpu_tctl),
            core_tmax: num(ci.cpu_core_tmax),
            acpi: num(ci.cpu_acpi),
            junction: num(ci.dgpu_junction),
            edge: num(ci.dgpu_edge),
            mem: num(ci.dgpu_mem),
            igpu: num(ci.igpu_edge),
            apu_w: num(ci.apu_w),
            dgpu_w: num(ci.dgpu_w),
            fan_cpu: num(ci.fan_cpu),
            fan_gpu: num(ci.fan_gpu),
            cpu_util: num(ci.cpu_util),
            dgpu_busy: num(ci.dgpu_busy),
            dgpu_sclk: num(ci.dgpu_sclk),
            bat_w: num(ci.bat_w),
            dgpu_state: GpuState::from_str_lossy(get(ci.dgpu_state)),
            dgpu_throttle: if dg_thr.is_empty() {
                String::new()
            } else {
                dg_thr.to_string()
            },
            apu_throttle: if apu_thr.is_empty() {
                String::new()
            } else {
                apu_thr.to_string()
            },
            profile: if prof.is_empty() {
                String::new()
            } else {
                prof.to_string()
            },
            ac: match get(ci.ac) {
                "1" => Some(true),
                "0" => Some(false),
                _ => None,
            },
        });
    }
    if let Some(last) = out.rows.last().map(|r| r.t) {
        let cut = last - max_secs;
        out.rows.retain(|r| r.t >= cut);
    }
    Ok(out)
}

/// max of a field over points with t >= since
pub fn max_since(
    rows: &[HistPoint],
    since: f64,
    f: impl Fn(&HistPoint) -> Option<f32>,
) -> Option<f32> {
    rows.iter()
        .filter(|r| r.t >= since)
        .filter_map(f)
        .reduce(f32::max)
}
