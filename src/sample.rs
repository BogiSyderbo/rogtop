//! The sampler: reads every sensor on a tiered schedule and produces `Sample`s.
//!
//! Polling tiers keep the observer effect low:
//!   fast  (every tick): CPU, k10temp, APU metrics, dGPU (if awake), ASUS fans, profile
//!   slow  (5 s):        battery / AC (ACPI EC), NVMe + Wi-Fi temps (each read is a device command)
//!   vslow (30 s):       firmware attributes, fan curves, limits, CPU policy (skipped in logger mode)
//! The dGPU is never touched while runtime-suspended (D3cold), and when it is idle but awake
//! and not driving the display, polling backs off to 15 s so amdgpu's 5 s autosuspend can fire.

use crate::cpu::ProcReader;
use crate::hw::{GpuDev, Hw, hwmon_num};
use crate::metrics::{self, ApuMetrics, DgpuMetrics, GpuMetrics};
use crate::util::*;
use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SLOW: Duration = Duration::from_secs(5);
const VSLOW: Duration = Duration::from_secs(30);
const IDLE_STREAK: u32 = 15;
pub const IDLE_POLL: Duration = Duration::from_secs(15);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GpuState {
    #[default]
    Unknown,
    Active,
    IdlePoll,
    Suspended,
}

impl GpuState {
    pub fn as_str(self) -> &'static str {
        match self {
            GpuState::Unknown => "unknown",
            GpuState::Active => "active",
            GpuState::IdlePoll => "idle-poll",
            GpuState::Suspended => "d3cold",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        match s {
            "active" => GpuState::Active,
            "idle-poll" => GpuState::IdlePoll,
            "d3cold" => GpuState::Suspended,
            _ => GpuState::Unknown,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct GpuSample {
    pub state: GpuState,
    /// age of the values in seconds (non-zero when served from the idle-poll cache)
    pub age_s: f64,
    pub edge: Option<f64>,
    pub junction: Option<f64>,
    pub mem: Option<f64>,
    pub power_w: Option<f64>,
    pub cap_w: Option<f64>,
    pub sclk: Option<f64>,
    pub mclk: Option<f64>,
    pub vdd_mv: Option<f64>,
    pub vddnb_mv: Option<f64>,
    pub busy: Option<f64>,
    pub mem_busy: Option<f64>,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub throttle: Vec<&'static str>,
    pub metrics: Option<DgpuMetrics>,
}

#[derive(Clone, Debug, Default)]
pub struct CpuSample {
    pub util: Option<f64>,
    pub per_cpu: Vec<f64>,
    pub mhz: Vec<f64>,
    pub tctl: Option<f64>,
    pub load: [f64; 3],
    pub mem_total_kb: u64,
    pub mem_avail_kb: u64,
}

#[derive(Clone, Debug, Default)]
pub struct PowerSample {
    pub ac_online: Option<bool>,
    pub bat_pct: Option<f64>,
    pub bat_status: Option<String>,
    /// positive = charging, negative = discharging
    pub bat_w: Option<f64>,
    pub bat_v: Option<f64>,
    pub bat_wh: Option<f64>,
    pub usbc: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Sample {
    pub ts_ms: i64,
    pub uptime_s: f64,
    pub profile: Option<String>,
    pub cpu: CpuSample,
    pub apu: Option<ApuMetrics>,
    pub apu_throttle: Vec<&'static str>,
    pub igpu: Option<GpuSample>,
    pub dgpu: Option<GpuSample>,
    pub fan_cpu: Option<u32>,
    pub fan_gpu: Option<u32>,
    pub acpi_temp: Option<f64>,
    pub nvme_temp: Option<f64>,
    pub wifi_temp: Option<f64>,
    pub power: PowerSample,
}

impl Sample {
    pub fn dgpu_active(&self) -> Option<&GpuSample> {
        self.dgpu
            .as_ref()
            .filter(|g| matches!(g.state, GpuState::Active | GpuState::IdlePoll))
    }
}

#[derive(Clone, Debug, Default)]
pub struct TempLimit {
    pub crit: Option<f64>,
    pub emergency: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct FanCurve {
    pub name: String,
    /// asus_custom_fan_curve pwmN_enable: 1 = custom curve active, 2 = firmware auto
    pub mode: Option<i64>,
    /// (°C, duty %)
    pub points: Vec<(f64, f64)>,
}

#[derive(Clone, Debug, Default)]
pub struct Attr {
    pub name: String,
    pub display: String,
    pub current: String,
    pub default: Option<String>,
    pub min: Option<String>,
    pub max: Option<String>,
    pub possible: Option<String>,
    /// current_value has a write bit (the kernel accepts writes; asusd does them as root)
    pub writable: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CpuPolicy {
    pub driver: Option<String>,
    pub pstate: Option<String>,
    pub governor: Option<String>,
    pub epp: Option<String>,
    pub boost: Option<String>,
    pub min_mhz: Option<f64>,
    pub max_mhz: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Statics {
    pub dgpu_limits: HashMap<String, TempLimit>,
    /// [cap, default, min, max] W
    pub dgpu_cap: Option<[f64; 4]>,
    pub nvme_crit: Option<f64>,
    pub acpi_trips: Vec<(String, f64)>,
    pub fan_curves: Vec<FanCurve>,
    pub armoury: Vec<Attr>,
    pub profile_choices: Option<String>,
    pub bat_full_wh: Option<f64>,
    pub bat_design_wh: Option<f64>,
    pub bat_cycles: Option<i64>,
    pub bat_limit: Option<i64>,
    pub bat_tech: Option<String>,
    pub cpu: CpuPolicy,
    pub generation: u64,
}

impl Statics {
    pub fn limit(&self, sensor: &str) -> TempLimit {
        self.dgpu_limits.get(sensor).cloned().unwrap_or_default()
    }
    pub fn attr(&self, name: &str) -> Option<&Attr> {
        self.armoury.iter().find(|a| a.name == name)
    }
    /// SW CTF threshold of the dGPU junction (falls back to the RDNA2 mobile default).
    pub fn swctf(&self) -> f64 {
        self.limit("junction").emergency.unwrap_or(105.0)
    }
}

#[derive(Clone, Debug, Default)]
pub struct RawChan {
    pub id: String,
    pub label: String,
    pub value: Option<f64>,
    pub unit: &'static str,
    pub max: Option<f64>,
    pub crit: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct RawDev {
    pub hwmon: String,
    pub name: String,
    pub dev: String,
    pub note: Option<String>,
    pub chans: Vec<RawChan>,
}

/// Persistent fds for always-on iGPU sensors (never used for dGPU to preserve D3cold!).
struct IgpuFds {
    edge: Option<OpenFile>,
    power_avg: Option<OpenFile>,
    power_in: Option<OpenFile>,
    power_cap: Option<OpenFile>,
    sclk: Option<OpenFile>,
    mclk: Option<OpenFile>,
    vdd: Option<OpenFile>,
    vddnb: Option<OpenFile>,
    busy: Option<OpenFile>,
    mem_busy: Option<OpenFile>,
    vram_used: Option<OpenFile>,
    vram_total: Option<OpenFile>,
    gpu_metrics: Option<OpenFile>,
}

impl IgpuFds {
    fn open(g: &GpuDev) -> Self {
        let p = &g.paths;
        IgpuFds {
            edge: p.edge.as_ref().and_then(OpenFile::open),
            power_avg: OpenFile::open(&p.power_avg),
            power_in: OpenFile::open(&p.power_in),
            power_cap: OpenFile::open(&p.power_cap),
            sclk: OpenFile::open(&p.sclk),
            mclk: OpenFile::open(&p.mclk),
            vdd: OpenFile::open(&p.vdd),
            vddnb: OpenFile::open(&p.vddnb),
            busy: OpenFile::open(&p.busy),
            mem_busy: OpenFile::open(&p.mem_busy),
            vram_used: OpenFile::open(&p.vram_used),
            vram_total: OpenFile::open(&p.vram_total),
            gpu_metrics: OpenFile::open(&p.gpu_metrics),
        }
    }
}

pub struct Sampler {
    pub hw: Hw,
    pub statics: Statics,
    pub collect_statics: bool,
    pub want_raw: bool,
    pub raw: Vec<RawDev>,
    proc: ProcReader,
    k10_fd: Option<OpenFile>,
    acpi_fd: Option<OpenFile>,
    profile_fd: Option<OpenFile>,
    fan_fds: Vec<(bool, bool, Option<OpenFile>)>, // (is_gpu, is_cpu, fd)
    igpu_fds: Option<IgpuFds>,
    nvme_path: Option<PathBuf>,
    wifi_path: Option<PathBuf>,
    last_slow: Option<Instant>,
    last_vslow: Option<Instant>,
    nvme: Option<f64>,
    wifi: Option<f64>,
    power: PowerSample,
    dgpu_cache: Option<GpuSample>,
    dgpu_read_at: Option<Instant>,
    dgpu_idle: u32,
    last_profile: Option<String>,
    raw_cache: HashMap<PathBuf, RawDev>,
}

impl Sampler {
    pub fn new() -> Self {
        let hw = Hw::discover();
        let proc = ProcReader::new(hw.ncpu);
        let k10_fd = hw
            .k10temp
            .as_ref()
            .and_then(|h| OpenFile::open(h.join("temp1_input")));
        let acpi_fd = hw
            .acpitz
            .as_ref()
            .and_then(|h| OpenFile::open(h.join("temp1_input")));
        let profile_fd = hw.platform_profile.as_ref().and_then(OpenFile::open);
        let fan_fds = hw
            .fans
            .iter()
            .map(|(lbl, p)| (lbl.contains("gpu"), lbl.contains("cpu"), OpenFile::open(p)))
            .collect();
        let igpu_fds = hw.igpu.as_ref().map(IgpuFds::open);
        let nvme_path = hw.nvme.as_ref().map(|h| h.join("temp1_input"));
        let wifi_path = hw.wifi.as_ref().map(|h| h.join("temp1_input"));
        Sampler {
            hw,
            statics: Statics::default(),
            collect_statics: true,
            want_raw: false,
            raw: Vec::new(),
            proc,
            k10_fd,
            acpi_fd,
            profile_fd,
            fan_fds,
            igpu_fds,
            nvme_path,
            wifi_path,
            last_slow: None,
            last_vslow: None,
            nvme: None,
            wifi: None,
            power: PowerSample::default(),
            dgpu_cache: None,
            dgpu_read_at: None,
            dgpu_idle: 0,
            last_profile: None,
            raw_cache: HashMap::new(),
        }
    }

    pub fn sample(&mut self) -> Sample {
        let mut s = Sample::default();
        self.sample_into(&mut s);
        s
    }

    /// Populate `s` in-place (reusing `per_cpu` and `mhz` buffers to avoid allocations).
    pub fn sample_into(&mut self, s: &mut Sample) {
        let now = Instant::now();
        let slow_due = self.last_slow.is_none_or(|t| now.duration_since(t) >= SLOW);
        let mut vslow_due = self.collect_statics
            && self
                .last_vslow
                .is_none_or(|t| now.duration_since(t) >= VSLOW);

        s.ts_ms = now_ms();
        s.uptime_s = self.proc.uptime_s();
        s.profile = self.profile_fd.as_ref().and_then(OpenFile::pread_str);
        if s.profile != self.last_profile {
            if self.collect_statics {
                vslow_due |= self.last_profile.is_some();
            }
            self.last_profile = s.profile.clone();
        }

        s.cpu.util = self.proc.sample_cpu(&mut s.cpu.per_cpu);
        self.proc.freqs_mhz(&mut s.cpu.mhz);
        s.cpu.tctl = self.k10_fd.as_ref().and_then(OpenFile::pread_milli);
        s.cpu.load = self.proc.loadavg();
        (s.cpu.mem_total_kb, s.cpu.mem_avail_kb) = self.proc.meminfo();
        s.acpi_temp = self.acpi_fd.as_ref().and_then(OpenFile::pread_milli);

        s.apu = None;
        s.apu_throttle.clear();
        s.igpu = None;
        if let (Some(ig), Some(fds)) = (&self.hw.igpu, &self.igpu_fds) {
            let mut g = read_igpu(fds);
            g.state = GpuState::Active;
            s.igpu = Some(g);
            let mut mbuf = [0u8; 256];
            if let Some(raw) = fds
                .gpu_metrics
                .as_ref()
                .and_then(|f| f.pread_raw(&mut mbuf))
                && let Some(GpuMetrics::V2_1(m)) = metrics::parse(raw)
            {
                s.apu_throttle =
                    metrics::decode_apu(ig.device_id, m.throttle_raw).unwrap_or_default();
                s.apu = Some(m);
            }
        }

        let (dg, fresh) = self.sample_dgpu(now);
        let dgpu_state = dg.as_ref().map(|g| g.state);
        s.dgpu = dg;

        s.fan_cpu = None;
        s.fan_gpu = None;
        for (is_gpu, is_cpu, fd) in &self.fan_fds {
            let v = fd
                .as_ref()
                .and_then(OpenFile::pread_i64)
                .map(|v| v.max(0) as u32);
            if *is_gpu {
                s.fan_gpu = v;
            } else if *is_cpu || s.fan_cpu.is_none() {
                s.fan_cpu = v;
            } else {
                s.fan_gpu = v;
            }
        }

        if slow_due {
            self.nvme = self.nvme_path.as_ref().and_then(read_milli);
            self.wifi = self.wifi_path.as_ref().and_then(read_milli);
            self.power = read_power(&self.hw);
            self.last_slow = Some(now);
        }
        s.nvme_temp = self.nvme;
        s.wifi_temp = self.wifi;
        s.power = self.power.clone();

        if self.collect_statics {
            let need_limits = fresh && self.statics.dgpu_limits.is_empty();
            if vslow_due || need_limits {
                self.refresh_statics(fresh);
                if vslow_due {
                    self.last_vslow = Some(now);
                }
            }
        }
        if self.want_raw {
            self.refresh_raw(slow_due, fresh, dgpu_state);
        }
    }

    /// Re-read the profile and the slow-tier settings right after a change was applied,
    /// so the SYSTEM tab shows the new state without waiting for the 30 s refresh.
    pub fn refresh_after_change(&mut self, s: &mut Sample) {
        s.profile = self.profile_fd.as_ref().and_then(OpenFile::pread_str);
        if self.collect_statics {
            self.refresh_statics(false);
            self.last_vslow = Some(Instant::now());
        }
    }

    /// Returns the dGPU sample and whether the hardware was actually read this tick.
    fn sample_dgpu(&mut self, now: Instant) -> (Option<GpuSample>, bool) {
        let Some(dev) = self.hw.dgpu.as_ref() else {
            return (None, false);
        };
        // runtime_status lives on the PCI device; reading it never wakes the GPU
        let mut rbuf = [0u8; 32];
        let rs = read_small(&dev.paths.runtime_status, &mut rbuf);
        if !matches!(rs, Some(b"active") | None) {
            self.dgpu_idle = 0;
            self.dgpu_cache = None;
            return (
                Some(GpuSample {
                    state: GpuState::Suspended,
                    ..Default::default()
                }),
                false,
            );
        }
        let backoff_ok = !dev.boot_vga;
        if backoff_ok
            && self.dgpu_idle >= IDLE_STREAK
            && let (Some(c), Some(t)) = (&self.dgpu_cache, self.dgpu_read_at)
        {
            let age = now.duration_since(t);
            if age < IDLE_POLL {
                let mut g = c.clone();
                g.state = GpuState::IdlePoll;
                g.age_s = age.as_secs_f64();
                return (Some(g), false);
            }
        }
        let mut g = read_dgpu(dev);
        let mut mbuf = [0u8; 256];
        if let Some(n) = read_bytes_buf(&dev.paths.gpu_metrics, &mut mbuf)
            && let Some(GpuMetrics::V1_3(m)) = metrics::parse(&mbuf[..n])
        {
            g.throttle = metrics::decode_indep(m.indep_throttle);
            g.metrics = Some(m);
        }
        let idle = g.busy.is_none_or(|b| b <= 5.0) && g.junction.is_none_or(|j| j < 70.0);
        self.dgpu_idle = if idle {
            self.dgpu_idle.saturating_add(1)
        } else {
            0
        };
        g.state = if backoff_ok && self.dgpu_idle >= IDLE_STREAK {
            GpuState::IdlePoll
        } else {
            GpuState::Active
        };
        self.dgpu_cache = Some(g.clone());
        self.dgpu_read_at = Some(now);
        (Some(g), true)
    }

    fn refresh_statics(&mut self, dgpu_fresh: bool) {
        let hw = &self.hw;
        let st = &mut self.statics;
        if let (Some(d), true) = (&hw.dgpu, dgpu_fresh) {
            if st.dgpu_limits.is_empty() {
                for (label, i) in &d.temp_idx {
                    st.dgpu_limits.insert(
                        label.clone(),
                        TempLimit {
                            crit: read_milli(d.hwmon.join(format!("temp{i}_crit"))),
                            emergency: read_milli(d.hwmon.join(format!("temp{i}_emergency"))),
                        },
                    );
                }
            }
            let r = |n: &str| read_micro(d.hwmon.join(n));
            if let (Some(c), Some(df), Some(mn), Some(mx)) = (
                r("power1_cap"),
                r("power1_cap_default"),
                r("power1_cap_min"),
                r("power1_cap_max"),
            ) {
                st.dgpu_cap = Some([c, df, mn, mx]);
            }
        }
        st.nvme_crit = hw
            .nvme
            .as_ref()
            .and_then(|h| read_milli(h.join("temp1_crit")));
        st.acpi_trips = (0..8)
            .filter_map(|i| {
                let z = Path::new("/sys/class/thermal/thermal_zone0");
                Some((
                    read_str(z.join(format!("trip_point_{i}_type")))?,
                    read_milli(z.join(format!("trip_point_{i}_temp")))?,
                ))
            })
            .collect();
        st.fan_curves.clear();
        if let Some(fc) = &hw.fan_curves {
            for (i, name) in [(1, "CPU"), (2, "GPU"), (3, "MID")] {
                if !fc.join(format!("pwm{i}_auto_point1_temp")).exists() {
                    continue;
                }
                let points = (1..=8)
                    .filter_map(|p| {
                        let t = read_i64(fc.join(format!("pwm{i}_auto_point{p}_temp")))?;
                        let d = read_i64(fc.join(format!("pwm{i}_auto_point{p}_pwm")))?;
                        Some((t as f64, d as f64 * 100.0 / 255.0))
                    })
                    .collect();
                st.fan_curves.push(FanCurve {
                    name: name.into(),
                    mode: read_i64(fc.join(format!("pwm{i}_enable"))),
                    points,
                });
            }
        }
        st.armoury.clear();
        if let Some(a) = &hw.armoury {
            let mut dirs: Vec<PathBuf> = fs::read_dir(a)
                .map(|rd| rd.flatten().map(|e| e.path()).collect())
                .unwrap_or_default();
            small_sort_by(&mut dirs, |a, b| a.cmp(b));
            for d in dirs {
                let name = d
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let Some(current) = read_str(d.join("current_value")) else {
                    continue;
                };
                st.armoury.push(Attr {
                    display: read_str(d.join("display_name")).unwrap_or_else(|| name.clone()),
                    name,
                    current,
                    default: read_str(d.join("default_value")),
                    min: read_str(d.join("min_value")),
                    max: read_str(d.join("max_value")),
                    possible: read_str(d.join("possible_values")),
                    writable: fs::metadata(d.join("current_value"))
                        .is_ok_and(|m| m.permissions().mode() & 0o222 != 0),
                });
            }
        }
        st.profile_choices = read_str("/sys/firmware/acpi/platform_profile_choices");
        if let Some(b) = &hw.battery {
            st.bat_full_wh = read_micro(b.join("energy_full"));
            st.bat_design_wh = read_micro(b.join("energy_full_design"));
            st.bat_cycles = read_i64(b.join("cycle_count")).filter(|&c| c > 0);
            st.bat_limit = read_i64(b.join("charge_control_end_threshold"));
            st.bat_tech = read_str(b.join("technology"));
        }
        let c0 = Path::new("/sys/devices/system/cpu/cpu0/cpufreq");
        st.cpu = CpuPolicy {
            driver: read_str(c0.join("scaling_driver")),
            pstate: read_str("/sys/devices/system/cpu/amd_pstate/status"),
            governor: read_str(c0.join("scaling_governor")),
            epp: read_str(c0.join("energy_performance_preference")),
            boost: read_str(c0.join("boost"))
                .or_else(|| read_str("/sys/devices/system/cpu/cpufreq/boost"))
                .map(|b| {
                    if b == "1" {
                        "on".into()
                    } else if b == "0" {
                        "off".into()
                    } else {
                        b
                    }
                }),
            min_mhz: read_i64(c0.join("cpuinfo_min_freq")).map(|v| v as f64 / 1000.0),
            max_mhz: read_i64(c0.join("cpuinfo_max_freq")).map(|v| v as f64 / 1000.0),
        };
        st.generation += 1;
    }

    fn refresh_raw(&mut self, slow_due: bool, dgpu_fresh: bool, dgpu_state: Option<GpuState>) {
        let mut hwmons: Vec<PathBuf> = fs::read_dir("/sys/class/hwmon")
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        small_sort_by(&mut hwmons, |a, b| hwmon_num(a).cmp(&hwmon_num(b)));
        let dgpu_hw = self.hw.dgpu.as_ref().map(|d| d.hwmon.clone());
        let slow_set: Vec<&PathBuf> = [&self.hw.nvme, &self.hw.wifi]
            .into_iter()
            .flatten()
            .collect();
        let bat_hw: Option<PathBuf> = self.hw.battery.as_ref().and_then(|b| {
            let bc = fs::canonicalize(b).ok()?;
            hwmons
                .iter()
                .find(|h| fs::canonicalize(h.join("device")).ok().as_ref() == Some(&bc))
                .cloned()
        });
        let mut out = Vec::new();
        for h in &hwmons {
            let is_dgpu = dgpu_hw.as_ref() == Some(h);
            let is_slow = slow_set.contains(&h) || bat_hw.as_ref() == Some(h);
            let cached = self.raw_cache.get(h).cloned();
            let dev = if is_dgpu {
                match dgpu_state {
                    Some(GpuState::Suspended) => {
                        let mut d = cached.unwrap_or_else(|| raw_header(h));
                        d.chans.iter_mut().for_each(|c| c.value = None);
                        d.note = Some("D3cold - not polled (reading would wake the GPU)".into());
                        d
                    }
                    _ if !dgpu_fresh && cached.is_some() => {
                        let mut d = cached.unwrap();
                        d.note = Some("idle - values cached (15 s poll)".into());
                        d
                    }
                    _ => read_raw_dev(h),
                }
            } else if is_slow && !slow_due && cached.is_some() {
                cached.unwrap()
            } else {
                read_raw_dev(h)
            };
            if !dev.chans.is_empty() || dev.note.is_some() {
                self.raw_cache.insert(h.clone(), dev.clone());
                out.push(dev);
            }
        }
        self.raw = out;
    }
}

fn read_igpu(f: &IgpuFds) -> GpuSample {
    GpuSample {
        edge: f.edge.as_ref().and_then(OpenFile::pread_milli),
        power_w: f
            .power_avg
            .as_ref()
            .and_then(OpenFile::pread_micro)
            .or_else(|| f.power_in.as_ref().and_then(OpenFile::pread_micro)),
        cap_w: f.power_cap.as_ref().and_then(OpenFile::pread_micro),
        sclk: f
            .sclk
            .as_ref()
            .and_then(OpenFile::pread_i64)
            .map(|v| v as f64 / 1e6),
        mclk: f
            .mclk
            .as_ref()
            .and_then(OpenFile::pread_i64)
            .map(|v| v as f64 / 1e6),
        vdd_mv: f
            .vdd
            .as_ref()
            .and_then(OpenFile::pread_i64)
            .map(|v| v as f64),
        vddnb_mv: f
            .vddnb
            .as_ref()
            .and_then(OpenFile::pread_i64)
            .map(|v| v as f64),
        busy: f
            .busy
            .as_ref()
            .and_then(OpenFile::pread_i64)
            .map(|v| v as f64),
        mem_busy: f
            .mem_busy
            .as_ref()
            .and_then(OpenFile::pread_i64)
            .map(|v| v as f64),
        vram_used: f
            .vram_used
            .as_ref()
            .and_then(OpenFile::pread_i64)
            .map(|v| v as u64),
        vram_total: f
            .vram_total
            .as_ref()
            .and_then(OpenFile::pread_i64)
            .map(|v| v as u64),
        ..Default::default()
    }
}

fn read_dgpu(d: &GpuDev) -> GpuSample {
    let p = &d.paths;
    GpuSample {
        edge: p.edge.as_ref().and_then(read_milli),
        junction: p.junction.as_ref().and_then(read_milli),
        mem: p.mem.as_ref().and_then(read_milli),
        power_w: read_micro(&p.power_avg).or_else(|| read_micro(&p.power_in)),
        cap_w: read_micro(&p.power_cap),
        sclk: read_i64(&p.sclk).map(|v| v as f64 / 1e6),
        mclk: read_i64(&p.mclk).map(|v| v as f64 / 1e6),
        vdd_mv: read_i64(&p.vdd).map(|v| v as f64),
        vddnb_mv: read_i64(&p.vddnb).map(|v| v as f64),
        busy: read_i64(&p.busy).map(|v| v as f64),
        mem_busy: read_i64(&p.mem_busy).map(|v| v as f64),
        vram_used: read_i64(&p.vram_used).map(|v| v as u64),
        vram_total: read_i64(&p.vram_total).map(|v| v as u64),
        ..Default::default()
    }
}

fn read_power(hw: &Hw) -> PowerSample {
    let mut p = PowerSample {
        ac_online: hw
            .ac
            .as_ref()
            .and_then(|a| read_i64(a.join("online")))
            .map(|v| v == 1),
        ..Default::default()
    };
    if let Some(b) = &hw.battery {
        p.bat_pct = read_i64(b.join("capacity")).map(|v| v as f64);
        p.bat_status = read_str(b.join("status"));
        p.bat_v = read_micro(b.join("voltage_now"));
        let w = read_micro(b.join("power_now"))
            .or_else(|| Some(read_micro(b.join("current_now"))? * p.bat_v?));
        let sign = if p.bat_status.as_deref() == Some("Discharging") {
            -1.0
        } else {
            1.0
        };
        p.bat_w = w.map(|w| w * sign);
        p.bat_wh = read_micro(b.join("energy_now"));
    }
    for u in &hw.usbc {
        if read_i64(u.join("online")) == Some(1) {
            let v = read_micro(u.join("voltage_now")).or_else(|| read_micro(u.join("voltage_max")));
            let a = read_micro(u.join("current_now")).or_else(|| read_micro(u.join("current_max")));
            p.usbc = Some(match (v, a) {
                (Some(v), Some(a)) => format!("{v:.1}V {a:.2}A ({:.0}W)", v * a),
                _ => "online".into(),
            });
        }
    }
    p
}

fn raw_header(h: &Path) -> RawDev {
    RawDev {
        hwmon: h
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        name: read_str(h.join("name")).unwrap_or_default(),
        dev: fs::canonicalize(h.join("device"))
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_default(),
        note: None,
        chans: Vec::new(),
    }
}

fn read_raw_dev(h: &Path) -> RawDev {
    let mut d = raw_header(h);
    let mut ids: Vec<(usize, u32, String, String)> = Vec::new();
    for e in fs::read_dir(h).into_iter().flatten().flatten() {
        let Ok(f) = e.file_name().into_string() else {
            continue;
        };
        let Some((id, suffix)) = f.rsplit_once('_') else {
            continue;
        };
        if suffix != "input" && suffix != "average" {
            continue;
        }
        if suffix == "average" && h.join(format!("{id}_input")).exists() {
            continue;
        }
        let kind = id.trim_end_matches(|c: char| c.is_ascii_digit());
        let order = match kind {
            "temp" => 0,
            "fan" => 1,
            "power" => 2,
            "in" => 3,
            "curr" => 4,
            "freq" => 5,
            "energy" => 6,
            "humidity" => 7,
            _ => continue,
        };
        let num = id[kind.len()..].parse().unwrap_or(0);
        ids.push((order, num, id.to_string(), f));
    }
    small_sort_by(&mut ids, |a, b| a.cmp(b));
    for (_, _, id, file) in ids {
        let kind = id.trim_end_matches(|c: char| c.is_ascii_digit());
        let (scale, unit) = match kind {
            "temp" => (1e-3, "°C"),
            "fan" => (1.0, "rpm"),
            "power" => (1e-6, "W"),
            "in" => (1.0, "mV"),
            "curr" => (1.0, "mA"),
            "freq" => (1e-6, "MHz"),
            "energy" => (1e-6, "J"),
            _ => (1e-3, "%"),
        };
        let rd = |suffix: &str| {
            read_i64(h.join(format!("{id}_{suffix}")))
                .map(|v| v as f64 * scale)
                .filter(|v| kind != "temp" || (-60.0..250.0).contains(v))
        };
        let (emerg, crit) = (rd("emergency"), rd("crit"));
        d.chans.push(RawChan {
            label: read_str(h.join(format!("{id}_label"))).unwrap_or_else(|| id.clone()),
            value: read_i64(h.join(&file)).map(|v| v as f64 * scale),
            unit,
            max: match (kind, emerg) {
                ("temp", Some(_)) => crit,
                ("temp", None) => rd("max"),
                _ => None,
            },
            crit: emerg.or(crit),
            id,
        });
    }
    d
}
