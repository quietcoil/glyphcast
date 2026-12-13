//! Outputs: a PNG (wallpaper), ANSI truecolor (terminal), plain text.

use crate::atlas::Atlas;
use crate::convert::Grid;
use image::{Rgb, RgbImage};
use std::fmt::Write;

/// Draws the grid on a `width` x `height` canvas, starting at `offset`. Outside the grid
/// stays black.
pub fn png(grid: &Grid, atlas: &Atlas, width: u32, height: u32, offset: (u32, u32)) -> RgbImage {
    let (cw, ch) = (atlas.cw, atlas.ch);
    let mut out = RgbImage::new(width, height);
    for cy in 0..grid.rows {
        for cx in 0..grid.cols {
            let cell = grid.at(cx, cy);
            let cov = &atlas.glyphs[cell.glyph].cov;
            for y in 0..ch {
                for x in 0..cw {
                    let a = cov[y * cw + x];
                    let px = std::array::from_fn(|c| {
                        (cell.bg[c] as f32 * (1.0 - a) + cell.fg[c] as f32 * a).round() as u8
                    });
                    let (ox, oy) = (offset.0 + (cx * cw + x) as u32, offset.1 + (cy * ch + y) as u32);
                    if ox < width && oy < height {
                        out.put_pixel(ox, oy, Rgb(px));
                    }
                }
            }
        }
    }
    out
}

/// 24-bit color escapes; a color code is only emitted when it changes.
pub fn ansi(grid: &Grid, with_bg: bool) -> String {
    let mut s = String::with_capacity(grid.cells.len() * 20);
    for y in 0..grid.rows {
        let (mut fg, mut bg) = (None, None);
        for x in 0..grid.cols {
            let c = grid.at(x, y);
            if with_bg && bg != Some(c.bg) {
                let [r, g, b] = c.bg;
                let _ = write!(s, "\x1b[48;2;{r};{g};{b}m");
                bg = Some(c.bg);
            }
            if c.ch != ' ' && fg != Some(c.fg) {
                let [r, g, b] = c.fg;
                let _ = write!(s, "\x1b[38;2;{r};{g};{b}m");
                fg = Some(c.fg);
            }
            s.push(c.ch);
        }
        s.push_str("\x1b[0m\n");
    }
    s
}

pub fn text(grid: &Grid) -> String {
    let mut s = String::with_capacity((grid.cols + 1) * grid.rows);
    for y in 0..grid.rows {
        let line: String = (0..grid.cols).map(|x| grid.at(x, y).ch).collect();
        s.push_str(line.trim_end());
        s.push('\n');
    }
    s
}
