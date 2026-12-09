//! `rogtop snapshot`: render one frame with live data into an SVG.

use super::canvas::{Canvas, Color};
use super::{App, draw};
use crate::forensics;
use crate::service;
use crate::util::{Ctx, Result};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub fn snapshot(dir: PathBuf, tab: usize, w: u16, h: u16, out: &Path) -> Result<()> {
    let mut app = App::new(dir, 1000);
    app.prefill_history();
    app.tab = tab.clamp(1, 4) - 1;
    app.sampler.want_raw = app.tab == 1;
    app.take_sample();
    std::thread::sleep(std::time::Duration::from_millis(250));
    app.take_sample();
    app.update_logger();
    if app.tab == 2 {
        app.on_boots(forensics::scan(32, &app.log_dir));
    }
    if app.tab == 3 {
        app.controls.info = Some(crate::control::query_info());
    }
    if app.tab == 3 || !app.logger_recording() {
        app.service_active = service::is_active();
    }

    let mut canvas = Canvas::new(w, h);
    draw(&mut canvas, &mut app);
    std::fs::write(out, to_svg(&canvas)).ctx(&format!("writing {}", out.display()))?;
    println!("wrote {}", out.display());
    Ok(())
}

fn color_hex(c: Color, dim: bool) -> &'static str {
    if dim && matches!(c, Color::Default | Color::White) {
        return "#787878";
    }
    match c {
        Color::Default => "#d0d0d0",
        Color::White => "#ffffff",
        Color::Red => "#e05050",
        Color::Yellow => "#e0b030",
        Color::Green => "#50c878",
        Color::Cyan => "#40b8d0",
        Color::Magenta => "#b080e0",
    }
}

fn esc(ch: char, out: &mut String) {
    match ch {
        '&' => out.push_str("&amp;"),
        '<' => out.push_str("&lt;"),
        '>' => out.push_str("&gt;"),
        _ => out.push(ch),
    }
}

pub fn to_svg(c: &Canvas) -> String {
    const CW: f64 = 9.0;
    const CH: f64 = 18.0;
    const BG: &str = "#000000";
    let mut s = String::with_capacity(c.w as usize * c.h as usize * 12);
    let _ = write!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{}" height="{}" font-family="DejaVu Sans Mono, monospace" font-size="15"><rect width="100%" height="100%" fill="{BG}"/>"#,
        c.w as f64 * CW,
        c.h as f64 * CH
    );
    let mut esc_buf = String::with_capacity(8);
    for y in 0..c.h {
        for x in 0..c.w {
            let cell = c.cell(x, y);
            let (px, py) = (x as f64 * CW, y as f64 * CH);
            let mut fg = color_hex(cell.style.fg, cell.style.dim);
            let mut bg = BG;
            if cell.style.rev {
                std::mem::swap(&mut fg, &mut bg);
            }
            if bg != BG {
                let _ = write!(
                    s,
                    r#"<rect x="{px}" y="{py}" width="{CW}" height="{CH}" fill="{bg}"/>"#
                );
            }
            match cell.ch {
                ' ' => {}
                '█' => {
                    let _ = write!(
                        s,
                        r#"<rect x="{px}" y="{py}" width="{CW}" height="{CH}" fill="{fg}"/>"#
                    );
                }
                '▀' => {
                    let _ = write!(
                        s,
                        r#"<rect x="{px}" y="{py}" width="{CW}" height="{}" fill="{fg}"/>"#,
                        CH / 2.0
                    );
                }
                '▄' => {
                    let _ = write!(
                        s,
                        r#"<rect x="{px}" y="{}" width="{CW}" height="{}" fill="{fg}"/>"#,
                        py + CH / 2.0,
                        CH / 2.0
                    );
                }
                '▘' | '▝' | '▖' | '▌' | '▞' | '▛' | '▗' | '▚' | '▐' | '▜' | '▙' | '▟' =>
                {
                    let q: u8 = match cell.ch {
                        '▘' => 1,
                        '▝' => 2,
                        '▖' => 4,
                        '▌' => 5,
                        '▞' => 6,
                        '▛' => 7,
                        '▗' => 8,
                        '▚' => 9,
                        '▐' => 10,
                        '▜' => 11,
                        '▙' => 13,
                        _ => 14, // '▟'
                    };
                    let hw = CW / 2.0;
                    let hh = CH / 2.0;
                    for (bit, dx, dy) in [(1, 0.0, 0.0), (2, hw, 0.0), (4, 0.0, hh), (8, hw, hh)] {
                        if q & bit != 0 {
                            let _ = write!(
                                s,
                                r#"<rect x="{}" y="{}" width="{hw}" height="{hh}" fill="{fg}"/>"#,
                                px + dx,
                                py + dy
                            );
                        }
                    }
                }
                '▁' | '▂' | '▃' | '▅' | '▆' | '▇' => {
                    let n = match cell.ch {
                        '▁' => 1.0,
                        '▂' => 2.0,
                        '▃' => 3.0,
                        '▅' => 5.0,
                        '▆' => 6.0,
                        _ => 7.0,
                    };
                    let hh = CH * n / 8.0;
                    let _ = write!(
                        s,
                        r#"<rect x="{px}" y="{}" width="{CW}" height="{hh}" fill="{fg}"/>"#,
                        py + CH - hh
                    );
                }
                ch => {
                    esc_buf.clear();
                    esc(ch, &mut esc_buf);
                    let weight = if cell.style.bold {
                        r#" font-weight="bold""#
                    } else {
                        ""
                    };
                    let _ = write!(
                        s,
                        r#"<text x="{px}" y="{}" fill="{fg}"{weight}>{esc_buf}</text>"#,
                        py + CH * 0.78
                    );
                }
            }
        }
    }
    s.push_str("</svg>");
    s
}
