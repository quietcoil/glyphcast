//! Draws a grid of glyphs into an image.

use crate::atlas::Atlas;
use crate::convert::Grid;
use image::{Rgb, RgbImage};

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
