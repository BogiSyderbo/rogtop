//! Decoder for amdgpu's binary `gpu_metrics` sysfs file (SMU metrics table).
//!
//! Layouts follow `struct gpu_metrics_v1_3` / `gpu_metrics_v2_1` in the kernel's
//! drivers/gpu/drm/amd/include/kgd_pp_interface.h (naturally aligned C structs).
//! v1_3: discrete RDNA2 (sienna_cichlid family incl. Navi 23 / RX 6700S).
//! v2_1: Rembrandt / yellow_carp APU (Ryzen 6000 + Radeon 680M).
//! Unknown revisions are ignored rather than guessed.

const NA16: u16 = 0xffff;

fn u16_at(b: &[u8], off: usize) -> Option<u16> {
    let v = u16::from_le_bytes([*b.get(off)?, *b.get(off + 1)?]);
    (v != NA16).then_some(v)
}
fn u32_at(b: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(off..off + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(off..off + 8)?.try_into().ok()?))
}
fn f(v: Option<u16>) -> Option<f64> {
    v.map(|x| x as f64)
}
/// Temperatures that read 0 are "not reported" (e.g. VR sensors the board lacks).
fn temp_nz(v: Option<u16>) -> Option<f64> {
    v.filter(|&x| x != 0).map(|x| x as f64)
}

#[derive(Clone, Debug, Default)]
pub struct DgpuMetrics {
    pub temp_edge: Option<f64>,
    pub temp_hotspot: Option<f64>,
    pub temp_mem: Option<f64>,
    pub temp_vrgfx: Option<f64>,
    pub temp_vrsoc: Option<f64>,
    pub temp_vrmem: Option<f64>,
    pub gfx_activity: Option<f64>,
    pub umc_activity: Option<f64>,
    pub mm_activity: Option<f64>,
    pub socket_power_w: Option<f64>,
    pub avg_gfxclk: Option<f64>,
    pub cur_gfxclk: Option<f64>,
    pub cur_socclk: Option<f64>,
    pub cur_uclk: Option<f64>,
    pub throttle_raw: u32,
    pub indep_throttle: u64,
    pub fan_rpm: Option<f64>,
    pub pcie_width: Option<u16>,
    pub pcie_gts: Option<f64>,
    pub voltage_soc_mv: Option<f64>,
    pub voltage_gfx_mv: Option<f64>,
    pub voltage_mem_mv: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct ApuMetrics {
    pub temp_gfx: Option<f64>,
    pub temp_soc: Option<f64>,
    pub core_temp: [Option<f64>; 8],
    pub l3_temp: Option<f64>,
    pub gfx_activity: Option<f64>,
    pub socket_w: Option<f64>,
    pub cpu_w: Option<f64>,
    pub soc_w: Option<f64>,
    pub gfx_w: Option<f64>,
    pub core_w: [Option<f64>; 8],
    pub avg_gfxclk: Option<f64>,
    pub avg_socclk: Option<f64>,
    pub avg_uclk: Option<f64>,
    pub avg_fclk: Option<f64>,
    pub core_mhz: [Option<f64>; 8],
    pub l3_mhz: Option<f64>,
    pub throttle_raw: u32,
}

impl ApuMetrics {
    pub fn core_tmax(&self) -> Option<f64> {
        self.core_temp.iter().flatten().copied().reduce(f64::max)
    }
}

/// Short-lived return value of `parse()`; only the inner struct is kept. Boxing the larger
/// variant would add a heap allocation to every sample for no benefit.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum GpuMetrics {
    V1_3(DgpuMetrics),
    V2_1(ApuMetrics),
}

pub fn parse(b: &[u8]) -> Option<GpuMetrics> {
    if b.len() < 4 {
        return None;
    }
    let size = u16::from_le_bytes([b[0], b[1]]) as usize;
    let (frev, crev) = (b[2], b[3]);
    if size > b.len() {
        return None;
    }
    match (frev, crev) {
        (1, 3) if size >= 120 => Some(GpuMetrics::V1_3(parse_v1_3(b))),
        (2, 1) if size >= 120 => Some(GpuMetrics::V2_1(parse_v2_1(b))),
        _ => None,
    }
}

fn parse_v1_3(b: &[u8]) -> DgpuMetrics {
    DgpuMetrics {
        temp_edge: temp_nz(u16_at(b, 4)),
        temp_hotspot: temp_nz(u16_at(b, 6)),
        temp_mem: temp_nz(u16_at(b, 8)),
        temp_vrgfx: temp_nz(u16_at(b, 10)),
        temp_vrsoc: temp_nz(u16_at(b, 12)),
        temp_vrmem: temp_nz(u16_at(b, 14)),
        gfx_activity: f(u16_at(b, 16)),
        umc_activity: f(u16_at(b, 18)),
        mm_activity: f(u16_at(b, 20)),
        socket_power_w: f(u16_at(b, 22)),
        avg_gfxclk: f(u16_at(b, 40)),
        cur_gfxclk: f(u16_at(b, 54)),
        cur_socclk: f(u16_at(b, 56)),
        cur_uclk: f(u16_at(b, 58)),
        throttle_raw: u32_at(b, 68).unwrap_or(0),
        fan_rpm: f(u16_at(b, 72)),
        pcie_width: u16_at(b, 74).filter(|&w| w > 0),
        pcie_gts: u16_at(b, 76).filter(|&s| s > 0).map(|s| s as f64 / 10.0),
        voltage_soc_mv: f(u16_at(b, 104)),
        voltage_gfx_mv: f(u16_at(b, 106)),
        voltage_mem_mv: f(u16_at(b, 108)),
        indep_throttle: u64_at(b, 112).unwrap_or(0),
    }
}

fn parse_v2_1(b: &[u8]) -> ApuMetrics {
    let centi = |off| u16_at(b, off).map(|v| v as f64 / 100.0);
    let mw = |off| u16_at(b, off).map(|v| v as f64 / 1000.0);
    let mut core_temp = [None; 8];
    let mut core_w = [None; 8];
    let mut core_mhz = [None; 8];
    for i in 0..8 {
        core_temp[i] = centi(8 + 2 * i);
        core_w[i] = mw(48 + 2 * i);
        core_mhz[i] = f(u16_at(b, 88 + 2 * i));
    }
    ApuMetrics {
        temp_gfx: centi(4),
        temp_soc: centi(6),
        core_temp,
        l3_temp: centi(24),
        gfx_activity: f(u16_at(b, 28)),
        socket_w: mw(40),
        cpu_w: mw(42),
        soc_w: mw(44),
        gfx_w: mw(46),
        core_w,
        avg_gfxclk: f(u16_at(b, 64)),
        avg_socclk: f(u16_at(b, 66)),
        avg_uclk: f(u16_at(b, 68)),
        avg_fclk: f(u16_at(b, 70)),
        core_mhz,
        l3_mhz: f(u16_at(b, 104)),
        throttle_raw: u32_at(b, 108).unwrap_or(0),
    }
}

/// ASIC-independent throttler bits (SMU_THROTTLER_*_BIT, amdgpu_smu.h).
const INDEP_BITS: &[(u32, &str)] = &[
    (0, "PPT0"),
    (1, "PPT1"),
    (2, "PPT2"),
    (3, "PPT3"),
    (4, "SPL"),
    (5, "FPPT"),
    (6, "SPPT"),
    (7, "SPPT_APU"),
    (16, "TDC_GFX"),
    (17, "TDC_SOC"),
    (18, "TDC_MEM"),
    (19, "TDC_VDD"),
    (20, "TDC_CVIP"),
    (21, "EDC_CPU"),
    (22, "EDC_GFX"),
    (23, "APCC"),
    (32, "TEMP_GPU"),
    (33, "TEMP_CORE"),
    (34, "TEMP_MEM"),
    (35, "TEMP_EDGE"),
    (36, "TEMP_HOTSPOT"),
    (37, "TEMP_SOC"),
    (38, "TEMP_VR_GFX"),
    (39, "TEMP_VR_SOC"),
    (40, "TEMP_VR_MEM0"),
    (41, "TEMP_VR_MEM1"),
    (42, "TEMP_LIQUID0"),
    (43, "TEMP_LIQUID1"),
    (44, "VRHOT0"),
    (45, "VRHOT1"),
    (46, "PROCHOT_CPU"),
    (47, "PROCHOT_GFX"),
    (56, "PPM"),
    (57, "FIT"),
];

/// Yellow Carp (Rembrandt) firmware ThrottlerStatus bits (smu13_driver_if_yellow_carp.h).
const YC_BITS: &[(u32, &str)] = &[
    (0, "SPL"),
    (1, "FPPT"),
    (2, "SPPT"),
    (3, "SPPT_APU"),
    (4, "THM_CORE"),
    (5, "THM_GFX"),
    (6, "THM_SOC"),
    (7, "TDC_VDD"),
    (8, "TDC_SOC"),
    (9, "PROCHOT_CPU"),
    (10, "PROCHOT_GFX"),
    (11, "EDC_CPU"),
    (12, "EDC_GFX"),
];

fn decode(v: u64, table: &[(u32, &'static str)]) -> Vec<&'static str> {
    if v == 0 {
        return Vec::new();
    }
    table
        .iter()
        .filter(|(bit, _)| v & (1u64 << bit) != 0)
        .map(|(_, n)| *n)
        .collect()
}

pub fn decode_indep(v: u64) -> Vec<&'static str> {
    decode(v, INDEP_BITS)
}

/// Only Rembrandt (device 0x1681) is known to use the yellow_carp bit layout.
pub fn decode_apu(device_id: u32, v: u32) -> Option<Vec<&'static str>> {
    (device_id == 0x1681).then(|| decode(v as u64, YC_BITS))
}

/// Thermal throttlers are the ones that matter for shutdown forensics.
pub fn is_thermal(name: &str) -> bool {
    name.starts_with("TEMP_")
        || name.starts_with("THM_")
        || name.starts_with("PROCHOT")
        || name.starts_with("VRHOT")
}
