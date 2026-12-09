//! SENSORS tab: every hwmon channel + decoded SMU gpu_metrics tables.

use super::App;
use super::canvas::*;
use crate::metrics;
use crate::sample::GpuState;

pub fn draw(c: &mut Canvas, app: &mut App, area: Rect) {
    let (left, right) = area.hsplit_pct(56);
    hwmon(c, app, left);
    smu(c, app, right);
}

fn fmt_val(v: Option<f64>, unit: &str) -> String {
    match v {
        None => "--".into(),
        Some(x) => match unit {
            "°C" => format!("{x:.1} °C"),
            "W" => format!("{x:.2} W"),
            "rpm" => format!("{x:.0} rpm"),
            "MHz" => format!("{x:.0} MHz"),
            "mV" => format!("{x:.0} mV"),
            "mA" => format!("{x:.0} mA"),
            "J" => format!("{x:.1} J"),
            _ => format!("{x:.1} {unit}"),
        },
    }
}

enum HwRow<'a> {
    Header {
        hwmon: &'a str,
        name: &'a str,
        dev: &'a str,
        note: Option<&'a str>,
    },
    Chan {
        name: String,
        val_s: String,
        val_st: Style,
        min_s: String,
        max_s: String,
        lim_s: String,
        crit_s: String,
    },
}

fn hwmon(c: &mut Canvas, app: &mut App, area: Rect) {
    let raw = &app.sampler.raw;
    let nchan: usize = raw.iter().map(|d| d.chans.len()).sum();
    let meta = format!(
        "{} devices · {nchan} channels · min/max since launch ",
        raw.len()
    );
    let inner = c.draw_box(area, "HWMON", &[(&meta, Style::DIM)]);
    if inner.h < 2 || inner.w == 0 {
        return;
    }
    let w = inner.w as usize;
    let lw = w.saturating_sub(11 * 3 + 9 * 2 + 2).clamp(12, 30);
    let mx = inner.right();

    // Header row
    let mut x = inner.x;
    x = c.puts(
        x,
        inner.y,
        mx,
        &format!("  {}", pad("SENSOR", lw)),
        Style::DIM,
    );
    x = c.puts(x, inner.y, mx, &rpad("VALUE", 11), Style::DIM);
    x = c.puts(x, inner.y, mx, &rpad("MIN", 11), Style::DIM);
    x = c.puts(x, inner.y, mx, &rpad("MAX", 11), Style::DIM);
    x = c.puts(x, inner.y, mx, &rpad("LIMIT", 9), Style::DIM);
    c.puts(x, inner.y, mx, &rpad("SHUTDOWN", 9), Style::DIM);

    let mut rows: Vec<HwRow> = Vec::new();
    for d in raw {
        rows.push(HwRow::Header {
            hwmon: &d.hwmon,
            name: &d.name,
            dev: &d.dev,
            note: d.note.as_deref(),
        });
        for ch in &d.chans {
            let key = format!("{}/{}", d.hwmon, ch.id);
            let (mn, mxx) = app
                .minmax
                .get(&key)
                .map(|&(a, b)| (Some(a), Some(b)))
                .unwrap_or((None, None));
            let val_st = match (ch.unit, ch.value) {
                ("°C", Some(v)) => Style::bold(heat(
                    v,
                    ch.max.unwrap_or(85.0).min(90.0),
                    ch.crit.unwrap_or(100.0),
                )),
                (_, Some(_)) => Style::BOLD,
                _ => Style::DIM,
            };
            let name = if ch.label == ch.id {
                ch.id.clone()
            } else {
                format!("{} ({})", ch.label, ch.id)
            };
            rows.push(HwRow::Chan {
                name,
                val_s: fmt_val(ch.value, ch.unit),
                val_st,
                min_s: fmt_val(mn, ch.unit),
                max_s: fmt_val(mxx, ch.unit),
                lim_s: ch.max.map(|v| format!("{v:.0}")).unwrap_or_default(),
                crit_s: ch.crit.map(|v| format!("{v:.0}")).unwrap_or_default(),
            });
        }
    }

    if rows.is_empty() {
        c.puts(inner.x, inner.y + 1, mx, "reading sensors…", Style::DIM);
        return;
    }
    let body_h = inner.h.saturating_sub(1) as usize;
    let max_scroll = rows.len().saturating_sub(body_h);
    app.sensors_scroll = app.sensors_scroll.min(max_scroll);

    for (i, row) in rows
        .iter()
        .skip(app.sensors_scroll)
        .take(body_h)
        .enumerate()
    {
        let y = inner.y + 1 + i as u16;
        match row {
            HwRow::Header {
                hwmon,
                name,
                dev,
                note,
            } => {
                let mut x = c.puts(inner.x, y, mx, &format!("{hwmon} "), Style::BOLD);
                x = c.puts(x, y, mx, name, Style::WHITE_BOLD);
                x = c.puts(x, y, mx, &format!("  {dev}"), Style::DIM);
                if let Some(n) = note {
                    c.puts(x, y, mx, &format!("  {n}"), Style::fg(Color::Cyan));
                }
            }
            HwRow::Chan {
                name,
                val_s,
                val_st,
                min_s,
                max_s,
                lim_s,
                crit_s,
            } => {
                let mut x = inner.x;
                x = c.puts(x, y, mx, &format!("  {}", pad(name, lw)), Style::PLAIN);
                x = c.puts(x, y, mx, &rpad(val_s, 11), *val_st);
                x = c.puts(x, y, mx, &rpad(min_s, 11), Style::DIM);
                x = c.puts(x, y, mx, &rpad(max_s, 11), Style::DIM);
                x = c.puts(x, y, mx, &rpad(lim_s, 9), Style::DIM);
                c.puts(x, y, mx, &rpad(crit_s, 9), Style::fg(Color::Red));
            }
        }
    }
}

fn draw_kv(c: &mut Canvas, r: Rect, y: &mut u16, k: &str, v: &str) {
    if *y >= r.bottom() {
        return;
    }
    let x = c.puts(r.x, *y, r.right(), &format!("{k:<9}"), Style::DIM);
    c.puts(x, *y, r.right(), v, Style::PLAIN);
    *y += 1;
}

fn smu(c: &mut Canvas, app: &App, area: Rect) {
    let inner = c.draw_box(
        area,
        "SMU · gpu_metrics",
        &[("decoded PMFW tables ", Style::DIM)],
    );
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let mx = inner.right();
    let s = app.sample.as_ref();
    let n = |v: Option<f64>, u: &str| num(v, 0, u);
    let mut y = inner.y;

    let dname = app
        .sampler
        .hw
        .dgpu
        .as_ref()
        .map(|d| d.short_name())
        .unwrap_or("");
    if y < inner.bottom() {
        let mut x = c.puts(inner.x, y, mx, "dGPU ", Style::WHITE_BOLD);
        x = c.puts(x, y, mx, dname, Style::BOLD);
        c.puts(x, y, mx, "  v1.3 (sienna_cichlid)", Style::DIM);
        y += 1;
    }

    match s
        .and_then(|s| s.dgpu_active())
        .and_then(|g| g.metrics.as_ref().map(|m| (g, m)))
    {
        Some((g, m)) => {
            draw_kv(
                c,
                inner,
                &mut y,
                "temps",
                &format!(
                    "edge {} · hotspot {} · mem {} · VR gfx {} soc {} mem {}",
                    n(m.temp_edge, "°"),
                    n(m.temp_hotspot, "°"),
                    n(m.temp_mem, "°"),
                    n(m.temp_vrgfx, "°"),
                    n(m.temp_vrsoc, "°"),
                    n(m.temp_vrmem, "°")
                ),
            );
            draw_kv(
                c,
                inner,
                &mut y,
                "activity",
                &format!(
                    "gfx {} · umc {} · mm {}",
                    n(m.gfx_activity, "%"),
                    n(m.umc_activity, "%"),
                    n(m.mm_activity, "%")
                ),
            );
            draw_kv(
                c,
                inner,
                &mut y,
                "clocks",
                &format!(
                    "gfx {} (avg {}) · soc {} · mem {} MHz",
                    n(m.cur_gfxclk, ""),
                    n(m.avg_gfxclk, ""),
                    n(m.cur_socclk, ""),
                    n(m.cur_uclk, "")
                ),
            );
            draw_kv(
                c,
                inner,
                &mut y,
                "power",
                &format!(
                    "socket {} · hwmon {}",
                    n(m.socket_power_w, " W"),
                    num(g.power_w, 1, " W")
                ),
            );
            draw_kv(
                c,
                inner,
                &mut y,
                "volts",
                &format!(
                    "gfx {} · soc {} · mem {} mV",
                    n(m.voltage_gfx_mv, ""),
                    n(m.voltage_soc_mv, ""),
                    n(m.voltage_mem_mv, "")
                ),
            );
            draw_kv(
                c,
                inner,
                &mut y,
                "pcie",
                &format!(
                    "x{} @ {} GT/s",
                    m.pcie_width
                        .map(|w| w.to_string())
                        .unwrap_or_else(|| "?".into()),
                    num(m.pcie_gts, 1, "")
                ),
            );
            draw_kv(
                c,
                inner,
                &mut y,
                "throttle",
                &format!(
                    "raw 0x{:08x} · indep 0x{:016x}",
                    m.throttle_raw, m.indep_throttle
                ),
            );
            if y < inner.bottom() {
                let x = c.puts(inner.x, y, mx, "         ", Style::DIM);
                c.draw_throttles(x, y, mx, &metrics::decode_indep(m.indep_throttle));
                y += 1;
            }
        }
        None => {
            if y < inner.bottom() {
                let msg = match s.and_then(|s| s.dgpu.as_ref()).map(|g| g.state) {
                    Some(GpuState::Suspended) => "  D3cold - not read",
                    _ => "  not available",
                };
                c.puts(inner.x, y, mx, msg, Style::DIM);
                y += 1;
            }
        }
    }

    y += 1; // blank separator line
    let iname = app
        .sampler
        .hw
        .igpu
        .as_ref()
        .map(|d| d.short_name())
        .unwrap_or("");
    if y < inner.bottom() {
        let mut x = c.puts(inner.x, y, mx, "APU ", Style::WHITE_BOLD);
        x = c.puts(x, y, mx, iname, Style::BOLD);
        c.puts(x, y, mx, "  v2.1 (yellow_carp)", Style::DIM);
        y += 1;
    }

    match s.and_then(|s| s.apu.as_ref()) {
        Some(a) => {
            draw_kv(
                c,
                inner,
                &mut y,
                "power",
                &format!(
                    "socket {} · cpu {} · soc {} · gfx {}",
                    num(a.socket_w, 2, " W"),
                    num(a.cpu_w, 2, " W"),
                    num(a.soc_w, 2, " W"),
                    num(a.gfx_w, 2, " W")
                ),
            );
            draw_kv(
                c,
                inner,
                &mut y,
                "temps",
                &format!(
                    "gfx {} · soc {} · L3 {}",
                    num(a.temp_gfx, 1, "°"),
                    num(a.temp_soc, 1, "°"),
                    num(a.l3_temp, 1, "°")
                ),
            );
            draw_kv(
                c,
                inner,
                &mut y,
                "clocks",
                &format!(
                    "gfx {} · fclk {} · uclk {} · soc {} · L3 {} MHz",
                    n(a.avg_gfxclk, ""),
                    n(a.avg_fclk, ""),
                    n(a.avg_uclk, ""),
                    n(a.avg_socclk, ""),
                    n(a.l3_mhz, "")
                ),
            );
            if y < inner.bottom() {
                c.puts(
                    inner.x,
                    y,
                    mx,
                    "  CORE    TEMP     POWER    CLOCK",
                    Style::DIM,
                );
                y += 1;
            }
            let ncore = a.core_temp.iter().filter(|t| t.is_some()).count().max(1);
            for i in 0..ncore {
                if y >= inner.bottom() {
                    break;
                }
                let t = a.core_temp[i];
                let tcol = t.map(|v| heat(v, 85.0, 95.0)).unwrap_or(Color::Default);
                let mut x = c.puts(inner.x, y, mx, &format!("  C{i:<5}"), Style::DIM);
                x = c.puts(
                    x,
                    y,
                    mx,
                    &format!("{:>7}", num(t, 1, "°")),
                    Style::bold(tcol),
                );
                x = c.puts(
                    x,
                    y,
                    mx,
                    &format!("{:>9}", num(a.core_w[i], 2, " W")),
                    Style::PLAIN,
                );
                c.puts(
                    x,
                    y,
                    mx,
                    &format!("{:>9}", num(a.core_mhz[i], 0, "")),
                    Style::PLAIN,
                );
                y += 1;
            }
            if y < inner.bottom() {
                let mut x = c.puts(inner.x, y, mx, "throttle ", Style::DIM);
                x = c.puts(
                    x,
                    y,
                    mx,
                    &format!("0x{:04x} ", a.throttle_raw),
                    Style::PLAIN,
                );
                let thr: &[&str] = s.map(|s| s.apu_throttle.as_slice()).unwrap_or(&[]);
                c.draw_throttles(x, y, mx, thr);
            }
        }
        None => {
            if y < inner.bottom() {
                c.puts(inner.x, y, mx, "  not available", Style::DIM);
            }
        }
    }
}
