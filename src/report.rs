//! Plain-text CLI output: `rogtop report` (forensics) and `rogtop now` (one sample).

use crate::forensics::{self, Outcome};
use crate::hist::{self, HistPoint};
use crate::hw::{GpuDev, Hw};
use crate::json::JsonWriter;
use crate::metrics::{ApuMetrics, DgpuMetrics};
use crate::sample::{GpuSample, Sample, Sampler, Statics};
use crate::sys;
use crate::util::*;
use std::path::Path;

struct C {
    on: bool,
}
impl C {
    fn p(&self, code: &str, s: &str) -> String {
        if self.on {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }
    fn red(&self, s: &str) -> String {
        self.p("1;31", s)
    }
    fn amber(&self, s: &str) -> String {
        self.p("33", s)
    }
    fn green(&self, s: &str) -> String {
        self.p("32", s)
    }
    fn dim(&self, s: &str) -> String {
        self.p("2", s)
    }
    fn bold(&self, s: &str) -> String {
        self.p("1", s)
    }
}

fn o(v: Option<f32>, unit: &str) -> String {
    v.map(|x| format!("{x:.1}{unit}"))
        .unwrap_or_else(|| "-".into())
}

pub fn report(log_dir: &Path, boots: usize, detail: Option<i64>, minutes: f64) -> Result<()> {
    let c = C { on: sys::is_tty(1) };
    let recs = forensics::scan(boots + 1, log_dir)?;
    println!("{}", c.bold("rogtop boot forensics"));
    println!(
        "{}",
        c.dim(&format!(
            "journal boots analysed: {} · logger dir: {}",
            recs.len(),
            log_dir.display()
        ))
    );
    println!();
    println!(
        "{}",
        c.dim(" IDX  START                END       UPTIME   OUTCOME")
    );
    for r in &recs {
        let outcome = format!("{} {}", r.outcome.glyph(), r.outcome.label());
        let outcome = match r.outcome.severity() {
            0 => c.green(&outcome),
            1 => c.amber(&outcome),
            _ => c.red(&outcome),
        };
        println!(
            " {:>3}  {}  {}  {:>7}  {}{}",
            r.index,
            fmt_ymd_hms(r.first_s),
            fmt_hms(r.last_s),
            fmt_dur(r.last_s - r.first_s),
            outcome,
            if r.log_file.is_some() {
                c.dim("  [telemetry]")
            } else {
                String::new()
            }
        );
        if r.outcome == Outcome::Running {
            continue;
        }
        println!("        {}", c.dim(&r.summary));
        if let Some(i) = &r.initiator {
            println!("        {} {}", c.dim("trigger:"), i);
        }
        for (t, m) in r.evidence.iter().take(6) {
            println!("        {} {}", c.dim(&fmt_hms(*t)), m);
        }
        if let Some(rr) = &r.reset_reason_next {
            println!("        {} {}", c.dim("next boot reset reason:"), rr);
        }
        if let Some(n) = r.next_first_s {
            println!(
                "        {} {}",
                c.dim("powered back on after:"),
                fmt_dur(n - r.last_s)
            );
        }
        if r.outcome == Outcome::Unclean {
            println!("        {}", c.dim("last journal lines:"));
            for (t, m) in r.tail.iter().rev().take(4).rev() {
                println!("          {} {}", c.dim(&fmt_hms(*t)), truncate(m, 110));
            }
        }
    }
    let ps = forensics::pstore_entries();
    println!();
    println!(
        "{} {}",
        c.dim("pstore:"),
        if ps.is_empty() {
            "empty".to_string()
        } else {
            ps.join(", ")
        }
    );

    let target = detail.or_else(|| {
        recs.iter()
            .find(|r| r.index != 0 && r.log_file.is_some())
            .map(|r| r.index)
    });
    if let Some(idx) = target {
        let Some(r) = recs.iter().find(|r| r.index == idx) else {
            println!("boot {idx} not in the analysed range");
            return Ok(());
        };
        println!();
        match &r.log_file {
            None => println!(
                "{}",
                c.dim(&format!(
                    "boot {idx}: no logger telemetry (the logger was not running)"
                ))
            ),
            Some(p) => {
                let tail = hist::parse_log_tail(p, minutes * 60.0).ctx("reading log")?;
                println!(
                    "{}",
                    c.bold(&format!(
                        "telemetry · boot {idx} · final {minutes:.0} min · {}",
                        p.display()
                    ))
                );
                if tail.ended_with_stop {
                    println!(
                        "{}",
                        c.green("logger received SIGTERM: user space shut down in an orderly way")
                    );
                } else if r.index != 0 {
                    println!(
                        "{}",
                        c.red(
                            "logger output stops abruptly (no stop marker): the system died under it"
                        )
                    );
                }
                print_rows(&c, &tail.rows);
            }
        }
    }
    Ok(())
}

fn print_rows(c: &C, rows: &[HistPoint]) {
    let Some(last) = rows.last() else {
        println!("(no rows)");
        return;
    };
    let p60 = |f: fn(&HistPoint) -> Option<f32>| hist::max_since(rows, last.t - 60.0, f);
    println!(
        "peaks in final 60 s: junction {} · edge {} · Tctl {} · dGPU {} · APU {} · fans {}/{} rpm",
        o(p60(|r| r.junction), "°C"),
        o(p60(|r| r.edge), "°C"),
        o(p60(|r| r.tctl), "°C"),
        o(p60(|r| r.dgpu_w), "W"),
        o(p60(|r| r.apu_w), "W"),
        o(p60(|r| r.fan_cpu), ""),
        o(p60(|r| r.fan_gpu), "")
    );
    println!(
        "{}",
        c.dim("TIME      JUNC   EDGE   MEM    TCTL   dGPU-W  APU-W  BUSY  FAN-C  FAN-G  THROTTLE")
    );
    let step = (rows.len() / 40).max(1);
    let mut shown: Vec<&HistPoint> = rows.iter().step_by(step).collect();
    if shown.last().map(|r| r.t) != Some(last.t) {
        shown.push(last);
    }
    for r in shown {
        let junc = o(r.junction, "");
        let junc = if r.junction.is_some_and(|j| j >= 100.0) {
            c.red(&format!("{junc:>6}"))
        } else {
            format!("{junc:>6}")
        };
        println!(
            "{}  {} {:>6} {:>6} {:>6} {:>7} {:>6} {:>5} {:>6} {:>6}  {}",
            fmt_hms(r.t),
            junc,
            o(r.edge, ""),
            o(r.mem, ""),
            o(r.tctl, ""),
            o(r.dgpu_w, ""),
            o(r.apu_w, ""),
            r.dgpu_busy
                .map(|v| format!("{v:.0}%"))
                .unwrap_or_else(|| "-".into()),
            r.fan_cpu
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "-".into()),
            r.fan_gpu
                .map(|v| format!("{v:.0}"))
                .unwrap_or_else(|| "-".into()),
            r.dgpu_throttle
        );
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}

pub fn now(json: bool) -> Result<()> {
    let mut sp = Sampler::new();
    sp.collect_statics = json;
    sp.sample();
    std::thread::sleep(std::time::Duration::from_millis(250));
    let s = sp.sample();
    if json {
        println!("{}", format_now_json(&sp.hw, &sp.statics, &s));
        return Ok(());
    }
    let f = |v: Option<f64>, u: &str| {
        v.map(|x| format!("{x:.1}{u}"))
            .unwrap_or_else(|| "-".into())
    };
    println!(
        "{} · {} · profile {}",
        sp.hw.product,
        sp.hw.cpu_short(),
        s.profile.as_deref().unwrap_or("")
    );
    println!(
        "CPU   Tctl {}  ACPI {}  util {}  APU {}",
        f(s.cpu.tctl, "°C"),
        f(s.acpi_temp, "°C"),
        f(s.cpu.util, "%"),
        f(s.apu.as_ref().and_then(|a| a.socket_w), "W")
    );
    match s.dgpu_active() {
        Some(g) => println!(
            "dGPU  junction {}  edge {}  mem {}  power {}  busy {}  throttle [{}]",
            f(g.junction, "°C"),
            f(g.edge, "°C"),
            f(g.mem, "°C"),
            f(g.power_w, "W"),
            f(g.busy, "%"),
            g.throttle.join(" ")
        ),
        None => println!(
            "dGPU  {}",
            s.dgpu
                .as_ref()
                .map(|g| g.state.as_str())
                .unwrap_or("not found")
        ),
    }
    println!(
        "fans  cpu {} rpm  gpu {} rpm",
        s.fan_cpu.unwrap_or(0),
        s.fan_gpu.unwrap_or(0)
    );
    println!(
        "power AC {}  battery {}% {}",
        s.power
            .ac_online
            .map(|a| if a { "online" } else { "offline" })
            .unwrap_or("?"),
        s.power.bat_pct.unwrap_or(0.0),
        s.power.bat_status.as_deref().unwrap_or("")
    );
    Ok(())
}

// ──────────────────────── JSON output for `rogtop now --json` ────────────────────────

fn write_gpu_dev(j: &mut JsonWriter, g: &GpuDev) {
    j.obj_begin();
    j.kv_str("pci", &g.pci);
    j.kv_str("dev", &g.dev.to_string_lossy());
    j.kv_str("hwmon", &g.hwmon.to_string_lossy());
    j.kv_str("name", &g.name);
    j.kv_u32("device_id", g.device_id);
    j.kv_u32("revision", g.revision);
    j.kv_bool("is_apu", g.is_apu);
    j.kv_bool("boot_vga", g.boot_vga);
    j.key("temp_idx");
    j.arr_begin();
    for (lbl, idx) in &g.temp_idx {
        j.elem_arr_begin();
        j.elem_str(lbl);
        j.elem_u64(*idx as u64);
        j.arr_end();
    }
    j.arr_end();
    j.obj_end();
}

fn write_hw(j: &mut JsonWriter, hw: &Hw) {
    j.obj_begin();
    match &hw.dgpu {
        Some(g) => {
            j.key("dgpu");
            write_gpu_dev(j, g);
        }
        None => j.kv_null("dgpu"),
    }
    match &hw.igpu {
        Some(g) => {
            j.key("igpu");
            write_gpu_dev(j, g);
        }
        None => j.kv_null("igpu"),
    }
    j.kv_opt_path("k10temp", hw.k10temp.as_deref());
    j.kv_opt_path("acpitz", hw.acpitz.as_deref());
    j.kv_opt_path("asus_fans", hw.asus_fans.as_deref());
    j.key("fans");
    j.arr_begin();
    for (l, p) in &hw.fans {
        j.elem_arr_begin();
        j.elem_str(l);
        j.elem_str(&p.to_string_lossy());
        j.arr_end();
    }
    j.arr_end();
    j.kv_opt_path("fan_curves", hw.fan_curves.as_deref());
    j.kv_opt_path("nvme", hw.nvme.as_deref());
    j.kv_opt_path("wifi", hw.wifi.as_deref());
    j.kv_opt_path("battery", hw.battery.as_deref());
    j.kv_opt_path("ac", hw.ac.as_deref());
    j.key("usbc");
    j.arr_begin();
    for u in &hw.usbc {
        j.elem_str(&u.to_string_lossy());
    }
    j.arr_end();
    j.kv_opt_path("armoury", hw.armoury.as_deref());
    j.kv_opt_path("platform_profile", hw.platform_profile.as_deref());
    j.kv_str("cpu_model", &hw.cpu_model);
    j.kv_u64("ncpu", hw.ncpu as u64);
    j.key("core_of_cpu");
    j.arr_begin();
    for &c in &hw.core_of_cpu {
        j.elem_u64(c as u64);
    }
    j.arr_end();
    j.kv_u64("ncores", hw.ncores as u64);
    j.kv_str("product", &hw.product);
    j.kv_str("board", &hw.board);
    j.kv_str("bios", &hw.bios);
    j.kv_str("kernel", &hw.kernel);
    j.kv_str("os", &hw.os);
    j.kv_str("hostname", &hw.hostname);
    j.kv_u64("mem_total_kb", hw.mem_total_kb);
    j.obj_end();
}

fn write_statics(j: &mut JsonWriter, st: &Statics) {
    j.obj_begin();
    j.key("dgpu_limits");
    j.obj_begin();
    let mut keys: Vec<&String> = st.dgpu_limits.keys().collect();
    small_sort_by(&mut keys, |a, b| a.cmp(b));
    for k in keys {
        let v = &st.dgpu_limits[k];
        j.key(k);
        j.obj_begin();
        j.kv_opt_f64("crit", v.crit);
        j.kv_opt_f64("emergency", v.emergency);
        j.obj_end();
    }
    j.obj_end();
    match st.dgpu_cap {
        Some(c) => {
            j.key("dgpu_cap");
            j.arr_begin();
            for x in c {
                j.elem_f64(x);
            }
            j.arr_end();
        }
        None => j.kv_null("dgpu_cap"),
    }
    j.kv_opt_f64("nvme_crit", st.nvme_crit);
    j.key("acpi_trips");
    j.arr_begin();
    for (t, v) in &st.acpi_trips {
        j.elem_arr_begin();
        j.elem_str(t);
        j.elem_f64(*v);
        j.arr_end();
    }
    j.arr_end();
    j.key("fan_curves");
    j.arr_begin();
    for fc in &st.fan_curves {
        j.elem_obj_begin();
        j.kv_str("name", &fc.name);
        j.kv_opt_i64("mode", fc.mode);
        j.key("points");
        j.arr_begin();
        for (t, d) in &fc.points {
            j.elem_arr_begin();
            j.elem_f64(*t);
            j.elem_f64(*d);
            j.arr_end();
        }
        j.arr_end();
        j.obj_end();
    }
    j.arr_end();
    j.key("armoury");
    j.arr_begin();
    for a in &st.armoury {
        j.elem_obj_begin();
        j.kv_str("name", &a.name);
        j.kv_str("display", &a.display);
        j.kv_str("current", &a.current);
        j.kv_opt_str("default", a.default.as_deref());
        j.kv_opt_str("min", a.min.as_deref());
        j.kv_opt_str("max", a.max.as_deref());
        j.kv_opt_str("possible", a.possible.as_deref());
        j.obj_end();
    }
    j.arr_end();
    j.kv_opt_str("profile_choices", st.profile_choices.as_deref());
    j.kv_opt_f64("bat_full_wh", st.bat_full_wh);
    j.kv_opt_f64("bat_design_wh", st.bat_design_wh);
    j.kv_opt_i64("bat_cycles", st.bat_cycles);
    j.kv_opt_i64("bat_limit", st.bat_limit);
    j.kv_opt_str("bat_tech", st.bat_tech.as_deref());
    j.key("cpu");
    j.obj_begin();
    j.kv_opt_str("driver", st.cpu.driver.as_deref());
    j.kv_opt_str("pstate", st.cpu.pstate.as_deref());
    j.kv_opt_str("governor", st.cpu.governor.as_deref());
    j.kv_opt_str("epp", st.cpu.epp.as_deref());
    j.kv_opt_str("boost", st.cpu.boost.as_deref());
    j.kv_opt_f64("min_mhz", st.cpu.min_mhz);
    j.kv_opt_f64("max_mhz", st.cpu.max_mhz);
    j.obj_end();
    j.kv_u64("generation", st.generation);
    j.obj_end();
}

fn write_dgpu_metrics(j: &mut JsonWriter, m: &DgpuMetrics) {
    j.obj_begin();
    j.kv_opt_f64("temp_edge", m.temp_edge);
    j.kv_opt_f64("temp_hotspot", m.temp_hotspot);
    j.kv_opt_f64("temp_mem", m.temp_mem);
    j.kv_opt_f64("temp_vrgfx", m.temp_vrgfx);
    j.kv_opt_f64("temp_vrsoc", m.temp_vrsoc);
    j.kv_opt_f64("temp_vrmem", m.temp_vrmem);
    j.kv_opt_f64("gfx_activity", m.gfx_activity);
    j.kv_opt_f64("umc_activity", m.umc_activity);
    j.kv_opt_f64("mm_activity", m.mm_activity);
    j.kv_opt_f64("socket_power_w", m.socket_power_w);
    j.kv_opt_f64("avg_gfxclk", m.avg_gfxclk);
    j.kv_opt_f64("cur_gfxclk", m.cur_gfxclk);
    j.kv_opt_f64("cur_socclk", m.cur_socclk);
    j.kv_opt_f64("cur_uclk", m.cur_uclk);
    j.kv_u32("throttle_raw", m.throttle_raw);
    j.kv_u64("indep_throttle", m.indep_throttle);
    j.kv_opt_f64("fan_rpm", m.fan_rpm);
    j.kv_opt_u16("pcie_width", m.pcie_width);
    j.kv_opt_f64("pcie_gts", m.pcie_gts);
    j.kv_opt_f64("voltage_soc_mv", m.voltage_soc_mv);
    j.kv_opt_f64("voltage_gfx_mv", m.voltage_gfx_mv);
    j.kv_opt_f64("voltage_mem_mv", m.voltage_mem_mv);
    j.obj_end();
}

fn write_apu_metrics(j: &mut JsonWriter, a: &ApuMetrics) {
    j.obj_begin();
    j.kv_opt_f64("temp_gfx", a.temp_gfx);
    j.kv_opt_f64("temp_soc", a.temp_soc);
    j.key("core_temp");
    j.arr_begin();
    for &v in &a.core_temp {
        j.elem_opt_f64(v);
    }
    j.arr_end();
    j.kv_opt_f64("l3_temp", a.l3_temp);
    j.kv_opt_f64("gfx_activity", a.gfx_activity);
    j.kv_opt_f64("socket_w", a.socket_w);
    j.kv_opt_f64("cpu_w", a.cpu_w);
    j.kv_opt_f64("soc_w", a.soc_w);
    j.kv_opt_f64("gfx_w", a.gfx_w);
    j.key("core_w");
    j.arr_begin();
    for &v in &a.core_w {
        j.elem_opt_f64(v);
    }
    j.arr_end();
    j.kv_opt_f64("avg_gfxclk", a.avg_gfxclk);
    j.kv_opt_f64("avg_socclk", a.avg_socclk);
    j.kv_opt_f64("avg_uclk", a.avg_uclk);
    j.kv_opt_f64("avg_fclk", a.avg_fclk);
    j.key("core_mhz");
    j.arr_begin();
    for &v in &a.core_mhz {
        j.elem_opt_f64(v);
    }
    j.arr_end();
    j.kv_opt_f64("l3_mhz", a.l3_mhz);
    j.kv_u32("throttle_raw", a.throttle_raw);
    j.obj_end();
}

fn write_gpu_sample(j: &mut JsonWriter, g: &GpuSample) {
    j.obj_begin();
    j.kv_str(
        "state",
        match g.state {
            crate::sample::GpuState::Unknown => "Unknown",
            crate::sample::GpuState::Active => "Active",
            crate::sample::GpuState::IdlePoll => "IdlePoll",
            crate::sample::GpuState::Suspended => "Suspended",
        },
    );
    j.kv_f64("age_s", g.age_s);
    j.kv_opt_f64("edge", g.edge);
    j.kv_opt_f64("junction", g.junction);
    j.kv_opt_f64("mem", g.mem);
    j.kv_opt_f64("power_w", g.power_w);
    j.kv_opt_f64("cap_w", g.cap_w);
    j.kv_opt_f64("sclk", g.sclk);
    j.kv_opt_f64("mclk", g.mclk);
    j.kv_opt_f64("vdd_mv", g.vdd_mv);
    j.kv_opt_f64("vddnb_mv", g.vddnb_mv);
    j.kv_opt_f64("busy", g.busy);
    j.kv_opt_f64("mem_busy", g.mem_busy);
    j.kv_opt_u64("vram_used", g.vram_used);
    j.kv_opt_u64("vram_total", g.vram_total);
    j.key("throttle");
    j.arr_begin();
    for &t in &g.throttle {
        j.elem_str(t);
    }
    j.arr_end();
    match &g.metrics {
        Some(m) => {
            j.key("metrics");
            write_dgpu_metrics(j, m);
        }
        None => j.kv_null("metrics"),
    }
    j.obj_end();
}

fn write_sample(j: &mut JsonWriter, s: &Sample) {
    j.obj_begin();
    j.kv_i64("ts_ms", s.ts_ms);
    j.kv_f64("uptime_s", s.uptime_s);
    j.kv_opt_str("profile", s.profile.as_deref());
    j.key("cpu");
    j.obj_begin();
    j.kv_opt_f64("util", s.cpu.util);
    j.key("per_cpu");
    j.arr_begin();
    for &v in &s.cpu.per_cpu {
        j.elem_f64(v);
    }
    j.arr_end();
    j.key("mhz");
    j.arr_begin();
    for &v in &s.cpu.mhz {
        j.elem_f64(v);
    }
    j.arr_end();
    j.kv_opt_f64("tctl", s.cpu.tctl);
    j.key("load");
    j.arr_begin();
    for v in s.cpu.load {
        j.elem_f64(v);
    }
    j.arr_end();
    j.kv_u64("mem_total_kb", s.cpu.mem_total_kb);
    j.kv_u64("mem_avail_kb", s.cpu.mem_avail_kb);
    j.obj_end();
    match &s.apu {
        Some(a) => {
            j.key("apu");
            write_apu_metrics(j, a);
        }
        None => j.kv_null("apu"),
    }
    j.key("apu_throttle");
    j.arr_begin();
    for &t in &s.apu_throttle {
        j.elem_str(t);
    }
    j.arr_end();
    match &s.igpu {
        Some(g) => {
            j.key("igpu");
            write_gpu_sample(j, g);
        }
        None => j.kv_null("igpu"),
    }
    match &s.dgpu {
        Some(g) => {
            j.key("dgpu");
            write_gpu_sample(j, g);
        }
        None => j.kv_null("dgpu"),
    }
    j.kv_opt_u32("fan_cpu", s.fan_cpu);
    j.kv_opt_u32("fan_gpu", s.fan_gpu);
    j.kv_opt_f64("acpi_temp", s.acpi_temp);
    j.kv_opt_f64("nvme_temp", s.nvme_temp);
    j.kv_opt_f64("wifi_temp", s.wifi_temp);
    j.key("power");
    j.obj_begin();
    j.kv_opt_bool("ac_online", s.power.ac_online);
    j.kv_opt_f64("bat_pct", s.power.bat_pct);
    j.kv_opt_str("bat_status", s.power.bat_status.as_deref());
    j.kv_opt_f64("bat_w", s.power.bat_w);
    j.kv_opt_f64("bat_v", s.power.bat_v);
    j.kv_opt_f64("bat_wh", s.power.bat_wh);
    j.kv_opt_str("usbc", s.power.usbc.as_deref());
    j.obj_end();
    j.obj_end();
}

fn format_now_json(hw: &Hw, st: &Statics, s: &Sample) -> String {
    let mut j = JsonWriter::new();
    j.obj_begin();
    j.key("hw");
    write_hw(&mut j, hw);
    j.key("statics");
    write_statics(&mut j, st);
    j.key("sample");
    write_sample(&mut j, s);
    j.obj_end();
    j.buf
}
