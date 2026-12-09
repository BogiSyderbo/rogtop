//! DASH tab: thermals, dGPU, temperature history, CPU cores, fans, power, battery.

use super::App;
use super::canvas::*;
use crate::hist::HistPoint;
use crate::sample::GpuState;
use crate::util::*;

pub fn draw(c: &mut Canvas, app: &App, area: Rect) {
    let h_top = 11u16.min(area.h);
    let h_bot = 6u16.min(area.h.saturating_sub(h_top));
    let h_mid = area.h.saturating_sub(h_top + h_bot);

    let row_a = Rect::new(area.x, area.y, area.w, h_top);
    let row_b = Rect::new(area.x, area.y + h_top, area.w, h_mid);
    let row_c = Rect::new(area.x, area.y + h_top + h_mid, area.w, h_bot);

    let (therm, gpu) = row_a.hsplit_pct(47);
    let (chart, cpu) = row_b.hsplit_pct(60);
    let (fans, power, bat) = row_c.hsplit3();

    thermals(c, app, therm);
    dgpu(c, app, gpu);
    temp_chart(c, app, chart);
    cpu_panel(c, app, cpu);
    fans_panel(c, app, fans);
    power_panel(c, app, power);
    battery_panel(c, app, bat);
}

struct TRow {
    dev: &'static str,
    name: &'static str,
    v: Option<f64>,
    warn: f64,
    crit: f64,
    limit: Option<f64>,
    peak: Option<f64>,
    note: Option<&'static str>,
}

fn thermals(c: &mut Canvas, app: &App, area: Rect) {
    let inner = c.draw_box(area, "THERMALS", &[("scale 30-110°C │ limit ", Style::DIM)]);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let s = app.sample.as_ref();
    let stc = &app.sampler.statics;
    let dga = s.and_then(|s| s.dgpu_active());
    let susp = s
        .and_then(|s| s.dgpu.as_ref())
        .is_some_and(|g| g.state == GpuState::Suspended);
    let (jl, el, ml) = (stc.limit("junction"), stc.limit("edge"), stc.limit("mem"));
    let trip = |name: &str| {
        stc.acpi_trips
            .iter()
            .find(|(t, _)| t == name)
            .map(|(_, v)| *v)
    };
    let d3 = susp.then_some("D3cold");
    let rows = [
        TRow {
            dev: "dGPU",
            name: "junction",
            v: dga.and_then(|g| g.junction),
            warn: 90.0,
            crit: jl.crit.unwrap_or(100.0),
            limit: Some(stc.swctf()),
            peak: app.peak("junction"),
            note: d3,
        },
        TRow {
            dev: "dGPU",
            name: "edge",
            v: dga.and_then(|g| g.edge),
            warn: 80.0,
            crit: el.crit.unwrap_or(100.0),
            limit: el.emergency.or(Some(105.0)),
            peak: app.peak("edge"),
            note: d3,
        },
        TRow {
            dev: "dGPU",
            name: "memory",
            v: dga.and_then(|g| g.mem),
            warn: 85.0,
            crit: ml.crit.unwrap_or(100.0),
            limit: ml.emergency.or(Some(105.0)),
            peak: app.peak("mem"),
            note: d3,
        },
        TRow {
            dev: "CPU",
            name: "Tctl",
            v: s.and_then(|s| s.cpu.tctl),
            warn: 85.0,
            crit: 95.0,
            limit: Some(95.0),
            peak: app.peak("tctl"),
            note: None,
        },
        TRow {
            dev: "CPU",
            name: "core max",
            v: s.and_then(|s| s.apu.as_ref()).and_then(|a| a.core_tmax()),
            warn: 85.0,
            crit: 95.0,
            limit: Some(95.0),
            peak: app.peak("core"),
            note: None,
        },
        TRow {
            dev: "APU",
            name: "gfx edge",
            v: s.and_then(|s| s.igpu.as_ref()).and_then(|g| g.edge),
            warn: 85.0,
            crit: 95.0,
            limit: Some(95.0),
            peak: app.peak("igpu"),
            note: None,
        },
        TRow {
            dev: "ACPI",
            name: "THRM",
            v: s.and_then(|s| s.acpi_temp),
            warn: 90.0,
            crit: trip("passive").unwrap_or(100.0),
            limit: trip("critical"),
            peak: app.peak("acpi"),
            note: None,
        },
        TRow {
            dev: "NVMe",
            name: "composite",
            v: s.and_then(|s| s.nvme_temp),
            warn: 65.0,
            crit: stc.nvme_crit.unwrap_or(80.0),
            limit: stc.nvme_crit,
            peak: app.peak("nvme"),
            note: None,
        },
        TRow {
            dev: "WiFi",
            name: "radio",
            v: s.and_then(|s| s.wifi_temp),
            warn: 65.0,
            crit: 85.0,
            limit: None,
            peak: app.peak("wifi"),
            note: None,
        },
    ];
    let w = inner.w as usize;
    let show_peak = w >= 58;
    let fixed = 5 + 9 + 1 + 1 + 7 + 5 + if show_peak { 7 } else { 0 };
    let bar_w = w.saturating_sub(fixed).max(4) as u16;
    let mx = inner.right();
    for (i, r) in rows.iter().take(inner.h as usize).enumerate() {
        let y = inner.y + i as u16;
        let mut x = inner.x;
        x = c.puts(x, y, mx, &pad(r.dev, 5), Style::DIM);
        x = c.puts(x, y, mx, &pad(r.name, 9), Style::PLAIN);
        x = c.puts(x, y, mx, " ", Style::PLAIN);
        let col =
            r.v.map(|v| heat(v, r.warn, r.crit))
                .unwrap_or(Color::Default);
        x = c.draw_bar(x, y, bar_w, r.v, 30.0, 110.0, col, r.limit);
        x = c.puts(x, y, mx, " ", Style::PLAIN);
        match (r.note, r.v) {
            (Some(n), None) => {
                x = c.puts(x, y, mx, &rpad(n, 7), Style::bold(Color::Cyan));
            }
            (_, Some(v)) => {
                let mut st = Style::bold(heat(v, r.warn, r.crit));
                if v >= r.crit {
                    st = st.rev();
                }
                x = c.puts(x, y, mx, &temp_str(Some(v)), st);
            }
            _ => {
                x = c.puts(x, y, mx, &temp_str(None), Style::DIM);
            }
        }
        let lim = r
            .limit
            .map(|l| format!(" /{l:<3.0}"))
            .unwrap_or_else(|| "     ".into());
        x = c.puts(x, y, mx, &lim, Style::DIM);
        if show_peak {
            let pk = r
                .peak
                .map(|p| format!(" ↑{p:5.1}"))
                .unwrap_or_else(|| "  ↑ -- ".into());
            c.puts(x, y, mx, &pk, Style::DIM);
        }
    }
}

fn pcie_gen(gts: f64) -> &'static str {
    match gts as u32 {
        0..=3 => "1.0",
        4..=6 => "2.0",
        7..=10 => "3.0",
        11..=20 => "4.0",
        _ => "5.0",
    }
}

fn dgpu(c: &mut Canvas, app: &App, area: Rect) {
    let s = app.sample.as_ref();
    let dev = app.sampler.hw.dgpu.as_ref();
    let g = s.and_then(|s| s.dgpu.as_ref());
    let title = format!(
        "dGPU · {}",
        dev.map(|d| d.short_name()).unwrap_or("not found")
    );
    let (st_txt, st_style) = match g.map(|g| g.state) {
        Some(GpuState::Active) => (" ● ACTIVE ", Style::bold(Color::Green)),
        Some(GpuState::IdlePoll) => (" ◐ IDLE 15s ", Style::bold(Color::Yellow)),
        Some(GpuState::Suspended) => (" ○ D3COLD ", Style::bold(Color::Cyan)),
        _ => (" ? ", Style::DIM),
    };
    let pci_s = format!("{} ", dev.map(|d| d.pci.as_str()).unwrap_or(""));
    let inner = c.draw_box(area, &title, &[(st_txt, st_style), (&pci_s, Style::DIM)]);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let mx = inner.right();
    let Some(g) = g else {
        c.puts(
            inner.x,
            inner.y,
            mx,
            "no discrete AMD GPU found",
            Style::DIM,
        );
        return;
    };
    if g.state == GpuState::Suspended {
        let mut y = inner.y + 1;
        if y < inner.bottom() {
            let x = c.puts(inner.x, y, mx, "D3cold", Style::bold(Color::Cyan));
            c.puts(
                x,
                y,
                mx,
                " - powered down by runtime PM, drawing ~0 W.",
                Style::PLAIN,
            );
            y += 1;
        }
        if y < inner.bottom() {
            c.puts(
                inner.x,
                y,
                mx,
                "Sensors are not polled while it sleeps: any read would wake it.",
                Style::DIM,
            );
            y += 1;
        }
        if y < inner.bottom() {
            c.puts(
                inner.x,
                y,
                mx,
                "It wakes as soon as a game or app renders on it.",
                Style::DIM,
            );
        }
        return;
    }

    let w = inner.w as usize;
    let m = g.metrics.as_ref();
    let mut y = inner.y;

    // Line 1: clocks & volts & PCIe
    if y < inner.bottom() {
        let mut x = inner.x;
        x = c.puts(x, y, mx, "GFX ", Style::DIM);
        x = c.puts(x, y, mx, &format!("{:>4}", num(g.sclk, 0, "")), Style::BOLD);
        x = c.puts(x, y, mx, " MHz  MEM ", Style::DIM);
        x = c.puts(x, y, mx, &format!("{:>4}", num(g.mclk, 0, "")), Style::BOLD);
        x = c.puts(x, y, mx, " MHz  VDD ", Style::DIM);
        x = c.puts(x, y, mx, &num(g.vdd_mv, 0, ""), Style::BOLD);
        x = c.puts(x, y, mx, " mV", Style::DIM);
        if let Some((wd, gts)) = m.and_then(|m| Some((m.pcie_width?, m.pcie_gts?))) {
            x = c.puts(x, y, mx, "  PCIe ", Style::DIM);
            c.puts(x, y, mx, &format!("{} x{wd}", pcie_gen(gts)), Style::PLAIN);
        }
        y += 1;
    }

    // Line 2: load & VRAM
    let bw = w.saturating_sub(10 + 20).max(6) as u16;
    if y < inner.bottom() {
        let mut x = inner.x;
        x = c.puts(x, y, mx, "LOAD     ", Style::DIM);
        x = c.draw_bar(x, y, bw, g.busy, 0.0, 100.0, Color::Cyan, None);
        x = c.puts(
            x,
            y,
            mx,
            &format!(" {:>3}%", num(g.busy, 0, "")),
            Style::bold(Color::Cyan),
        );
        if let (Some(u), Some(t)) = (g.vram_used, g.vram_total) {
            c.puts(
                x,
                y,
                mx,
                &format!(
                    "  VRAM {:.1}/{:.0}G",
                    u as f64 / 1073741824.0,
                    t as f64 / 1073741824.0
                ),
                Style::DIM,
            );
        }
        y += 1;
    }

    // Line 3: power vs cap
    let cap = g
        .cap_w
        .or(app.sampler.statics.dgpu_cap.map(|c| c[0]))
        .unwrap_or(100.0);
    let cap_max = app
        .sampler
        .statics
        .dgpu_cap
        .map(|c| c[3])
        .unwrap_or(cap)
        .max(cap);
    if y < inner.bottom() {
        let mut x = inner.x;
        x = c.puts(x, y, mx, "POWER    ", Style::DIM);
        let pcol = g
            .power_w
            .map(|pw| heat(pw, cap * 0.8, cap))
            .unwrap_or(Color::Default);
        x = c.draw_bar(x, y, bw, g.power_w, 0.0, cap_max, pcol, Some(cap));
        x = c.puts(
            x,
            y,
            mx,
            &format!(" {:>5}", num(g.power_w, 1, "")),
            Style::BOLD,
        );
        c.puts(
            x,
            y,
            mx,
            &format!(" W  cap {cap:.0}/{cap_max:.0}"),
            Style::DIM,
        );
        y += 1;
    }

    // Line 4: headroom to SW CTF
    let swctf = app.sampler.statics.swctf();
    let margin = g.junction.map(|j| swctf - j);
    if y < inner.bottom() {
        let mut x = inner.x;
        x = c.puts(x, y, mx, "HEADROOM ", Style::bold(Color::Red));
        let mcol = margin.map(margin_color).unwrap_or(Color::Default);
        x = c.draw_bar(
            x,
            y,
            w.saturating_sub(9 + 23).max(6) as u16,
            margin.map(|m| m.max(0.0)),
            0.0,
            50.0,
            mcol,
            None,
        );
        match margin {
            Some(mg) => {
                x = c.puts(x, y, mx, &format!(" {mg:>5.1}°C"), Style::bold(mcol));
                c.puts(x, y, mx, &format!(" to SWCTF {swctf:.0}"), Style::DIM);
            }
            None => {
                c.puts(x, y, mx, " --", Style::DIM);
            }
        }
        y += 1;
    }

    // Line 5: throttle flags
    if y < inner.bottom() {
        let x = c.puts(inner.x, y, mx, "THROTTLE ", Style::DIM);
        c.draw_throttles(x, y, mx, &g.throttle);
        y += 1;
    }

    // Line 6: SMU / idle poll note
    if y < inner.bottom() {
        if g.state == GpuState::IdlePoll {
            c.puts(
                inner.x,
                y,
                mx,
                &format!(
                    "idle: polled every 15 s so it can reach D3cold (values {:.0}s old)",
                    g.age_s
                ),
                Style::fg(Color::Yellow),
            );
        } else {
            let mut x = c.puts(inner.x, y, mx, "SMU      ", Style::DIM);
            if let Some(m) = m {
                x = c.puts(x, y, mx, "hotspot ", Style::DIM);
                x = c.puts(x, y, mx, &num(m.temp_hotspot, 0, "°"), Style::PLAIN);
                for (n, v) in [
                    (" VRgfx ", m.temp_vrgfx),
                    (" VRsoc ", m.temp_vrsoc),
                    (" VRmem ", m.temp_vrmem),
                ] {
                    if v.is_some() {
                        x = c.puts(x, y, mx, n, Style::DIM);
                        x = c.puts(x, y, mx, &num(v, 0, "°"), Style::PLAIN);
                    }
                }
                x = c.puts(x, y, mx, "  umc ", Style::DIM);
                x = c.puts(x, y, mx, &num(m.umc_activity, 0, "%"), Style::PLAIN);
                x = c.puts(x, y, mx, "  socket ", Style::DIM);
                c.puts(x, y, mx, &num(m.socket_power_w, 0, " W"), Style::PLAIN);
            } else {
                c.puts(x, y, mx, "gpu_metrics not available", Style::DIM);
            }
        }
        y += 1;
    }

    // Remaining rows: junction sparkline
    let rem_h = inner.bottom().saturating_sub(y);
    if rem_h >= 1 && inner.w > 12 {
        c.puts(inner.x, y, inner.x + 9, "junction", Style::DIM);
        let sp_w = inner.w - 9;
        if rem_h >= 2 {
            c.puts(
                inner.x,
                y + 1,
                inner.x + 9,
                &fmt_dur(sp_w as f64 * app.interval_ms as f64 / 1000.0),
                Style::DIM,
            );
        }
        let n = sp_w as usize;
        let mut data: Vec<u64> = app
            .hist
            .iter()
            .rev()
            .take(n)
            .map(|p| {
                p.junction
                    .map(|j| (j as f64 - 30.0).max(0.0) as u64)
                    .unwrap_or(0)
            })
            .collect();
        data.reverse();
        let col = g
            .junction
            .map(|j| heat(j, 90.0, 100.0))
            .unwrap_or(Color::Default);
        c.draw_sparkline(Rect::new(inner.x + 9, y, sp_w, rem_h), &data, 80, col);
    }
}

fn temp_chart(c: &mut Canvas, app: &App, area: Rect) {
    let now = app.hist.back().map(|p| p.t).unwrap_or_else(now_s);
    let win = app.window_s;
    let pts = |sel: fn(&HistPoint) -> Option<f32>| -> Vec<(f64, f64)> {
        app.hist
            .iter()
            .filter(|p| p.t >= now - win)
            .filter_map(|p| sel(p).map(|v| (p.t - now, v as f64)))
            .collect()
    };
    let junc = pts(|p| p.junction);
    let edge = pts(|p| p.edge);
    let mem = pts(|p| p.mem);
    let tctl = pts(|p| p.tctl);
    let swctf = app.sampler.statics.swctf();
    let crit = app.sampler.statics.limit("junction").crit.unwrap_or(100.0);

    let (mn, mx_v) = junc
        .iter()
        .chain(&edge)
        .chain(&mem)
        .chain(&tctl)
        .map(|p| p.1)
        .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(v), b.max(v)));
    let ymin = if mn < 30.0 {
        (mn / 10.0).floor() * 10.0
    } else {
        30.0
    };
    let ymax = if mx_v > 110.0 {
        (mx_v / 10.0).ceil() * 10.0
    } else {
        110.0
    };

    let sw_lbl = format!(" SW CTF {swctf:.0} ");
    let title = format!("TEMPERATURE · {win:.0}s");
    let inner = c.draw_box(
        area,
        &title,
        &[
            ("─", Style::fg(Color::Red)),
            (" junc ", Style::DIM),
            ("─", Style::fg(Color::Yellow)),
            (" edge ", Style::DIM),
            ("─", Style::fg(Color::Magenta)),
            (" mem ", Style::DIM),
            ("─", Style::fg(Color::Cyan)),
            (" Tctl ", Style::DIM),
            ("┄", Style::fg(Color::Red)),
            (&sw_lbl, Style::DIM),
        ],
    );
    let xl0 = format!("-{win:.0}s");
    let xl1 = format!("-{:.0}s", win / 2.0);
    let yl0 = format!("{ymin:.0}");
    let yl1 = format!("{:.0}", (ymin + ymax) / 2.0);
    let yl2 = format!("{ymax:.0}");
    c.draw_chart(
        inner,
        [-win, 0.0],
        [ymin, ymax],
        [&xl0, &xl1, "now"],
        [&yl0, &yl1, &yl2],
        &[(crit, Color::Yellow), (swctf, Color::Red)],
        &[
            (&mem, Color::Magenta),
            (&tctl, Color::Cyan),
            (&edge, Color::Yellow),
            (&junc, Color::Red),
        ],
    );
}

fn cpu_panel(c: &mut Canvas, app: &App, area: Rect) {
    let hw = &app.sampler.hw;
    let s = app.sample.as_ref();
    let apu = s.and_then(|s| s.apu.as_ref());
    let u_s = num(s.and_then(|s| s.cpu.util), 0, "%");
    let apu_s = num(
        apu.and_then(|a| a.socket_w)
            .or(s.and_then(|s| s.igpu.as_ref()).and_then(|g| g.power_w)),
        1,
        " W ",
    );
    let title = format!("CPU · {}", hw.cpu_short());
    let inner = c.draw_box(
        area,
        &title,
        &[
            ("util ", Style::DIM),
            (&u_s, Style::bold(Color::Cyan)),
            ("  APU ", Style::DIM),
            (&apu_s, Style::BOLD),
        ],
    );
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let Some(s) = s else { return };
    let w = inner.w as usize;
    let bw = w.saturating_sub(4 + 5 + 6 + 8 + 7).max(4) as u16;
    let mx = inner.right();
    let rows_for_cores = inner.h.saturating_sub(1) as usize;
    let mut y = inner.y;

    for core in 0..hw.ncores.min(rows_for_cores) {
        let mut util_sum = 0.0;
        let mut util_cnt = 0usize;
        let mut mhz_max: Option<f64> = None;
        for cpu in 0..hw.ncpu {
            if hw.core_of_cpu.get(cpu) == Some(&core) {
                if let Some(&u) = s.cpu.per_cpu.get(cpu) {
                    util_sum += u;
                    util_cnt += 1;
                }
                if let Some(&m) = s.cpu.mhz.get(cpu) {
                    mhz_max = Some(mhz_max.map_or(m, |cur| cur.max(m)));
                }
            }
        }
        let util = (util_cnt > 0).then(|| util_sum / util_cnt as f64);
        let mhz = apu
            .and_then(|a| a.core_mhz.get(core).copied().flatten())
            .or(mhz_max);
        let temp = apu.and_then(|a| a.core_temp.get(core).copied().flatten());
        let pw = apu.and_then(|a| a.core_w.get(core).copied().flatten());

        let mut x = inner.x;
        x = c.puts(x, y, mx, &format!("C{core:<2} "), Style::DIM);
        x = c.draw_bar(x, y, bw, util, 0.0, 100.0, Color::Cyan, None);
        x = c.puts(
            x,
            y,
            mx,
            &format!(" {:>3}%", num(util, 0, "")),
            Style::bold(Color::Cyan),
        );
        x = c.puts(x, y, mx, &format!(" {:>5}", num(mhz, 0, "")), Style::PLAIN);
        let tcol = temp.map(|t| heat(t, 85.0, 95.0)).unwrap_or(Color::Default);
        x = c.puts(
            x,
            y,
            mx,
            &format!(" {:>6}", num(temp, 1, "°")),
            Style::fg(tcol),
        );
        c.puts(x, y, mx, &format!(" {:>5}", num(pw, 2, "W")), Style::DIM);
        y += 1;
    }

    if y < inner.bottom() {
        let used = (s.cpu.mem_total_kb.saturating_sub(s.cpu.mem_avail_kb)) as f64 / 1048576.0;
        let total = s.cpu.mem_total_kb as f64 / 1048576.0;
        let mut x = inner.x;
        x = c.puts(x, y, mx, "load ", Style::DIM);
        x = c.puts(
            x,
            y,
            mx,
            &format!(
                "{:.2} {:.2} {:.2}",
                s.cpu.load[0], s.cpu.load[1], s.cpu.load[2]
            ),
            Style::PLAIN,
        );
        x = c.puts(x, y, mx, "  mem ", Style::DIM);
        x = c.puts(x, y, mx, &format!("{used:.1}/{total:.0}G"), Style::PLAIN);
        x = c.puts(x, y, mx, "  thr ", Style::DIM);
        c.draw_throttles(x, y, mx, &s.apu_throttle);
    }
}

fn fans_panel(c: &mut Canvas, app: &App, area: Rect) {
    let s = app.sample.as_ref();
    let curves = &app.sampler.statics.fan_curves;
    let mode_lbl = match curves.first().and_then(|c| c.mode) {
        Some(1) => "custom curve ",
        Some(2) => "firmware auto ",
        _ => "",
    };
    let inner = c.draw_box(area, "FANS", &[(mode_lbl, Style::DIM)]);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let mx = inner.right();
    let scale = app.fan_max.max(6400.0);
    let bw = (inner.w as usize).saturating_sub(4 + 10).max(4) as u16;
    let mut y = inner.y;

    for (name, rpm) in [
        ("CPU", s.and_then(|s| s.fan_cpu)),
        ("GPU", s.and_then(|s| s.fan_gpu)),
    ] {
        if y >= inner.bottom() {
            break;
        }
        let v = rpm.map(|r| r as f64);
        let col = v
            .map(|r| heat(r / scale * 100.0, 70.0, 100.0))
            .unwrap_or(Color::Default);
        let mut x = inner.x;
        x = c.puts(x, y, mx, &format!("{name:<4}"), Style::DIM);
        x = c.draw_bar(x, y, bw, v, 0.0, scale, col, None);
        let v_s = v.map(|x| format!("{x:.0}")).unwrap_or_else(|| "--".into());
        x = c.puts(x, y, mx, &format!(" {v_s:>5}"), Style::BOLD);
        c.puts(x, y, mx, " rpm", Style::DIM);
        y += 1;
    }

    if y < inner.bottom() {
        let full_at = |name: &str| {
            curves
                .iter()
                .find(|c| c.name == name)
                .and_then(|c| c.points.iter().find(|p| p.1 >= 99.0).map(|p| p.0))
        };
        let cpu_f = full_at("CPU");
        let gpu_f = full_at("GPU");
        if cpu_f.is_some() || gpu_f.is_some() {
            let mut x = c.puts(inner.x, y, mx, "100% at ", Style::DIM);
            if let Some(t) = cpu_f {
                x = c.puts(x, y, mx, &format!("CPU ≥{t:.0}°C"), Style::PLAIN);
            }
            if cpu_f.is_some() && gpu_f.is_some() {
                x = c.puts(x, y, mx, " · ", Style::DIM);
            }
            if let Some(t) = gpu_f {
                c.puts(x, y, mx, &format!("GPU ≥{t:.0}°C"), Style::PLAIN);
            }
            y += 1;
        }
    }
    if y < inner.bottom() {
        c.puts(
            inner.x,
            y,
            mx,
            "curve temp source: EC (not exposed)",
            Style::DIM,
        );
    }
}

fn power_panel(c: &mut Canvas, app: &App, area: Rect) {
    let s = app.sample.as_ref();
    let stc = &app.sampler.statics;
    let inner = c.draw_box(area, "POWER", &[]);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let mx = inner.right();
    let attr_n = |n: &str| stc.attr(n).and_then(|a| a.current.parse::<f64>().ok());
    let apu_lim = attr_n("ppt_apu_sppt");
    let plat_lim = attr_n("ppt_platform_sppt");
    let apu_w = s.and_then(|s| {
        s.apu
            .as_ref()
            .and_then(|a| a.socket_w)
            .or(s.igpu.as_ref().and_then(|g| g.power_w))
    });
    let dg = s.and_then(|s| s.dgpu_active());
    let dgpu_w = dg.and_then(|g| g.power_w);
    let cap = dg.and_then(|g| g.cap_w).or(stc.dgpu_cap.map(|c| c[0]));
    let bw = (inner.w as usize).saturating_sub(5 + 13).max(4) as u16;
    let mut y = inner.y;

    for (name, v, lim) in [("APU", apu_w, apu_lim), ("dGPU", dgpu_w, cap)] {
        if y >= inner.bottom() {
            break;
        }
        let hi = lim.unwrap_or(100.0).max(1.0);
        let col = v.map(|pw| heat(pw, hi * 0.8, hi)).unwrap_or(Color::Default);
        let mut x = inner.x;
        x = c.puts(x, y, mx, &format!("{name:<5}"), Style::DIM);
        x = c.draw_bar(x, y, bw, v, 0.0, hi * 1.1, col, lim);
        x = c.puts(x, y, mx, &format!(" {:>5}", num(v, 1, "")), Style::BOLD);
        if let Some(l) = lim {
            c.puts(x, y, mx, &format!(" /{l:<3.0}"), Style::DIM);
        }
        y += 1;
    }

    if y < inner.bottom() {
        let total = match (apu_w, dgpu_w) {
            (Some(a), Some(d)) => Some(a + d),
            (a, d) => a.or(d),
        };
        let mut x = c.puts(inner.x, y, mx, "SUM  ", Style::DIM);
        x = c.puts(x, y, mx, &num(total, 1, " W"), Style::WHITE_BOLD);
        if let Some(p) = plat_lim {
            c.puts(x, y, mx, &format!("  platform sPPT {p:.0} W"), Style::DIM);
        }
        y += 1;
    }

    if y < inner.bottom() {
        let src = match s.map(|s| &s.power) {
            Some(p) if p.ac_online == Some(true) => format!(
                "AC{}",
                p.usbc
                    .as_ref()
                    .map(|u| format!(" · USB-C {u}"))
                    .unwrap_or_default()
            ),
            Some(p) if p.ac_online == Some(false) => "battery".into(),
            _ => "?".into(),
        };
        let x = c.puts(inner.x, y, mx, "SRC  ", Style::DIM);
        c.puts(x, y, mx, &src, Style::PLAIN);
    }
}

fn battery_panel(c: &mut Canvas, app: &App, area: Rect) {
    let s = app.sample.as_ref();
    let stc = &app.sampler.statics;
    let p = s.map(|s| &s.power);
    let health = match (stc.bat_full_wh, stc.bat_design_wh) {
        (Some(fl), Some(d)) if d > 0.0 => Some(100.0 * fl / d),
        _ => None,
    };
    let h_s = num(health, 0, "% ");
    let h_st = match health {
        Some(h) if h < 60.0 => Style::bold(Color::Yellow),
        Some(_) => Style::bold(Color::Green),
        None => Style::DIM,
    };
    let inner = c.draw_box(area, "BATTERY", &[("health ", Style::DIM), (&h_s, h_st)]);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let mx = inner.right();
    let pct = p.and_then(|p| p.bat_pct);
    let bw = (inner.w as usize).saturating_sub(5 + 15).max(4) as u16;
    let mut y = inner.y;

    if y < inner.bottom() {
        let mut x = c.puts(
            inner.x,
            y,
            mx,
            &format!("{:>3}% ", num(pct, 0, "")),
            Style::WHITE_BOLD,
        );
        let bcol = pct
            .map(|v| heat(100.0 - v, 75.0, 92.0))
            .unwrap_or(Color::Default);
        x = c.draw_bar(
            x,
            y,
            bw,
            pct,
            0.0,
            100.0,
            bcol,
            stc.bat_limit.map(|l| l as f64),
        );
        c.puts(
            x,
            y,
            mx,
            &format!(" {}", p.and_then(|p| p.bat_status.as_deref()).unwrap_or("")),
            Style::DIM,
        );
        y += 1;
    }

    if y < inner.bottom() {
        let mut x = c.puts(
            inner.x,
            y,
            mx,
            &num(p.and_then(|p| p.bat_w), 1, " W"),
            Style::PLAIN,
        );
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        x = c.puts(
            x,
            y,
            mx,
            &num(p.and_then(|p| p.bat_v), 2, " V"),
            Style::PLAIN,
        );
        x = c.puts(x, y, mx, " │ ", Style::DIM);
        c.puts(
            x,
            y,
            mx,
            &format!(
                "{}/{} Wh",
                num(p.and_then(|p| p.bat_wh), 1, ""),
                num(stc.bat_full_wh, 1, "")
            ),
            Style::PLAIN,
        );
        y += 1;
    }

    if y < inner.bottom() {
        let mut x = c.puts(inner.x, y, mx, "design ", Style::DIM);
        x = c.puts(x, y, mx, &num(stc.bat_design_wh, 0, " Wh"), Style::PLAIN);
        x = c.puts(x, y, mx, "  limit ", Style::DIM);
        let lim = stc
            .bat_limit
            .map(|l| format!("{l}%"))
            .unwrap_or_else(|| "--".into());
        x = c.puts(x, y, mx, &lim, Style::PLAIN);
        x = c.puts(x, y, mx, "  cycles ", Style::DIM);
        let cyc = stc
            .bat_cycles
            .map(|c| c.to_string())
            .unwrap_or_else(|| "n/a".into());
        c.puts(x, y, mx, &cyc, Style::PLAIN);
    }
}
