//! Hardware discovery: finds the hwmon / power_supply / firmware-attribute nodes once.
//! hwmon numbers are not stable across boots, so everything is matched by name/device.

use crate::util::*;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct GpuPaths {
    pub edge: Option<PathBuf>,
    pub junction: Option<PathBuf>,
    pub mem: Option<PathBuf>,
    pub power_avg: PathBuf,
    pub power_in: PathBuf,
    pub power_cap: PathBuf,
    pub sclk: PathBuf,
    pub mclk: PathBuf,
    pub vdd: PathBuf,
    pub vddnb: PathBuf,
    pub busy: PathBuf,
    pub mem_busy: PathBuf,
    pub vram_used: PathBuf,
    pub vram_total: PathBuf,
    pub runtime_status: PathBuf,
    pub gpu_metrics: PathBuf,
}

#[derive(Clone, Debug)]
pub struct GpuDev {
    pub pci: String,
    pub dev: PathBuf,
    pub hwmon: PathBuf,
    pub name: String,
    pub device_id: u32,
    pub revision: u32,
    /// APU (integrated): no junction sensor.
    pub is_apu: bool,
    /// Drives the boot display (MUX in dGPU mode, or the iGPU in hybrid mode).
    pub boot_vga: bool,
    /// hwmon temp channel index by label ("edge" -> 1, ...)
    pub temp_idx: Vec<(String, u8)>,
    /// Precomputed sensor paths (zero PathBuf allocations during polling).
    pub paths: GpuPaths,
}

impl GpuDev {
    fn from_hwmon(h: &Path) -> Option<GpuDev> {
        let dev = fs::canonicalize(h.join("device")).ok()?;
        let pci = dev.file_name()?.to_string_lossy().to_string();
        let device_id = read_hex(dev.join("device")).unwrap_or(0);
        let revision = read_hex(dev.join("revision")).unwrap_or(0);
        let mut temp_idx = Vec::new();
        for i in 1..=8u8 {
            if !h.join(format!("temp{i}_input")).exists() {
                continue;
            }
            // label reads are static strings in amdgpu; they do not touch the hardware
            let label =
                read_str(h.join(format!("temp{i}_label"))).unwrap_or_else(|| format!("temp{i}"));
            temp_idx.push((label, i));
        }
        let find_temp = |lbl: &str| {
            temp_idx
                .iter()
                .find(|(l, _)| l == lbl)
                .map(|(_, i)| h.join(format!("temp{i}_input")))
        };
        let is_apu = !temp_idx.iter().any(|(l, _)| l == "junction");
        let paths = GpuPaths {
            edge: find_temp("edge"),
            junction: find_temp("junction"),
            mem: find_temp("mem"),
            power_avg: h.join("power1_average"),
            power_in: h.join("power1_input"),
            power_cap: h.join("power1_cap"),
            sclk: h.join("freq1_input"),
            mclk: h.join("freq2_input"),
            vdd: h.join("in0_input"),
            vddnb: h.join("in1_input"),
            busy: dev.join("gpu_busy_percent"),
            mem_busy: dev.join("mem_busy_percent"),
            vram_used: dev.join("mem_info_vram_used"),
            vram_total: dev.join("mem_info_vram_total"),
            runtime_status: dev.join("power/runtime_status"),
            gpu_metrics: dev.join("gpu_metrics"),
        };
        Some(GpuDev {
            name: amdgpu_name(device_id, revision),
            boot_vga: read_str(dev.join("boot_vga")).as_deref() == Some("1"),
            pci,
            dev,
            hwmon: h.to_path_buf(),
            device_id,
            revision,
            is_apu,
            temp_idx,
            paths,
        })
    }

    pub fn short_name(&self) -> &str {
        self.name.trim_start_matches("AMD ")
    }
}

/// Marketing name from libdrm's amdgpu.ids (same source ROG Control Center uses).
fn amdgpu_name(device: u32, rev: u32) -> String {
    for path in [
        "/usr/share/libdrm/amdgpu.ids",
        "/usr/local/share/libdrm/amdgpu.ids",
    ] {
        if let Ok(s) = fs::read_to_string(path) {
            for line in s.lines() {
                if line.starts_with('#') {
                    continue;
                }
                let mut it = line.splitn(3, ',');
                let (Some(d), Some(r), Some(n)) = (it.next(), it.next(), it.next()) else {
                    continue;
                };
                if u32::from_str_radix(d.trim(), 16).ok() == Some(device)
                    && u32::from_str_radix(r.trim(), 16).ok() == Some(rev)
                {
                    return n.trim().to_string();
                }
            }
        }
    }
    format!("AMD GPU {device:04x}:{rev:02x}")
}

#[derive(Clone, Debug, Default)]
pub struct Hw {
    pub dgpu: Option<GpuDev>,
    pub igpu: Option<GpuDev>,
    pub k10temp: Option<PathBuf>,
    pub acpitz: Option<PathBuf>,
    pub asus_fans: Option<PathBuf>,
    /// (label, fanN_input path)
    pub fans: Vec<(String, PathBuf)>,
    pub fan_curves: Option<PathBuf>,
    pub nvme: Option<PathBuf>,
    pub wifi: Option<PathBuf>,
    pub battery: Option<PathBuf>,
    pub ac: Option<PathBuf>,
    pub usbc: Vec<PathBuf>,
    pub armoury: Option<PathBuf>,
    pub platform_profile: Option<PathBuf>,
    pub cpu_model: String,
    pub ncpu: usize,
    /// logical cpu -> dense physical core index
    pub core_of_cpu: Vec<usize>,
    pub ncores: usize,
    pub product: String,
    pub board: String,
    pub bios: String,
    pub kernel: String,
    pub os: String,
    pub hostname: String,
    pub mem_total_kb: u64,
}

impl Hw {
    pub fn discover() -> Hw {
        let mut hw = Hw::default();
        let mut gpus: Vec<GpuDev> = Vec::new();

        let mut hwmons: Vec<PathBuf> = fs::read_dir("/sys/class/hwmon")
            .map(|rd| rd.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        small_sort_by(&mut hwmons, |a, b| hwmon_num(a).cmp(&hwmon_num(b)));
        for h in hwmons {
            let name = read_str(h.join("name")).unwrap_or_default();
            match name.as_str() {
                "amdgpu" => {
                    if let Some(g) = GpuDev::from_hwmon(&h) {
                        gpus.push(g);
                    }
                }
                "k10temp" | "zenpower" => {
                    hw.k10temp.get_or_insert(h);
                }
                "acpitz" => {
                    hw.acpitz.get_or_insert(h);
                }
                "asus" => {
                    for i in 1..=4 {
                        let p = h.join(format!("fan{i}_input"));
                        if p.exists() {
                            let label = read_str(h.join(format!("fan{i}_label")))
                                .unwrap_or_else(|| format!("fan{i}"));
                            hw.fans.push((label, p));
                        }
                    }
                    hw.asus_fans = Some(h);
                }
                "asus_custom_fan_curve" => hw.fan_curves = Some(h),
                "nvme" => {
                    hw.nvme.get_or_insert(h);
                }
                n if n.starts_with("mt79")
                    || n.starts_with("iwlwifi")
                    || n.starts_with("ath1")
                    || n.starts_with("rtw") =>
                {
                    hw.wifi.get_or_insert(h);
                }
                _ => {}
            }
        }
        for g in gpus {
            if g.is_apu {
                if hw.igpu.is_none() {
                    hw.igpu = Some(g);
                }
            } else if hw.dgpu.is_none() {
                hw.dgpu = Some(g);
            }
        }

        if let Ok(rd) = fs::read_dir("/sys/class/power_supply") {
            let mut ps: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
            small_sort_by(&mut ps, |a, b| a.cmp(b));
            for p in ps {
                match read_str(p.join("type")).as_deref() {
                    Some("Battery") if read_str(p.join("scope")).as_deref() != Some("Device") => {
                        hw.battery.get_or_insert(p);
                    }
                    Some("Mains") => {
                        hw.ac.get_or_insert(p);
                    }
                    Some("USB") => hw.usbc.push(p),
                    _ => {}
                }
            }
        }

        let arm = PathBuf::from("/sys/class/firmware-attributes/asus-armoury/attributes");
        if arm.is_dir() {
            hw.armoury = Some(arm);
        }
        for p in [
            "/sys/firmware/acpi/platform_profile",
            "/sys/class/platform-profile/platform-profile-0/profile",
        ] {
            if Path::new(p).exists() {
                hw.platform_profile = Some(PathBuf::from(p));
                break;
            }
        }

        // CPU
        let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        hw.cpu_model = cpuinfo
            .lines()
            .find_map(|l| {
                l.strip_prefix("model name")
                    .and_then(|r| r.split_once(':'))
                    .map(|(_, v)| v.trim().to_string())
            })
            .unwrap_or_else(|| "unknown CPU".into());
        let stat = fs::read_to_string("/proc/stat").unwrap_or_default();
        hw.ncpu = stat
            .lines()
            .filter(|l| {
                l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(|b| b.is_ascii_digit())
            })
            .count()
            .max(1);
        let core_ids: Vec<i64> = (0..hw.ncpu)
            .map(|c| {
                read_i64(format!("/sys/devices/system/cpu/cpu{c}/topology/core_id"))
                    .unwrap_or(c as i64)
            })
            .collect();
        let mut uniq = core_ids.clone();
        small_sort_by(&mut uniq, |a, b| a.cmp(b));
        uniq.dedup();
        hw.core_of_cpu = core_ids
            .iter()
            .map(|id| uniq.iter().position(|u| u == id).unwrap_or(0))
            .collect();
        hw.ncores = uniq.len().max(1);

        let product = read_str("/sys/class/dmi/id/product_name").unwrap_or_default();
        hw.product = match product.rsplit_once('_') {
            Some((a, b)) if a.ends_with(b) => a.to_string(),
            _ => product,
        };
        hw.board = read_str("/sys/class/dmi/id/board_name").unwrap_or_default();
        hw.bios = read_str("/sys/class/dmi/id/bios_version").unwrap_or_default();
        hw.kernel = read_str("/proc/sys/kernel/osrelease").unwrap_or_default();
        hw.hostname = read_str("/proc/sys/kernel/hostname").unwrap_or_default();
        hw.os = fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|s| {
                s.lines().find_map(|l| {
                    l.strip_prefix("PRETTY_NAME=")
                        .map(|v| v.trim_matches('"').to_string())
                })
            })
            .unwrap_or_else(|| "Linux".into());
        hw.mem_total_kb = crate::cpu::meminfo_once().0;
        hw
    }

    pub fn cpu_short(&self) -> &str {
        let m = self.cpu_model.trim_start_matches("AMD ");
        m.split(" with ").next().unwrap_or(m).trim()
    }
}

pub fn hwmon_num(p: &Path) -> u32 {
    p.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_prefix("hwmon"))
        .and_then(|n| n.parse().ok())
        .unwrap_or(u32::MAX)
}
