//! Simple black-and-white pixel art of the ASUS ROG "Fearless Eye" logo.
//! Precomputed quadrant-block cells (52x12 px -> 26x6 terminal cells): zero allocations, monochrome.

use super::canvas::{Canvas, Style};

pub const LOGO_W: u16 = 26;
pub const LOGO_H: u16 = 6;

pub const LOGO: [&str; 6] = [
    "              ▗▄▄████▛▀▀▀ ",
    "           ▗▄██▀▀   ▄▄▟█▛▀",
    "▙        ▄██▀  ▄▄██▀▀▘▗██▌",
    "▝█▖ ▜▄▄▄█▛▘ ▄▟█▀▀    ▟██▀ ",
    " ▝▀▘ ▜██▘ ▀██▙▄▖   ▗▟██▘  ",
    "      ▝▜▙    ▀▀▀▀▀▀▀▀▀    ",
];

pub fn draw_logo(c: &mut Canvas, x: u16, y: u16) {
    for (row, line) in LOGO.iter().enumerate() {
        c.puts(x, y + row as u16, x + LOGO_W, line, Style::WHITE);
    }
}
