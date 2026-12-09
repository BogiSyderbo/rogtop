//! Lightweight cell buffer, ANSI diff renderer, and flat minimal widgets.
//! Uses standard terminal ANSI colors only — no 24-bit gradients, no animations, no GUI effects.

use crate::metrics;
use std::io::Write;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Color {
    #[default]
    Default,
    White,
    Red,
    Yellow,
    Green,
    Cyan,
    Magenta,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub struct Style {
    pub fg: Color,
    pub bold: bool,
    pub dim: bool,
    pub rev: bool,
}

impl Style {
    pub const PLAIN: Style = Style {
        fg: Color::Default,
        bold: false,
        dim: false,
        rev: false,
    };
    pub const DIM: Style = Style {
        fg: Color::Default,
        bold: false,
        dim: true,
        rev: false,
    };
    pub const BOLD: Style = Style {
        fg: Color::Default,
        bold: true,
        dim: false,
        rev: false,
    };
    pub const WHITE: Style = Style {
        fg: Color::White,
        bold: false,
        dim: false,
        rev: false,
    };
    pub const WHITE_BOLD: Style = Style {
        fg: Color::White,
        bold: true,
        dim: false,
        rev: false,
    };
    pub const REV: Style = Style {
        fg: Color::Default,
        bold: false,
        dim: false,
        rev: true,
    };
    pub const REV_BOLD: Style = Style {
        fg: Color::White,
        bold: true,
        dim: false,
        rev: true,
    };

    pub const fn fg(c: Color) -> Style {
        Style {
            fg: c,
            bold: false,
            dim: false,
            rev: false,
        }
    }
    pub const fn bold(c: Color) -> Style {
        Style {
            fg: c,
            bold: true,
            dim: false,
            rev: false,
        }
    }
    pub const fn rev(mut self) -> Style {
        self.rev = true;
        self
    }
}

pub fn heat(v: f64, warn: f64, crit: f64) -> Color {
    if v >= crit {
        Color::Red
    } else if v >= warn {
        Color::Yellow
    } else {
        Color::Green
    }
}

pub fn margin_color(m: f64) -> Color {
    if m < 5.0 {
        Color::Red
    } else if m < 12.0 {
        Color::Yellow
    } else {
        Color::Green
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    pub ch: char,
    pub style: Style,
}

impl Default for Cell {
    fn default() -> Self {
        Cell {
            ch: ' ',
            style: Style::PLAIN,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Rect {
    pub const fn new(x: u16, y: u16, w: u16, h: u16) -> Rect {
        Rect { x, y, w, h }
    }
    pub const fn right(self) -> u16 {
        self.x + self.w
    }
    pub const fn bottom(self) -> u16 {
        self.y + self.h
    }
    pub fn inner(self) -> Rect {
        if self.w < 2 || self.h < 2 {
            return Rect::new(self.x, self.y, 0, 0);
        }
        Rect::new(self.x + 1, self.y + 1, self.w - 2, self.h - 2)
    }
    pub fn hsplit_pct(self, pct: u16) -> (Rect, Rect) {
        let lw = ((self.w as u32 * pct as u32) / 100) as u16;
        (
            Rect::new(self.x, self.y, lw, self.h),
            Rect::new(self.x + lw, self.y, self.w.saturating_sub(lw), self.h),
        )
    }
    pub fn vsplit_pct(self, pct: u16) -> (Rect, Rect) {
        let th = ((self.h as u32 * pct as u32) / 100) as u16;
        (
            Rect::new(self.x, self.y, self.w, th),
            Rect::new(self.x, self.y + th, self.w, self.h.saturating_sub(th)),
        )
    }
    pub fn hsplit3(self) -> (Rect, Rect, Rect) {
        let w1 = self.w / 3;
        let w2 = self.w / 3;
        let w3 = self.w.saturating_sub(w1 + w2);
        (
            Rect::new(self.x, self.y, w1, self.h),
            Rect::new(self.x + w1, self.y, w2, self.h),
            Rect::new(self.x + w1 + w2, self.y, w3, self.h),
        )
    }
    pub fn centered(self, w: u16, h: u16) -> Rect {
        let w = w.min(self.w);
        let h = h.min(self.h);
        Rect::new(self.x + (self.w - w) / 2, self.y + (self.h - h) / 2, w, h)
    }
}

pub struct Canvas {
    pub w: u16,
    pub h: u16,
    pub cells: Vec<Cell>,
}

impl Canvas {
    pub fn new(w: u16, h: u16) -> Self {
        Canvas {
            w,
            h,
            cells: vec![Cell::default(); w as usize * h as usize],
        }
    }

    pub fn resize_clear(&mut self, w: u16, h: u16) {
        self.w = w;
        self.h = h;
        let n = w as usize * h as usize;
        self.cells.clear();
        self.cells.resize(n, Cell::default());
    }

    pub fn clear(&mut self) {
        self.cells.fill(Cell::default());
    }

    #[inline]
    pub fn cell(&self, x: u16, y: u16) -> Cell {
        self.cells[y as usize * self.w as usize + x as usize]
    }

    #[inline]
    pub fn put(&mut self, x: u16, y: u16, ch: char, style: Style) {
        if x < self.w && y < self.h {
            self.cells[y as usize * self.w as usize + x as usize] = Cell { ch, style };
        }
    }

    pub fn puts(&mut self, mut x: u16, y: u16, max_x: u16, s: &str, style: Style) -> u16 {
        if y >= self.h || x >= max_x {
            return x;
        }
        let lim = max_x.min(self.w);
        let row = y as usize * self.w as usize;
        for ch in s.chars() {
            if x >= lim {
                break;
            }
            self.cells[row + x as usize] = Cell { ch, style };
            x += 1;
        }
        x
    }

    pub fn puts_right(&mut self, r: Rect, y: u16, s: &str, style: Style) {
        let len = s.chars().count().min(r.w as usize) as u16;
        let x = r.right().saturating_sub(len);
        self.puts(x, y, r.right(), s, style);
    }

    pub fn fill_rect(&mut self, r: Rect, ch: char, style: Style) {
        for y in r.y..r.bottom().min(self.h) {
            let row = y as usize * self.w as usize;
            for x in r.x..r.right().min(self.w) {
                self.cells[row + x as usize] = Cell { ch, style };
            }
        }
    }

    pub fn hline(&mut self, x: u16, y: u16, w: u16, ch: char, style: Style) {
        if y >= self.h {
            return;
        }
        let row = y as usize * self.w as usize;
        for cx in x..(x + w).min(self.w) {
            self.cells[row + cx as usize] = Cell { ch, style };
        }
    }

    /// Plain bordered panel (`┌─ TITLE ─── meta ─┐`) — no red borders or gamer wedges.
    pub fn draw_box(&mut self, r: Rect, title: &str, meta: &[(&str, Style)]) -> Rect {
        if r.w < 2 || r.h < 2 {
            return Rect::new(r.x, r.y, 0, 0);
        }
        let b = Style::DIM;
        let x0 = r.x;
        let x1 = r.right() - 1;
        let y0 = r.y;
        let y1 = r.bottom() - 1;
        self.put(x0, y0, '┌', b);
        self.put(x1, y0, '┐', b);
        self.put(x0, y1, '└', b);
        self.put(x1, y1, '┘', b);
        self.hline(x0 + 1, y0, r.w - 2, '─', b);
        self.hline(x0 + 1, y1, r.w - 2, '─', b);
        for y in (y0 + 1)..y1 {
            self.put(x0, y, '│', b);
            self.put(x1, y, '│', b);
        }
        if !title.is_empty() && r.w > 4 {
            let mut tx = x0 + 2;
            tx = self.puts(tx, y0, x1, " ", Style::WHITE_BOLD);
            tx = self.puts(tx, y0, x1, title, Style::WHITE_BOLD);
            self.puts(tx, y0, x1, " ", Style::WHITE_BOLD);
        }
        if !meta.is_empty() && r.w > 8 {
            let mw: usize = meta.iter().map(|(s, _)| s.chars().count()).sum();
            let title_end = x0 + 4 + title.chars().count() as u16;
            let mx = x1.saturating_sub(mw as u16 + 1);
            if mx > title_end + 1 {
                let mut cx = self.puts(mx, y0, x1, " ", Style::PLAIN);
                for &(s, st) in meta {
                    cx = self.puts(cx, y0, x1, s, st);
                }
            }
        }
        r.inner()
    }

    /// Flat single-color horizontal bar (`█` filled, `·` empty, `│` limit tick).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_bar(
        &mut self,
        x: u16,
        y: u16,
        w: u16,
        value: Option<f64>,
        lo: f64,
        hi: f64,
        color: Color,
        tick: Option<f64>,
    ) -> u16 {
        let span = (hi - lo).max(1e-9);
        let filled = value
            .map(|v| (((v - lo) / span).clamp(0.0, 1.0) * w as f64).round() as u16)
            .unwrap_or(0);
        let tick_i = tick.map(|t| ((((t - lo) / span).clamp(0.0, 1.0)) * w as f64).floor() as u16);
        let fill_st = Style::fg(color);
        let tick_st = Style::fg(Color::Red);
        for i in 0..w {
            let (ch, st) = if value.is_some() && i < filled {
                ('█', fill_st)
            } else if Some(i) == tick_i {
                ('│', tick_st)
            } else {
                ('·', Style::DIM)
            };
            self.put(x + i, y, ch, st);
        }
        x + w
    }

    /// Plain text throttle tags (no background-filled pills).
    pub fn draw_throttles(&mut self, mut x: u16, y: u16, max_x: u16, names: &[&str]) -> u16 {
        if names.is_empty() {
            return self.puts(x, y, max_x, "none", Style::fg(Color::Green));
        }
        for (i, &n) in names.iter().enumerate() {
            if i > 0 {
                x = self.puts(x, y, max_x, " ", Style::PLAIN);
            }
            let col = if metrics::is_thermal(n) {
                Color::Red
            } else {
                Color::Yellow
            };
            x = self.puts(x, y, max_x, "[", Style::DIM);
            x = self.puts(x, y, max_x, n, Style::bold(col));
            x = self.puts(x, y, max_x, "]", Style::DIM);
        }
        x
    }

    pub fn draw_sparkline(&mut self, r: Rect, data: &[u64], max: u64, color: Color) {
        if r.w == 0 || r.h == 0 || data.is_empty() {
            return;
        }
        const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
        let max = max.max(1) as f64;
        let st = Style::fg(color);
        let y_bot = r.bottom() - 1;
        let n = data.len().min(r.w as usize);
        let start = data.len() - n;
        for (i, &v) in data[start..].iter().enumerate() {
            if v == 0 {
                continue;
            }
            let norm = (v as f64 / max).clamp(0.0, 1.0);
            let total_eighths = (norm * (r.h as f64 * 8.0)).round() as usize;
            let full_rows = (total_eighths / 8).min(r.h as usize);
            let rem = total_eighths % 8;
            let cx = r.x + i as u16;
            for k in 0..full_rows {
                self.put(cx, y_bot - k as u16, '█', st);
            }
            if rem > 0 && full_rows < r.h as usize {
                self.put(cx, y_bot - full_rows as u16, BARS[rem - 1], st);
            }
        }
    }

    /// Minimal Braille line chart with optional horizontal reference lines.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_chart(
        &mut self,
        r: Rect,
        x_bounds: [f64; 2],
        y_bounds: [f64; 2],
        x_labels: [&str; 3],
        y_labels: [&str; 3],
        hlines: &[(f64, Color)],
        series: &[(&[(f64, f64)], Color)],
    ) {
        if r.w < 10 || r.h < 4 {
            return;
        }
        let yw = y_labels
            .iter()
            .map(|s| s.chars().count())
            .max()
            .unwrap_or(3)
            .min(6) as u16;
        let px = r.x + yw + 1; // plot area left
        let pw = r.w.saturating_sub(yw + 1);
        let ph = r.h.saturating_sub(2); // leave x-axis + x-labels
        if pw < 2 || ph < 2 {
            return;
        }
        let py = r.y;
        let ax_y = py + ph;

        // Y-axis line & labels
        for y in py..ax_y {
            self.put(r.x + yw, y, '│', Style::DIM);
        }
        self.put(r.x + yw, ax_y, '└', Style::DIM);
        self.hline(px, ax_y, pw, '─', Style::DIM);

        let y_pos = [ax_y.saturating_sub(1), py + ph / 2, py];
        for (lbl, &ly) in y_labels.iter().zip(&y_pos) {
            let l = lbl.chars().count() as u16;
            let lx = r.x + yw.saturating_sub(l);
            self.puts(lx, ly, r.x + yw, lbl, Style::DIM);
        }

        // X-axis labels
        let ly = ax_y + 1;
        if ly < r.bottom() {
            self.puts(px, ly, r.right(), x_labels[0], Style::DIM);
            let mlen = x_labels[1].chars().count() as u16;
            let mx = px + pw / 2 - mlen / 2;
            self.puts(mx, ly, r.right(), x_labels[1], Style::DIM);
            let rlen = x_labels[2].chars().count() as u16;
            let rx = (px + pw).saturating_sub(rlen);
            self.puts(rx, ly, r.right(), x_labels[2], Style::DIM);
        }

        let xspan = (x_bounds[1] - x_bounds[0]).max(1e-9);
        let yspan = (y_bounds[1] - y_bounds[0]).max(1e-9);

        // Horizontal reference lines (SW CTF / crit)
        for &(yv, col) in hlines {
            if yv >= y_bounds[0] && yv <= y_bounds[1] {
                let fy = 1.0 - (yv - y_bounds[0]) / yspan;
                let cy = py + ((fy * (ph - 1) as f64).round() as u16).min(ph - 1);
                self.hline(px, cy, pw, '┄', Style::fg(col));
            }
        }

        // Braille plot grid: 2x4 sub-pixels per terminal cell
        let gw = (pw as usize) * 2;
        let gh = (ph as usize) * 4;
        let mut bits = vec![0u8; pw as usize * ph as usize];
        let mut cols = vec![Color::Default; pw as usize * ph as usize];

        let mut set_dot = |dx: i32, dy: i32, col: Color| {
            if dx < 0 || dy < 0 || dx >= gw as i32 || dy >= gh as i32 {
                return;
            }
            let cx = (dx as usize) / 2;
            let cy = (dy as usize) / 4;
            let sx = (dx as usize) % 2;
            let sy = (dy as usize) % 4;
            let bit: u8 = match (sx, sy) {
                (0, 0) => 0x01,
                (0, 1) => 0x02,
                (0, 2) => 0x04,
                (0, 3) => 0x40,
                (1, 0) => 0x08,
                (1, 1) => 0x10,
                (1, 2) => 0x20,
                (1, 3) => 0x80,
                _ => 0,
            };
            let idx = cy * pw as usize + cx;
            bits[idx] |= bit;
            cols[idx] = col;
        };

        for &(pts, col) in series {
            if pts.is_empty() {
                continue;
            }
            let map_pt = |(xv, yv): (f64, f64)| -> (i32, i32) {
                let fx = ((xv - x_bounds[0]) / xspan).clamp(0.0, 1.0);
                let fy = (1.0 - (yv - y_bounds[0]) / yspan).clamp(0.0, 1.0);
                (
                    (fx * (gw - 1) as f64).round() as i32,
                    (fy * (gh - 1) as f64).round() as i32,
                )
            };
            let mut prev = map_pt(pts[0]);
            set_dot(prev.0, prev.1, col);
            for &pt in &pts[1..] {
                let cur = map_pt(pt);
                // Bresenham line
                let mut x0 = prev.0;
                let mut y0 = prev.1;
                let (x1, y1) = cur;
                let dx = (x1 - x0).abs();
                let sx = if x0 < x1 { 1 } else { -1 };
                let dy = -(y1 - y0).abs();
                let sy = if y0 < y1 { 1 } else { -1 };
                let mut err = dx + dy;
                loop {
                    set_dot(x0, y0, col);
                    if x0 == x1 && y0 == y1 {
                        break;
                    }
                    let e2 = 2 * err;
                    if e2 >= dy {
                        err += dy;
                        x0 += sx;
                    }
                    if e2 <= dx {
                        err += dx;
                        y0 += sy;
                    }
                }
                prev = cur;
            }
        }

        for cy in 0..ph as usize {
            for cx in 0..pw as usize {
                let b = bits[cy * pw as usize + cx];
                if b != 0 {
                    let ch = char::from_u32(0x2800 + b as u32).unwrap_or('·');
                    self.put(
                        px + cx as u16,
                        py + cy as u16,
                        ch,
                        Style::fg(cols[cy * pw as usize + cx]),
                    );
                }
            }
        }
    }

    /// Emit minimal ANSI diff from `prev` into `out` and sync `prev` with `self`.
    pub fn flush_diff(&self, prev: &mut Canvas, out: &mut Vec<u8>, full: bool) {
        out.clear();
        let force = full || prev.w != self.w || prev.h != self.h;
        if force {
            prev.resize_clear(self.w, self.h);
            out.extend_from_slice(b"\x1b[0m\x1b[2J\x1b[H");
        }
        let mut cur_st = Style::PLAIN;
        let mut last_x: u16 = u16::MAX;
        let mut last_y: u16 = u16::MAX;
        let mut cbuf = [0u8; 4];

        for y in 0..self.h {
            let row = y as usize * self.w as usize;
            let mut x = 0u16;
            while x < self.w {
                let idx = row + x as usize;
                let cell = self.cells[idx];
                if !force && cell == prev.cells[idx] {
                    x += 1;
                    continue;
                }
                if force && cell == Cell::default() {
                    // Count run of default blank cells on this row
                    let start = x;
                    while x < self.w && self.cells[row + x as usize] == Cell::default() {
                        prev.cells[row + x as usize] = Cell::default();
                        x += 1;
                    }
                    let run = x - start;
                    // If continuing mid-line and gap is short (< 8 spaces), emit spaces
                    // directly (1 B/space) instead of a ~9 B CSI cursor move.
                    if x < self.w && y == last_y && start == last_x.wrapping_add(1) && run < 8 {
                        if cur_st != Style::PLAIN {
                            out.extend_from_slice(b"\x1b[0m");
                            cur_st = Style::PLAIN;
                        }
                        for _ in 0..run {
                            out.push(b' ');
                        }
                        last_x = x - 1;
                    }
                    continue;
                }
                prev.cells[idx] = cell;
                if y != last_y || x != last_x.wrapping_add(1) {
                    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                }
                if cell.style != cur_st {
                    write_sgr(out, cell.style);
                    cur_st = cell.style;
                }
                out.extend_from_slice(cell.ch.encode_utf8(&mut cbuf).as_bytes());
                last_x = x;
                last_y = y;
                x += 1;
            }
        }
        if cur_st != Style::PLAIN {
            out.extend_from_slice(b"\x1b[0m");
        }
    }
}

fn write_sgr(out: &mut Vec<u8>, s: Style) {
    out.extend_from_slice(b"\x1b[0");
    if s.bold {
        out.extend_from_slice(b";1");
    }
    if s.dim {
        out.extend_from_slice(b";2");
    }
    if s.rev {
        out.extend_from_slice(b";7");
    }
    match s.fg {
        Color::Default => {}
        Color::White => out.extend_from_slice(b";97"),
        Color::Red => out.extend_from_slice(b";31"),
        Color::Yellow => out.extend_from_slice(b";33"),
        Color::Green => out.extend_from_slice(b";32"),
        Color::Cyan => out.extend_from_slice(b";36"),
        Color::Magenta => out.extend_from_slice(b";35"),
    }
    out.push(b'm');
}

// ──────────────────────── text helpers ────────────────────────

pub fn temp_str(v: Option<f64>) -> String {
    v.map(|t| format!("{t:5.1}°C"))
        .unwrap_or_else(|| "   --  ".into())
}

pub fn num(v: Option<f64>, prec: usize, unit: &str) -> String {
    v.map(|x| format!("{x:.prec$}{unit}"))
        .unwrap_or_else(|| "--".into())
}

pub fn pad(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n >= w {
        s.chars().take(w).collect()
    } else {
        format!("{s}{}", " ".repeat(w - n))
    }
}

pub fn rpad(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n >= w {
        s.chars().take(w).collect()
    } else {
        format!("{}{s}", " ".repeat(w - n))
    }
}

/// Word-wrap `text` after a fixed-width key prefix, drawing directly onto `Canvas`.
pub fn draw_wrap_kv(
    c: &mut Canvas,
    r: Rect,
    mut y: u16,
    key: &str,
    key_st: Style,
    text: &str,
    val_st: Style,
) -> u16 {
    let indent = key.chars().count() as u16;
    let avail = (r.w as usize).saturating_sub(indent as usize).max(10);
    let mut first = true;
    let mut cur = String::new();
    let emit = |c: &mut Canvas, y: &mut u16, first: &mut bool, line: &str| {
        if *y >= r.bottom() {
            return;
        }
        if *first {
            c.puts(r.x, *y, r.right(), key, key_st);
            *first = false;
        }
        c.puts(r.x + indent, *y, r.right(), line, val_st);
        *y += 1;
    };
    for word in text.split_whitespace() {
        if !cur.is_empty() && cur.chars().count() + 1 + word.chars().count() > avail {
            emit(c, &mut y, &mut first, &cur);
            cur.clear();
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
    }
    if !cur.is_empty() || first {
        emit(c, &mut y, &mut first, &cur);
    }
    y
}
