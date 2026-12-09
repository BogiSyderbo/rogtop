//! Background telemetry logger (run by the systemd user service).
//!
//! One CSV per boot: <state_dir>/<boot-time>_<boot-id>.csv. A restart within the same boot
//! appends to the same file. Every row is written straight to the page cache (survives any
//! orderly shutdown, including the amdgpu SW CTF poweroff). fdatasync() runs every sample
//! while the machine is hot or loaded, and every `idle_sync_s` otherwise, so a hard reset under
//! load loses at most ~1 s.

use crate::sample::{GpuState, Sample, Sampler};
use crate::sys;
use crate::util::*;
use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub const COLUMNS: &[&str] = &[
    "ts_ms",
    "time",
    "uptime_s",
    "profile",
    "ac",
    "bat_pct",
    "bat_w",
    "cpu_tctl",
    "cpu_acpi",
    "cpu_util",
    "cpu_mhz_avg",
    "cpu_mhz_max",
    "cpu_core_tmax",
    "apu_w",
    "apu_throttle",
    "igpu_edge",
    "igpu_busy",
    "igpu_sclk",
    "dgpu_state",
    "dgpu_edge",
    "dgpu_junction",
    "dgpu_mem",
    "dgpu_w",
    "dgpu_cap_w",
    "dgpu_sclk",
    "dgpu_mclk",
    "dgpu_busy",
    "dgpu_vdd_mv",
    "dgpu_throttle",
    "fan_cpu",
    "fan_gpu",
    "nvme",
    "wifi",
    "load1",
    "mem_used_pct",
];

fn write_joined(out: &mut String, items: &[&str]) {
    for (i, s) in items.iter().enumerate() {
        if i > 0 {
            out.push('|');
        }
        out.push_str(s);
    }
}

/// Format one CSV row directly into `out` (zero heap allocations after warmup).
pub fn write_row(out: &mut String, s: &Sample) {
    out.clear();
    let c = &s.cpu;
    let mhz_avg = (!c.mhz.is_empty()).then(|| c.mhz.iter().sum::<f64>() / c.mhz.len() as f64);
    let mhz_max = c.mhz.iter().copied().reduce(f64::max);
    let ig = s.igpu.as_ref();
    let dg = s.dgpu.as_ref();
    let dga = s.dgpu_active();
    let mem_used =
        (c.mem_total_kb > 0).then(|| 100.0 * (1.0 - c.mem_avail_kb as f64 / c.mem_total_kb as f64));

    let _ = write!(out, "{},", s.ts_ms);
    write_hms_ms(out, s.ts_ms);
    let _ = write!(out, ",{:.1},", s.uptime_s);
    if let Some(p) = &s.profile {
        out.push_str(p);
    }
    out.push(',');
    if let Some(a) = s.power.ac_online {
        out.push(if a { '1' } else { '0' });
    }
    out.push(',');
    write_csv_f(out, s.power.bat_pct, 0);
    out.push(',');
    write_csv_f(out, s.power.bat_w, 1);
    out.push(',');
    write_csv_f(out, c.tctl, 1);
    out.push(',');
    write_csv_f(out, s.acpi_temp, 1);
    out.push(',');
    write_csv_f(out, c.util, 1);
    out.push(',');
    write_csv_f(out, mhz_avg, 0);
    out.push(',');
    write_csv_f(out, mhz_max, 0);
    out.push(',');
    write_csv_f(out, s.apu.as_ref().and_then(|a| a.core_tmax()), 2);
    out.push(',');
    write_csv_f(
        out,
        s.apu
            .as_ref()
            .and_then(|a| a.socket_w)
            .or(ig.and_then(|g| g.power_w)),
        2,
    );
    out.push(',');
    write_joined(out, &s.apu_throttle);
    out.push(',');
    write_csv_f(out, ig.and_then(|g| g.edge), 1);
    out.push(',');
    write_csv_f(out, ig.and_then(|g| g.busy), 0);
    out.push(',');
    write_csv_f(out, ig.and_then(|g| g.sclk), 0);
    out.push(',');
    if let Some(g) = dg {
        out.push_str(g.state.as_str());
    }
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.edge), 1);
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.junction), 1);
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.mem), 1);
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.power_w), 1);
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.cap_w), 0);
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.sclk), 0);
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.mclk), 0);
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.busy), 0);
    out.push(',');
    write_csv_f(out, dga.and_then(|g| g.vdd_mv), 0);
    out.push(',');
    if let Some(g) = dga {
        write_joined(out, &g.throttle);
    }
    out.push(',');
    if let Some(v) = s.fan_cpu {
        let _ = write!(out, "{v}");
    }
    out.push(',');
    if let Some(v) = s.fan_gpu {
        let _ = write!(out, "{v}");
    }
    out.push(',');
    write_csv_f(out, s.nvme_temp, 1);
    out.push(',');
    write_csv_f(out, s.wifi_temp, 1);
    let _ = write!(out, ",{:.2},", c.load[0]);
    write_csv_f(out, mem_used, 1);
    out.push('\n');
}

/// Machine is hot or under load: sync every sample.
fn is_hot(s: &Sample) -> bool {
    let d = s.dgpu.as_ref().filter(|g| g.state == GpuState::Active);
    d.and_then(|g| g.junction).is_some_and(|t| t >= 75.0)
        || d.and_then(|g| g.edge).is_some_and(|t| t >= 70.0)
        || d.and_then(|g| g.busy).is_some_and(|b| b >= 20.0)
        || d.and_then(|g| g.power_w).is_some_and(|w| w >= 30.0)
        || s.cpu.tctl.is_some_and(|t| t >= 80.0)
        || s.apu
            .as_ref()
            .and_then(|a| a.socket_w)
            .is_some_and(|w| w >= 30.0)
}

pub fn find_log_for_boot(dir: &Path, boot_id: &str) -> Option<PathBuf> {
    let suffix = format!("_{boot_id}.csv");
    fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with(&suffix))
        })
}

fn log_path(dir: &Path, boot_id: &str) -> PathBuf {
    find_log_for_boot(dir, boot_id).unwrap_or_else(|| {
        let bt = boot_time_unix().unwrap_or(0);
        dir.join(format!("{}_{boot_id}.csv", fmt_file_ts(bt)))
    })
}

/// Delete logs older than `days`, and the oldest ones beyond `max_bytes` in total.
fn cleanup(dir: &Path, days: u64, max_bytes: u64, keep: &Path) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("csv") || p == keep {
                return None;
            }
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), p))
        })
        .collect();
    small_sort_by(&mut files, |a, b| a.cmp(b)); // oldest first
    let cutoff = SystemTime::now() - Duration::from_secs(days * 86400);
    let mut total: u64 =
        files.iter().map(|f| f.1).sum::<u64>() + fs::metadata(keep).map(|m| m.len()).unwrap_or(0);
    for (mtime, len, p) in files {
        if (mtime < cutoff || total > max_bytes) && fs::remove_file(&p).is_ok() {
            eprintln!("rogtop logger: retention removed {}", p.display());
            total = total.saturating_sub(len);
        }
    }
}

pub struct LogOpts {
    pub interval_ms: u64,
    pub dir: PathBuf,
    pub retention_days: u64,
    pub max_mb: u64,
    pub idle_sync_s: u64,
}

pub fn run(opts: LogOpts) -> Result<()> {
    fs::create_dir_all(&opts.dir).ctx(&format!("creating {}", opts.dir.display()))?;
    sys::install_stop_handlers();

    let boot = boot_id();
    let path = log_path(&opts.dir, &boot);
    let mut f: File = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ctx(&format!("opening {}", path.display()))?;
    let mut sampler = Sampler::new();
    sampler.collect_statics = false; // logger never reads firmware attributes or fan curves
    if f.metadata().ctx("stat log")?.len() == 0 {
        let hw = &sampler.hw;
        writeln!(
            f,
            "# rogtop-log v1 boot_id={boot} host={} product={} kernel={}",
            hw.hostname,
            hw.product.replace(' ', "_"),
            hw.kernel
        )
        .ctx("write header")?;
        writeln!(f, "{}", COLUMNS.join(",")).ctx("write columns")?;
    }
    writeln!(
        f,
        "# start {} pid={} interval_ms={} version={}",
        fmt_iso(now_s()),
        std::process::id(),
        opts.interval_ms,
        env!("CARGO_PKG_VERSION")
    )
    .ctx("write start marker")?;
    f.sync_all().ctx("sync start")?;
    eprintln!(
        "rogtop logger: writing {} every {} ms",
        path.display(),
        opts.interval_ms
    );
    let max_bytes = opts.max_mb * 1024 * 1024;
    cleanup(&opts.dir, opts.retention_days, max_bytes, &path);

    let interval = Duration::from_millis(opts.interval_ms.max(200));
    let idle_sync = Duration::from_secs(opts.idle_sync_s.max(1));
    let mut last_sync = Instant::now();
    let mut last_cleanup = Instant::now();
    let mut next = Instant::now();
    let mut sample = Sample::default();
    let mut line_buf = String::with_capacity(512);

    sampler.sample_into(&mut sample); // prime CPU utilisation deltas
    sys::sleep_interruptible(200);
    while !sys::stop_requested() {
        sampler.sample_into(&mut sample);
        write_row(&mut line_buf, &sample);
        f.write_all(line_buf.as_bytes()).ctx("write row")?;
        if is_hot(&sample) || last_sync.elapsed() >= idle_sync {
            f.sync_data().ctx("fdatasync")?;
            last_sync = Instant::now();
        }
        if last_cleanup.elapsed() >= Duration::from_secs(3600) {
            cleanup(&opts.dir, opts.retention_days, max_bytes, &path);
            last_cleanup = Instant::now();
        }
        next += interval;
        let now = Instant::now();
        if next <= now {
            next = now; // fell behind (suspend/resume, heavy load): don't burst
            continue;
        }
        while !sys::stop_requested() {
            let now = Instant::now();
            if now >= next {
                break;
            }
            let rem_ms = (next - now).as_millis().min(i32::MAX as u128) as i32;
            sys::sleep_interruptible(rem_ms.max(1));
        }
    }
    writeln!(f, "# stop signal {}", fmt_iso(now_s())).ctx("write stop marker")?;
    f.sync_all().ctx("sync stop")?;
    eprintln!("rogtop logger: stopped");
    Ok(())
}
