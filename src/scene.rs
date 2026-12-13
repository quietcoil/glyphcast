//! What gets printed: a full-screen picture plus the order its cells appear in, and the
//! printer that reveals it on a canvas a few cells at a time.
//!
//! Two kinds of scene, like mi-shell's two wallpaper modes:
//!   normal  the image itself, revealed on a grid of small cells (3 px) along its contours
//!   ascii   the image as ASCII art, revealed character by character, like a terminal typing

use crate::analyze::Field;
use crate::atlas::Atlas;
use crate::convert::{convert, Params};
use crate::{order, render};
use anyhow::Result;
use image::imageops::{self, FilterType};
use image::RgbImage;
use std::collections::VecDeque;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    Normal,
    Ascii,
}

impl Mode {
    pub fn other(self) -> Self {
        match self {
            Mode::Normal => Mode::Ascii,
            Mode::Ascii => Mode::Normal,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Mode::Normal => "normal",
            Mode::Ascii => "ascii",
        }
    }
}

/// How scenes are made. Sizes are in logical pixels; `Scene::build` multiplies by the
/// output's scale.
pub struct Style {
    pub params: Params,
    pub font: Vec<u8>,
    pub font_size: f32,
    pub fill: Vec<char>,
    pub lines: Vec<char>,
    /// Cell of the normal mode's print grid.
    pub line_cell: f32,
    /// Fraction of the normal mode's cells that are outline.
    pub line_amount: f32,
    /// Phosphor glow around the glyphs (0 = none).
    pub glow: f32,
    /// The image itself, blurred, under the glyphs at this brightness (0 = pure black).
    pub ghost: f32,
    /// Darkens toward the corners (0 = none, 1 = black corners): the eye goes to the center.
    pub vignette: f32,
}

pub struct Scene {
    pub mode: Mode,
    pub w: u32,
    pub h: u32,
    /// 0x00RRGGBB, row-major.
    pub pixels: Vec<u32>,
    pub cell: (u32, u32),
    pub offset: (u32, u32),
    pub cols: u32,
    /// Cells in print order: outline first (tracing order), then fill (rings).
    pub seq: Vec<u32>,
    pub n_outline: usize,
    /// The characters, row by row (ASCII mode only; empty otherwise).
    pub text: String,
}

impl Scene {
    pub fn build(img: &RgbImage, mode: Mode, w: u32, h: u32, scale: f32, style: &Style) -> Result<Self> {
        let fitted = cover(img, w, h);
        let (pixels_img, cell, offset, cols, rows, t, mask);
        let mut text = String::new();
        match mode {
            Mode::Normal => {
                let c = (style.line_cell * scale).round().max(1.0) as u32;
                cell = (c, c);
                (cols, rows) = (w / c, h / c);
                offset = (0, 0);
                let area = imageops::crop_imm(&fitted, 0, 0, cols * c, rows * c).to_image();
                let f = Field::new(&area, 1.0, false, 1.5 * scale);
                let edges = f.cell_edges(cols as usize, rows as usize, c as usize, c as usize);
                mask = order::outline_mask(&edges, cols as usize, rows as usize, style.line_amount, 6);
                t = order::schedule(&mask, cols as usize, rows as usize);
                pixels_img = fitted;
            }
            Mode::Ascii => {
                let atlas = Atlas::new(&style.font, style.font_size * scale, &style.fill, &style.lines)?;
                let (cw, ch) = (atlas.cw as u32, atlas.ch as u32);
                cell = (cw, ch);
                (cols, rows) = (w / cw, h / ch);
                offset = ((w - cols * cw) / 2, (h - rows * ch) / 2);
                let area = imageops::crop_imm(&fitted, offset.0, offset.1, cols * cw, rows * ch).to_image();
                let grid = convert(&area, &atlas, cols as usize, rows as usize, &style.params);
                mask = grid.outline_mask();
                for (i, c) in grid.cells.iter().enumerate() {
                    text.push(c.ch);
                    if (i + 1) % grid.cols == 0 {
                        text.push('\n');
                    }
                }
                t = order::schedule(&mask, cols as usize, rows as usize);
                pixels_img = light(render::png(&grid, &atlas, w, h, offset), &fitted, cw as f32, style);
            }
        }
        let mut seq: Vec<u32> = (0..cols * rows).collect();
        seq.sort_by(|&a, &b| (!mask[a as usize], t[a as usize]).partial_cmp(&(!mask[b as usize], t[b as usize])).unwrap());
        let pixels = pixels_img.pixels().map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]])).collect();
        Ok(Self { mode, w, h, pixels, cell, offset, cols, seq, n_outline: mask.iter().filter(|&&m| m).count(), text })
    }

    fn cell_rect(&self, c: u32) -> Rect {
        let (x, y) = (self.offset.0 + c % self.cols * self.cell.0, self.offset.1 + c / self.cols * self.cell.1);
        Rect { x0: x, y0: y, x1: x + self.cell.0, y1: y + self.cell.1 }
    }
}

/// The ASCII art's light: glyphs + a soft bloom of themselves + the image, blurred and
/// dim, underneath. The bloom is what makes it read as lit characters rather than print;
/// the ghost gives depth and keeps the picture readable between the glyphs.
fn light(glyphs: RgbImage, image: &RgbImage, cell: f32, style: &Style) -> RgbImage {
    if style.glow <= 0.0 && style.ghost <= 0.0 && style.vignette <= 0.0 {
        return glyphs;
    }
    let (w, h) = (glyphs.width() as f32, glyphs.height() as f32);
    let bloom = (style.glow > 0.0).then(|| imageops::fast_blur(&glyphs, cell * 0.6));
    let ghost = (style.ghost > 0.0).then(|| imageops::fast_blur(image, cell * 1.5));
    let mut out = glyphs;
    for (x, y, px) in out.enumerate_pixels_mut() {
        for c in 0..3 {
            let mut v = px[c] as f32;
            if let Some(b) = &bloom {
                v += b.get_pixel(x, y)[c] as f32 * style.glow;
            }
            if let Some(g) = &ghost {
                // under the glyphs only where they leave it dark
                v += g.get_pixel(x, y)[c] as f32 * style.ghost * (1.0 - px[c] as f32 / 255.0);
            }
            if style.vignette > 0.0 {
                // elliptical, flat in the middle, falling off over the outer third
                let (dx, dy) = ((x as f32 / w - 0.5) * 2.0, (y as f32 / h - 0.5) * 2.0);
                let r = ((dx * dx + dy * dy).sqrt() - 0.45).max(0.0) / 0.95;
                v *= 1.0 - style.vignette * (r * r * (3.0 - 2.0 * r)).min(1.0);
            }
            px[c] = v.min(255.0) as u8;
        }
    }
    out
}

/// Scale to cover `w` x `h` and crop the center (like CSS `object-fit: cover`).
pub fn cover(img: &RgbImage, w: u32, h: u32) -> RgbImage {
    let k = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let (sw, sh) = (((img.width() as f32 * k).ceil() as u32).max(w), ((img.height() as f32 * k).ceil() as u32).max(h));
    let scaled = imageops::resize(img, sw, sh, FilterType::Lanczos3);
    imageops::crop_imm(&scaled, (sw - w) / 2, (sh - h) / 2, w, h).to_image()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
}

impl Rect {
    fn union(a: Option<Rect>, b: Rect) -> Option<Rect> {
        Some(match a {
            None => b,
            Some(a) => Rect { x0: a.x0.min(b.x0), y0: a.y0.min(b.y0), x1: a.x1.max(b.x1), y1: a.y1.max(b.y1) },
        })
    }
}

/// Reveals a scene on a canvas the scene's size, like phosphor: each cell lights up in the
/// accent color when printed (the newest ones as a solid cursor, the nozzle) and cools down
/// to its own color over `afterglow`. Each step only touches the cells that changed.
pub struct Printer {
    pub scene: Arc<Scene>,
    /// Share of the time spent on the outline.
    pub outline_share: f32,
    pub accent: [f32; 3],
    /// How long a cell glows after being printed, in units of the whole print.
    pub afterglow: f32,
    done: usize,
    /// Printed cells still glowing, oldest first: (cell, when it was printed, outline?).
    trail: VecDeque<(u32, f32, bool)>,
    last_p: f32,
    finished: bool,
}

impl Printer {
    pub fn new(scene: Arc<Scene>, accent: u32, afterglow: f32) -> Self {
        let [_, r, g, b] = accent.to_be_bytes();
        Self {
            scene,
            outline_share: 0.35,
            accent: [r as f32, g as f32, b as f32],
            afterglow: afterglow.max(1e-3),
            done: 0,
            trail: VecDeque::new(),
            last_p: 0.0,
            finished: false,
        }
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Jumps to the end: the whole scene, nothing glowing.
    pub fn finish(&mut self, canvas: &mut [u32]) -> Rect {
        canvas.copy_from_slice(&self.scene.pixels);
        self.finished = true;
        self.trail.clear();
        Rect { x0: 0, y0: 0, x1: self.scene.w, y1: self.scene.h }
    }

    /// Advances to `p` (linear time: 0..1 prints, then the last cells cool down until
    /// 1 + afterglow). Returns the area of the canvas it changed.
    pub fn step(&mut self, canvas: &mut [u32], p: f32) -> Option<Rect> {
        if self.finished {
            return None;
        }
        if p >= 1.0 + self.afterglow {
            return Some(self.finish(canvas));
        }
        let s = self.scene.clone();
        let (n, no) = (s.seq.len(), s.n_outline);
        let nf = n - no;
        let share = if no > 0 { self.outline_share } else { 0.0 };
        let k = if p >= 1.0 {
            n
        } else if p < share {
            (no as f32 * p / share) as usize
        } else {
            no + (nf as f32 * ((p - share) / (1.0 - share))) as usize
        }
        .min(n)
        .max(self.done);

        // newly printed cells are born spread over the time since the last step, so a slow
        // frame doesn't light a whole block at once
        let (p0, fresh) = (self.last_p.min(p), k - self.done);
        for (j, i) in (self.done..k).enumerate() {
            self.trail.push_back((s.seq[i], p0 + (p - p0) * (j + 1) as f32 / fresh as f32, i < no));
        }
        let mut dmg = None;
        if k == n && self.done < n {
            dmg = self.margins(canvas); // the strips outside the grid, once
        }
        self.done = k;
        self.last_p = p;

        let mut keep = 0;
        for idx in 0..self.trail.len() {
            let (c, born, line) = self.trail[idx];
            let age = (p - born) / self.afterglow;
            if age >= 1.0 {
                dmg = Rect::union(dmg, self.paint(canvas, c, 0.0, false));
            } else {
                dmg = Rect::union(dmg, self.paint(canvas, c, 1.0 - age, line));
                keep += 1;
            }
        }
        // drop the cooled ones (they are the oldest, at the front)
        while self.trail.len() > keep {
            self.trail.pop_front();
        }
        dmg
    }

    /// Copies what lies outside the grid (a few pixels at the edges).
    fn margins(&self, canvas: &mut [u32]) -> Option<Rect> {
        let s = &self.scene;
        let rows = s.seq.len() as u32 / s.cols.max(1);
        let (gx0, gy0) = s.offset;
        let (gx1, gy1) = (gx0 + s.cols * s.cell.0, gy0 + rows * s.cell.1);
        for y in 0..s.h {
            let row = (y * s.w) as usize;
            if y < gy0 || y >= gy1 {
                canvas[row..row + s.w as usize].copy_from_slice(&s.pixels[row..row + s.w as usize]);
            } else {
                canvas[row..row + gx0 as usize].copy_from_slice(&s.pixels[row..row + gx0 as usize]);
                canvas[row + gx1 as usize..row + s.w as usize].copy_from_slice(&s.pixels[row + gx1 as usize..row + s.w as usize]);
            }
        }
        Some(Rect { x0: 0, y0: 0, x1: s.w, y1: s.h })
    }

    /// Draws a cell at heat `k` (1 = just printed, 0 = its own color). The pen tracing the
    /// outline leaves a short solid cursor; the fill only glows.
    fn paint(&self, canvas: &mut [u32], c: u32, k: f32, pen: bool) -> Rect {
        let s = &self.scene;
        let r = s.cell_rect(c);
        let (x1, y1) = (r.x1.min(s.w), r.y1.min(s.h));
        let a = self.accent;
        for y in r.y0..y1 {
            let row = (y * s.w) as usize;
            let (lo, hi) = (row + r.x0 as usize, row + x1 as usize);
            if k <= 0.0 {
                canvas[lo..hi].copy_from_slice(&s.pixels[lo..hi]);
                continue;
            }
            for (dst, &src) in canvas[lo..hi].iter_mut().zip(&s.pixels[lo..hi]) {
                let [_, r0, g0, b0] = src.to_be_bytes();
                let px = [r0 as f32, g0 as f32, b0 as f32];
                let out: [f32; 3] = if pen && k > 0.8 {
                    a // the nozzle: a solid block of accent, like a cursor
                } else {
                    // phosphor cooling: the ink glows in the accent, ASCII's black stays black
                    let heat = if pen { k * k } else { 0.75 * k * k * k };
                    let ink = match s.mode {
                        Mode::Ascii => (px[0].max(px[1]).max(px[2]) / 255.0 * 1.6).min(1.0),
                        Mode::Normal => 0.7,
                    };
                    std::array::from_fn(|i| px[i] + (a[i] * ink - px[i]) * heat)
                };
                *dst = u32::from_be_bytes([0, out[0] as u8, out[1] as u8, out[2] as u8]);
            }
        }
        r
    }
}
