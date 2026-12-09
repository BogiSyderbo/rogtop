//! SYSTEM tab: machine, settings controls (through asusd), CPU policy, fan curves, logger.

use super::App;
use super::canvas::*;
use crate::control::{self, Kind, Level, Target};
use crate::util::*;

pub fn draw(c: &mut Canvas, app: &App, area: Rect) {
    let (left, right) = area.hsplit_pct(50);
    let mh = 11u16.min(left.h);
    let machine = Rect::new(left.x, left.y, left.w, mh);
    let platform = Rect::new(left.x, left.y + mh, left.w, left.h.saturating_sub(mh));

    let lh = 8u16.min(right.h);
    let curves = Rect::new(right.x, right.y, right.w, right.h.saturating_sub(lh));
    let logger = Rect::new(right.x, right.y + curves.h, right.w, lh);

    machine_panel(c, app, machine);
    controls_panel(c, app, platform);
    curves_panel(c, app, curves);
    logger_panel(c, app, logger);
}

fn kv(c: &mut Canvas, r: Rect, y: &mut u16, k: &str, v: &str) {
    if *y >= r.bottom() {
        return;
    }
    let x = c.puts(r.x, *y, r.right(), &format!("{k:<10}"), Style::DIM);
    c.puts(x, *y, r.right(), v, Style::PLAIN);
    *y += 1;
}

fn machine_panel(c: &mut Canvas, app: &App, area: Rect) {
    let hw = &app.sampler.hw;
    let inner = c.draw_box(area, "MACHINE", &[]);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let gpu = |g: &Option<crate::hw::GpuDev>| {
        g.as_ref()
            .map(|d| {
                format!(
                    "{} · {} · {:04x}:{:02x}{}",
                    d.name,
                    d.pci,
                    d.device_id,
                    d.revision,
                    if d.boot_vga { " · boot VGA" } else { "" }
                )
            })
            .unwrap_or_else(|| "--".into())
    };
    let pol = &app.sampler.statics.cpu;
    let mut y = inner.y;
    kv(
        c,
        inner,
        &mut y,
        "model",
        &format!("{}  ({})", hw.product, hw.board),
    );
    kv(c, inner, &mut y, "bios", &hw.bios);
    kv(
        c,
        inner,
        &mut y,
        "os",
        &format!("{} · kernel {}", hw.os, hw.kernel),
    );
    kv(
        c,
        inner,
        &mut y,
        "cpu",
        &format!("{} · {}C/{}T", hw.cpu_model, hw.ncores, hw.ncpu),
    );
    kv(
        c,
        inner,
        &mut y,
        "cpufreq",
        &format!(
            "{} {} · {} · epp {}",
            pol.driver.as_deref().unwrap_or(""),
            pol.pstate.as_deref().unwrap_or(""),
            pol.governor.as_deref().unwrap_or(""),
            pol.epp.as_deref().unwrap_or("-"),
        ),
    );
    kv(
        c,
        inner,
        &mut y,
        "freq",
        &format!(
            "{}-{} MHz · boost {}",
            num(pol.min_mhz, 0, ""),
            num(pol.max_mhz, 0, ""),
            pol.boost.as_deref().unwrap_or("-")
        ),
    );
    kv(c, inner, &mut y, "dGPU", &gpu(&hw.dgpu));
    kv(c, inner, &mut y, "iGPU", &gpu(&hw.igpu));
    kv(
        c,
        inner,
        &mut y,
        "memory",
        &format!("{:.1} GiB", hw.mem_total_kb as f64 / 1048576.0),
    );
}

/// Greedy word wrap into at most `max_lines` lines of `w` chars (last line truncated).
fn wrap(text: &str, w: usize, max_lines: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let need = line.chars().count() + usize::from(!line.is_empty()) + word.chars().count();
        if !line.is_empty() && need > w {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        out.push(line);
    }
    if out.len() > max_lines {
        out.truncate(max_lines);
        if let Some(l) = out.last_mut() {
            let keep: String = l.chars().take(w.saturating_sub(1)).collect();
            *l = format!("{keep}…");
        }
    }
    out
}

fn controls_panel(c: &mut Canvas, app: &App, area: Rect) {
    let ui = &app.controls;
    let meta: &[(&str, Style)] = if ui.edit.is_some() {
        &[(
            "←→ adjust · enter apply · esc cancel ",
            Style::fg(Color::Yellow),
        )]
    } else {
        &[("↑↓ select · enter edit ", Style::DIM)]
    };
    let inner = c.draw_box(area, "CONTROLS · via asusd", meta);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let list = control::build(&app.sampler.statics, ui.info.as_ref(), app.sample.as_ref());
    let mx = inner.right();

    // selected row: the remembered target if still editable, else the first editable row
    let sel = ui
        .edit
        .as_ref()
        .map(|e| &e.target)
        .or(ui.sel.as_ref())
        .and_then(|t| list.iter().position(|c| &c.target == t && c.editable()))
        .or_else(|| list.iter().position(|c| c.editable()));

    let foot_h: u16 = if inner.h >= 12 { 2 } else { 1 }.min(inner.h.saturating_sub(1));
    let rows_h = (inner.h - foot_h) as usize;
    let start = sel.map_or(0, |s| (s + 1).saturating_sub(rows_h));
    let nw = (inner.w as usize / 4).clamp(14, 18);
    let vw = 13usize;

    for (i, ctl) in list.iter().enumerate().skip(start).take(rows_h) {
        let y = inner.y + (i - start) as u16;
        let is_sel = Some(i) == sel;
        let mut x = c.puts(
            inner.x,
            y,
            mx,
            if is_sel { "▶ " } else { "  " },
            Style::bold(Color::Yellow),
        );
        let lstyle = if is_sel {
            Style::WHITE_BOLD
        } else if ctl.editable() {
            Style::PLAIN
        } else {
            Style::DIM
        };
        // always keep one blank column between a (truncated) label and the value
        x = c.puts(x, y, mx, &pad(&ctl.label, nw - 1), lstyle) + 1;

        if let Some(ed) = ui.edit.as_ref().filter(|e| e.target == ctl.target) {
            let txt = format!("◀ {} ▶", ctl.value_label(&ed.value));
            x = c.puts(x, y, mx, &txt, Style::bold(Color::Yellow).rev());
            let mut note = format!("  was {}", ctl.value_label(&ed.orig));
            if let Kind::Range { min, max, default } = &ctl.kind {
                note.push_str(&format!(" · {min}-{max}"));
                if let Some(d) = default {
                    note.push_str(&format!(" · d={d}"));
                }
            }
            c.puts(x, y, mx, &note, Style::DIM);
            continue;
        }

        let val = ctl
            .current
            .as_deref()
            .map(|v| ctl.value_label(v))
            .unwrap_or_else(|| "…".into());
        let vstyle = match (&ctl.target, &ctl.kind) {
            (_, Kind::Locked(_)) => Style::BOLD,
            (Target::Profile | Target::ProfileAc | Target::ProfileBat, _) => {
                super::profile_style(ctl.current.as_deref().map(str::to_lowercase).as_deref())
            }
            (Target::Tuning, _) if ctl.current.as_deref() == Some("false") => {
                Style::bold(Color::Yellow)
            }
            _ => Style::WHITE_BOLD,
        };
        x = c.puts(x, y, mx, &pad(&val, vw), vstyle);
        let note = match &ctl.kind {
            Kind::Locked(r) if ctl.note.is_empty() => r.clone(),
            Kind::Locked(r) => format!("{} · {r}", ctl.note),
            _ => ctl.note.clone(),
        };
        let nstyle = if ctl.note.contains("NOT applied") || ctl.note.contains("not applied") {
            Style::fg(Color::Yellow)
        } else {
            Style::DIM
        };
        c.puts(x, y, mx, &note, nstyle);
    }

    // footer: what is happening / what happened
    let (text, style) = if let Some(b) = &ui.busy {
        (format!("⟳ applying {b} …"), Style::bold(Color::Yellow))
    } else if let Some((lvl, msg)) = &ui.status {
        match lvl {
            Level::Ok => (format!("✓ {msg}"), Style::fg(Color::Green)),
            Level::Warn => (format!("⚠ {msg}"), Style::fg(Color::Yellow)),
            Level::Err => (format!("✗ {msg}"), Style::fg(Color::Red)),
        }
    } else if let Some(err) = ui.info.as_ref().and_then(|i| i.error.as_ref()) {
        (format!("✗ {err}"), Style::fg(Color::Red))
    } else if ui.info.is_none() {
        ("querying asusd …".into(), Style::DIM)
    } else {
        (
            "changes go through asusd (asusctl), which saves and re-applies them; \
             each one is read back to confirm"
                .into(),
            Style::DIM,
        )
    };
    let fy = inner.y + rows_h as u16;
    for (k, line) in wrap(&text, inner.w as usize, foot_h as usize)
        .iter()
        .enumerate()
    {
        c.puts(inner.x, fy + k as u16, mx, line, style);
    }
}

fn curves_panel(c: &mut Canvas, app: &App, area: Rect) {
    let curves = &app.sampler.statics.fan_curves;
    let s = app.sample.as_ref();
    let title = format!(
        "FAN CURVES · {}",
        s.and_then(|s| s.profile.as_deref()).unwrap_or("")
    );
    let inner = c.draw_box(
        area,
        &title,
        &[
            ("─", Style::fg(Color::Cyan)),
            (" CPU ", Style::DIM),
            ("─", Style::fg(Color::Red)),
            (" GPU ", Style::DIM),
            ("duty % vs °C ", Style::DIM),
        ],
    );
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    if curves.is_empty() {
        c.puts(
            inner.x,
            inner.y,
            inner.right(),
            "asus_custom_fan_curve not available",
            Style::DIM,
        );
        return;
    }
    let table_h = 3u16.min(inner.h);
    let chart_h = inner.h.saturating_sub(table_h);
    let chart_area = Rect::new(inner.x, inner.y, inner.w, chart_h);
    let table_y = inner.y + chart_h;

    let tmin = curves
        .iter()
        .flat_map(|fc| fc.points.iter().map(|p| p.0))
        .fold(f64::MAX, f64::min)
        .min(30.0);
    let tmax = curves
        .iter()
        .flat_map(|fc| fc.points.iter().map(|p| p.0))
        .fold(f64::MIN, f64::max)
        .max(70.0)
        + 5.0;

    let series: Vec<(&[(f64, f64)], Color)> = curves
        .iter()
        .map(|fc| {
            let col = if fc.name == "CPU" {
                Color::Cyan
            } else if fc.name == "GPU" {
                Color::Red
            } else {
                Color::Magenta
            };
            (fc.points.as_slice(), col)
        })
        .collect();
    let xl0 = format!("{tmin:.0}°C");
    let xl1 = format!("{:.0}", (tmin + tmax) / 2.0);
    let xl2 = format!("{tmax:.0}°C");
    c.draw_chart(
        chart_area,
        [tmin, tmax],
        [0.0, 100.0],
        [&xl0, &xl1, &xl2],
        ["0%", "50", "100%"],
        &[],
        &series,
    );

    let mx = inner.right();
    let mut y = table_y;
    for fc in curves {
        if y >= inner.bottom() {
            break;
        }
        let col = if fc.name == "CPU" {
            Color::Cyan
        } else {
            Color::Red
        };
        let mut x = c.puts(inner.x, y, mx, &format!("{:<4}", fc.name), Style::bold(col));
        for &(t, d) in &fc.points {
            x = c.puts(x, y, mx, &format!(" {t:.0}°"), Style::DIM);
            x = c.puts(x, y, mx, &format!("{d:.0}%"), Style::PLAIN);
        }
        y += 1;
    }
    if y < inner.bottom() {
        c.puts(
            inner.x,
            y,
            mx,
            "written by asusd per profile; the EC picks the temperature input",
            Style::DIM,
        );
    }
}

fn logger_panel(c: &mut Canvas, app: &App, area: Rect) {
    let inner = c.draw_box(
        area,
        "LOGGER",
        &[("systemd --user rogtop-logger ", Style::DIM)],
    );
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let mx = inner.right();
    let mut y = inner.y;
    let rec = app.logger_recording();

    if y < inner.bottom() {
        let x = c.puts(inner.x, y, mx, &format!("{:<10}", "service"), Style::DIM);
        match app.service_active {
            Some(true) => {
                c.puts(x, y, mx, "active", Style::bold(Color::Green));
            }
            Some(false) => {
                c.puts(
                    x,
                    y,
                    mx,
                    "inactive - run `rogtop service install`",
                    Style::bold(Color::Yellow),
                );
            }
            None => {
                c.puts(x, y, mx, "unknown", Style::DIM);
            }
        }
        y += 1;
    }
    if y < inner.bottom() {
        let mut x = c.puts(inner.x, y, mx, &format!("{:<10}", "state"), Style::DIM);
        x = if rec {
            c.puts(x, y, mx, "● recording", Style::bold(Color::Red))
        } else {
            c.puts(x, y, mx, "○ idle", Style::DIM)
        };
        if let Some(a) = app.logger.age_s {
            c.puts(
                x,
                y,
                mx,
                &format!("  last write {} ago", fmt_dur(a)),
                Style::DIM,
            );
        }
        y += 1;
    }
    kv(c, inner, &mut y, "dir", &app.log_dir.display().to_string());
    if y < inner.bottom() {
        let fname = app
            .logger
            .file
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "--".into());
        let mut x = c.puts(inner.x, y, mx, &format!("{:<10}", "file"), Style::DIM);
        x = c.puts(x, y, mx, &fname, Style::PLAIN);
        c.puts(
            x,
            y,
            mx,
            &format!("  {}", human_bytes(app.logger.size)),
            Style::DIM,
        );
        y += 1;
    }
    kv(
        c,
        inner,
        &mut y,
        "policy",
        "1 Hz · fsync every sample when hot, else 10 s · 14 days",
    );
    kv(
        c,
        inner,
        &mut y,
        "prefill",
        &format!("{} rows of this boot loaded into the charts", app.prefilled),
    );
}
