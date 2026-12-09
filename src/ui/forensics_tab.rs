//! FORENSICS tab: how every recent boot ended, with the logger telemetry before the end.

use super::App;
use super::canvas::*;
use crate::forensics::{BootRecord, Outcome};
use crate::hist::{self, HistPoint};
use crate::util::*;

/// (label, value from a telemetry row, unit) for the FINAL MOMENTS table.
type MetricRow = (&'static str, fn(&HistPoint) -> Option<f32>, &'static str);

pub fn draw(c: &mut Canvas, app: &App, area: Rect) {
    let (top, bottom) = area.vsplit_pct(46);
    let (list, detail) = top.hsplit_pct(50);
    boot_list(c, app, list);
    boot_detail(c, app, detail);
    telemetry(c, app, bottom);
}

fn outcome_color(o: Outcome) -> Color {
    match o.severity() {
        0 if o == Outcome::Running => Color::Cyan,
        0 => Color::Green,
        1 => Color::Yellow,
        _ => Color::Red,
    }
}

fn boot_list(c: &mut Canvas, app: &App, area: Rect) {
    let bad = app
        .boots
        .iter()
        .filter(|b| b.outcome.severity() == 2)
        .count();
    let total_s = format!("{} boots · ", app.boots.len());
    let bad_s = format!("{bad} abnormal ");
    let bad_st = Style::bold(if bad > 0 { Color::Red } else { Color::Green });
    let inner = c.draw_box(
        area,
        "BOOT HISTORY",
        &[(&total_s, Style::DIM), (&bad_s, bad_st)],
    );
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let mx = inner.right();
    if app.boots_loading && app.boots.is_empty() {
        c.puts(inner.x, inner.y, mx, "scanning the journal…", Style::DIM);
        return;
    }
    if let Some(e) = &app.boots_err {
        draw_wrap_kv(
            c,
            inner,
            inner.y,
            "",
            Style::PLAIN,
            e,
            Style::fg(Color::Yellow),
        );
        return;
    }
    c.puts(
        inner.x,
        inner.y,
        mx,
        " IDX  START           END       UPTIME  OUTCOME",
        Style::DIM,
    );
    let body_h = inner.h.saturating_sub(1) as usize;
    let off = app.boot_sel.saturating_sub(body_h.saturating_sub(1));
    for (row_i, (i, b)) in app
        .boots
        .iter()
        .enumerate()
        .skip(off)
        .take(body_h)
        .enumerate()
    {
        let y = inner.y + 1 + row_i as u16;
        let sel = i == app.boot_sel;
        if sel {
            c.hline(inner.x, y, inner.w, ' ', Style::REV);
        }
        let s_dim = if sel { Style::REV } else { Style::DIM };
        let s_txt = if sel { Style::REV } else { Style::PLAIN };
        let s_out = if sel {
            Style::bold(outcome_color(b.outcome)).rev()
        } else {
            Style::bold(outcome_color(b.outcome))
        };
        let mut x = inner.x;
        x = c.puts(
            x,
            y,
            mx,
            if sel { ">" } else { " " },
            if sel { Style::REV_BOLD } else { Style::PLAIN },
        );
        x = c.puts(x, y, mx, &format!("{:>3}  ", b.index), s_dim);
        x = c.puts(x, y, mx, &fmt_md_hms(b.first_s), s_txt);
        x = c.puts(x, y, mx, &format!("  {}", fmt_hms(b.last_s)), s_txt);
        x = c.puts(
            x,
            y,
            mx,
            &format!("  {:>6}  ", fmt_dur(b.last_s - b.first_s)),
            s_dim,
        );
        x = c.puts(
            x,
            y,
            mx,
            &format!("{} {}", b.outcome.glyph(), b.outcome.label()),
            s_out,
        );
        if b.log_file.is_some() {
            let st = if sel {
                Style::fg(Color::Cyan).rev()
            } else {
                Style::fg(Color::Cyan)
            };
            c.puts(x, y, mx, " ◉", st);
        }
    }
}

fn boot_detail(c: &mut Canvas, app: &App, area: Rect) {
    let b: Option<&BootRecord> = app.boots.get(app.boot_sel);
    let meta = b
        .map(|b| format!("{} ", &b.boot_id[..12.min(b.boot_id.len())]))
        .unwrap_or_default();
    let inner = c.draw_box(area, "EVIDENCE", &[(&meta, Style::DIM)]);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let Some(b) = b else { return };
    let mx = inner.right();
    let mut y = inner.y;

    if y < inner.bottom() {
        let mut x = c.puts(inner.x, y, mx, "BOOT     ", Style::DIM);
        x = c.puts(
            x,
            y,
            mx,
            &format!(
                "{}  {} → {}",
                b.index,
                fmt_ymd_hms(b.first_s),
                fmt_hms(b.last_s)
            ),
            Style::PLAIN,
        );
        c.puts(
            x,
            y,
            mx,
            &format!("  ({})", fmt_dur(b.last_s - b.first_s)),
            Style::DIM,
        );
        y += 1;
    }
    if y < inner.bottom() {
        let x = c.puts(inner.x, y, mx, "OUTCOME  ", Style::DIM);
        c.puts(
            x,
            y,
            mx,
            &format!("{} {}", b.outcome.glyph(), b.outcome.label()),
            Style::bold(outcome_color(b.outcome)),
        );
        y += 1;
    }
    y = draw_wrap_kv(
        c,
        inner,
        y,
        "         ",
        Style::DIM,
        &b.summary,
        Style::PLAIN,
    );

    if let Some(i) = &b.initiator
        && y < inner.bottom()
    {
        let x = c.puts(inner.x, y, mx, "TRIGGER  ", Style::DIM);
        c.puts(x, y, mx, i, Style::PLAIN);
        y += 1;
    }
    if let Some(n) = b.next_first_s
        && y < inner.bottom()
    {
        let x = c.puts(inner.x, y, mx, "NEXT     ", Style::DIM);
        c.puts(
            x,
            y,
            mx,
            &format!(
                "powered on {} later ({})",
                fmt_dur(n - b.last_s),
                fmt_hms(n)
            ),
            Style::PLAIN,
        );
        y += 1;
    }
    if let Some(r) = &b.reset_reason_next {
        y = draw_wrap_kv(
            c,
            inner,
            y,
            "RESET    ",
            Style::DIM,
            r.trim_start_matches("Previous system reset reason "),
            Style::PLAIN,
        );
        y = draw_wrap_kv(
            c,
            inner,
            y,
            "         ",
            Style::DIM,
            "(AMD FCH register, read by the next boot; on some machines 0xCF9 also follows clean poweroffs, so it does not prove a crash on its own)",
            Style::DIM,
        );
    }

    let tele = app.tele.as_ref().filter(|t| t.boot_id == b.boot_id);
    if y < inner.bottom() {
        match (&b.log_file, tele) {
            (None, _) => {
                let x = c.puts(inner.x, y, mx, "LOGGER   ", Style::DIM);
                c.puts(
                    x,
                    y,
                    mx,
                    "no telemetry (logger was not running)",
                    Style::fg(Color::Yellow),
                );
                y += 1;
            }
            (Some(_), Some(t)) if b.outcome != Outcome::Running => {
                let (txt_, col) = if t.tail.ended_with_stop {
                    (
                        "logger got SIGTERM: user space shut down in order",
                        Color::Green,
                    )
                } else {
                    ("logger output stops abruptly: no stop marker", Color::Red)
                };
                let x = c.puts(inner.x, y, mx, "LOGGER   ", Style::DIM);
                c.puts(x, y, mx, txt_, Style::bold(col));
                y += 1;
                if let Some(last) = t.tail.rows.last()
                    && y < inner.bottom()
                {
                    let x = c.puts(inner.x, y, mx, "         ", Style::DIM);
                    c.puts(
                        x,
                        y,
                        mx,
                        &format!(
                            "last sample {} · journal ends {:.1}s later",
                            fmt_hms(last.t),
                            b.last_s - last.t
                        ),
                        Style::DIM,
                    );
                    y += 1;
                }
            }
            (Some(_), _) => {
                let x = c.puts(inner.x, y, mx, "LOGGER   ", Style::DIM);
                c.puts(x, y, mx, "recording", Style::fg(Color::Cyan));
                y += 1;
            }
        }
    }

    if !b.evidence.is_empty() && y < inner.bottom() {
        c.puts(inner.x, y, mx, "KERNEL", Style::DIM);
        y += 1;
        for (t, m) in b.evidence.iter().rev().take(6).rev() {
            let col = if m.contains("SW CTF") || m.contains("temperature") {
                Color::Red
            } else {
                Color::Yellow
            };
            let ts = format!(" {} ", fmt_hms(*t));
            y = draw_wrap_kv(c, inner, y, &ts, Style::DIM, m, Style::fg(col));
        }
    }

    if b.outcome == Outcome::Unclean && !b.tail.is_empty() && y < inner.bottom() {
        c.puts(inner.x, y, mx, "LAST JOURNAL LINES", Style::DIM);
        y += 1;
        for (t, m) in b.tail.iter().rev().take(5).rev() {
            let ts = format!(" {} ", fmt_hms(*t));
            y = draw_wrap_kv(c, inner, y, &ts, Style::DIM, m, Style::DIM);
        }
    }
}

fn telemetry(c: &mut Canvas, app: &App, area: Rect) {
    let b = app.boots.get(app.boot_sel);
    let tele = app
        .tele
        .as_ref()
        .filter(|t| b.is_some_and(|b| b.boot_id == t.boot_id));
    let title = format!("TELEMETRY · FINAL {:.0} MIN", app.tele_min);
    let Some(t) = tele.filter(|t| !t.tail.rows.is_empty()) else {
        let inner = c.draw_box(area, &title, &[]);
        if inner.h == 0 || inner.w == 0 {
            return;
        }
        let mx = inner.right();
        let mut y = inner.y;
        if b.is_some_and(|b| b.log_file.is_none()) {
            let lines = [
                ("No logger data for this boot.", Style::bold(Color::Yellow)),
                (
                    "The logger was not installed yet. Every boot from now on is recorded once per second:",
                    Style::DIM,
                ),
                (
                    "temperatures, power, clocks, fans and throttle flags, up to the moment the machine dies.",
                    Style::DIM,
                ),
            ];
            for (s, st) in lines {
                if y < inner.bottom() {
                    c.puts(inner.x, y, mx, s, st);
                    y += 1;
                }
            }
            y += 1;
            if y < inner.bottom() {
                let x = c.puts(inner.x, y, mx, "status: ", Style::DIM);
                if app.logger_recording() {
                    c.puts(x, y, mx, "recording", Style::bold(Color::Green));
                } else {
                    c.puts(
                        x,
                        y,
                        mx,
                        "not running - `rogtop service install`",
                        Style::bold(Color::Yellow),
                    );
                }
            }
        } else {
            c.puts(inner.x, y, mx, "select a boot", Style::DIM);
        }
        return;
    };

    let rows = &t.tail.rows;
    let (chart_a, side) = area.hsplit_pct(64);
    let end = rows.last().map(|r| r.t).unwrap_or(0.0);
    let win = app.tele_min * 60.0;
    let pts = |sel: fn(&HistPoint) -> Option<f32>| -> Vec<(f64, f64)> {
        rows.iter()
            .filter_map(|r| sel(r).map(|v| (r.t - end, v as f64)))
            .collect()
    };
    let junc = pts(|r| r.junction);
    let edge = pts(|r| r.edge);
    let tctl = pts(|r| r.tctl);
    let dgw = pts(|r| r.dgpu_w);
    let swctf = app.sampler.statics.swctf();

    let inner_c = c.draw_box(
        chart_a,
        &title,
        &[
            ("─", Style::fg(Color::Red)),
            (" junc ", Style::DIM),
            ("─", Style::fg(Color::Yellow)),
            (" edge ", Style::DIM),
            ("─", Style::fg(Color::Cyan)),
            (" Tctl ", Style::DIM),
            ("─", Style::DIM),
            (" dGPU W ", Style::DIM),
        ],
    );
    let xl0 = format!("-{:.0}m", app.tele_min);
    let xl1 = format!("-{:.1}m", app.tele_min / 2.0);
    c.draw_chart(
        inner_c,
        [-win, 0.0],
        [0.0, 115.0],
        [&xl0, &xl1, "end"],
        ["0", "55", "110"],
        &[(swctf, Color::Red)],
        &[
            (&dgw, Color::Default),
            (&tctl, Color::Cyan),
            (&edge, Color::Yellow),
            (&junc, Color::Red),
        ],
    );

    let meta = format!("{} rows ", rows.len());
    let inner = c.draw_box(side, "FINAL MOMENTS", &[(&meta, Style::DIM)]);
    if inner.h == 0 || inner.w == 0 {
        return;
    }
    let mx = inner.right();
    let mut y = inner.y;
    let o = |v: Option<f32>, u: &str| {
        v.map(|x| format!("{x:.1}{u}"))
            .unwrap_or_else(|| "--".into())
    };
    let p = |secs: f64, sel: fn(&HistPoint) -> Option<f32>| hist::max_since(rows, end - secs, sel);
    if y < inner.bottom() {
        c.puts(
            inner.x,
            y,
            mx,
            &format!("{:<9}{:>9}{:>9}{:>9}", "", "LAST", "MAX 60s", "MAX ALL"),
            Style::DIM,
        );
        y += 1;
    }
    let metrics_rows: [MetricRow; 11] = [
        ("junction", |r| r.junction, "°"),
        ("edge", |r| r.edge, "°"),
        ("Tctl", |r| r.tctl, "°"),
        ("dGPU W", |r| r.dgpu_w, ""),
        ("APU W", |r| r.apu_w, ""),
        ("dGPU MHz", |r| r.dgpu_sclk, ""),
        ("dGPU %", |r| r.dgpu_busy, ""),
        ("CPU %", |r| r.cpu_util, ""),
        ("fan CPU", |r| r.fan_cpu, ""),
        ("fan GPU", |r| r.fan_gpu, ""),
        ("batt W", |r| r.bat_w, ""),
    ];
    for (name, sel, u) in metrics_rows {
        if y >= inner.bottom() {
            break;
        }
        let mut x = c.puts(inner.x, y, mx, &format!("{name:<9}"), Style::DIM);
        x = c.puts(
            x,
            y,
            mx,
            &format!("{:>9}", o(rows.last().and_then(sel), u)),
            Style::PLAIN,
        );
        x = c.puts(
            x,
            y,
            mx,
            &format!("{:>9}", o(p(60.0, sel), u)),
            Style::PLAIN,
        );
        c.puts(x, y, mx, &format!("{:>9}", o(p(win, sel), u)), Style::PLAIN);
        y += 1;
    }

    if y < inner.bottom() {
        let mut seen: Vec<(&str, usize)> = Vec::new();
        for r in rows {
            for n in r
                .dgpu_throttle
                .split('|')
                .chain(r.apu_throttle.split('|'))
                .filter(|n| !n.is_empty())
            {
                match seen.iter_mut().find(|(s, _)| *s == n) {
                    Some(e) => e.1 += 1,
                    None => seen.push((n, 1)),
                }
            }
        }
        let mut x = c.puts(inner.x, y, mx, "throttle ", Style::DIM);
        if seen.is_empty() {
            c.puts(x, y, mx, "none", Style::fg(Color::Green));
        } else {
            for &(n, cnt) in seen.iter().take(4) {
                x = c.draw_throttles(x, y, mx, &[n]);
                x = c.puts(x, y, mx, &format!("×{cnt} "), Style::DIM);
            }
        }
        y += 1;
    }

    if y < inner.bottom()
        && let Some(last) = rows.last()
    {
        let mut x = c.puts(inner.x, y, mx, "profile  ", Style::DIM);
        x = c.puts(x, y, mx, &last.profile, Style::PLAIN);
        let ac_s = match last.ac {
            Some(true) => " · AC",
            Some(false) => " · battery",
            None => "",
        };
        x = c.puts(x, y, mx, ac_s, Style::DIM);
        c.puts(
            x,
            y,
            mx,
            &format!(" · dGPU {}", last.dgpu_state.as_str()),
            Style::DIM,
        );
    }
}
