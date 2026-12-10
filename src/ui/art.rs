//! ASCII pixel art of the ASUS ROG "Fearless Eye" logo, drawn in red.
//! Traced from a 52x12 px bitmap, one character per 2x2 px cell (26x6 terminal cells),
//! picking the glyph that best matches the cell's filled pixels:
//! `8` full, `"` top half, `o` bottom half, `d b P Y` three quarters, `' .` single corners.
//! Plain 7-bit ASCII, so it renders in any font; zero allocations.

use super::canvas::{Canvas, Color, Style};

pub const LOGO_W: u16 = 26;
pub const LOGO_H: u16 = 6;

pub const LOGO: [&str; 6] = [
    r#"              .oo8888P""" "#,
    r#"           .o88""   ood8P""#,
    r#"b        o88"  oo88""'.88P"#,
    r#"'8. Yooo8P' od8""    d88" "#,
    r#" '"' Y88' "88bo.   .d88'  "#,
    r#"      'Yb    """""""""    "#,
];

pub fn draw_logo(c: &mut Canvas, x: u16, y: u16) {
    for (row, line) in LOGO.iter().enumerate() {
        c.puts(x, y + row as u16, x + LOGO_W, line, Style::bold(Color::Red));
    }
}
