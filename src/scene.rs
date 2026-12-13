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
}

impl Scene {
    pub fn build(img: &RgbImage, mode: Mode, w: u32, h: u32, scale: f32, style: &Style) -> Result<Self> {
        let fitted = cover(img, w, h);
        let (pixels_img, cell, offset, cols, rows, t, mask);
        match mode {
            Mode::Normal => {
                let c = (style.line_cell * scale).round().max(1.0) as u32;
                cell = (c, c);
                (cols, rows) = (w / c, h / c);
                offset = (0, 0);
                let area = imageops::crop_imm(&fitted, 0, 0, cols * c, rows * c).to_image();
                let f = Field::new(&area, 1.0, false, 1.5 * scale);
                let edge = f.cell_mean(&f.edge, cols as usize, rows as usize, c as usize, c as usize);
                mask = order::outline_mask(&edge, cols as usize, rows as usize, style.line_amount, 6);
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
                t = order::schedule(&mask, cols as usize, rows as usize);
                pixels_img = render::png(&grid, &atlas, w, h, offset);
            }
        }
        let mut seq: Vec<u32> = (0..cols * rows).collect();
        seq.sort_by(|&a, &b| (!mask[a as usize], t[a as usize]).partial_cmp(&(!mask[b as usize], t[b as usize])).unwrap());
        let pixels = pixels_img.pixels().map(|p| u32::from_be_bytes([0, p[0], p[1], p[2]])).collect();
        Ok(Self { mode, w, h, pixels, cell, offset, cols, seq, n_outline: mask.iter().filter(|&&m| m).count() })
    }

    fn cell_rect(&self, c: u32) -> Rect {
        let (x, y) = (self.offset.0 + c % self.cols * self.cell.0, self.offset.1 + c / self.cols * self.cell.1);
        Rect { x0: x, y0: y, x1: x + self.cell.0, y1: y + self.cell.1 }
    }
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

/// Reveals a scene on a canvas the scene's size. Each step only touches the cells that
/// changed: the newly printed ones and the nozzle, a few accent-colored cells on the drawing
/// front (in ASCII, a red cursor).
pub struct Printer {
    pub scene: Arc<Scene>,
    /// Share of the time spent on the outline.
    pub outline_share: f32,
    pub accent: u32,
    done: usize,
    nozzle: Vec<u32>,
    finished: bool,
}

impl Printer {
    pub fn new(scene: Arc<Scene>, accent: u32) -> Self {
        Self { scene, outline_share: 0.35, accent, done: 0, nozzle: Vec::new(), finished: false }
    }

    pub fn finished(&self) -> bool {
        self.finished
    }

    /// Advances to `p` (0..1, linear time). Returns the area of the canvas it changed.
    pub fn step(&mut self, canvas: &mut [u32], p: f32) -> Option<Rect> {
        let s = self.scene.clone();
        if self.finished {
            return None;
        }
        if p >= 1.0 {
            canvas.copy_from_slice(&s.pixels);
            self.finished = true;
            return Some(Rect { x0: 0, y0: 0, x1: s.w, y1: s.h });
        }
        let (n, no) = (s.seq.len(), s.n_outline);
        let nf = n - no;
        let share = if no > 0 { self.outline_share } else { 0.0 };
        let k = if p < share {
            (no as f32 * p / share) as usize
        } else {
            no + (nf as f32 * ((p - share) / (1.0 - share))) as usize
        }
        .min(n)
        .max(self.done);

        let mut dmg = None;
        for c in std::mem::take(&mut self.nozzle) {
            dmg = Rect::union(dmg, self.copy(canvas, c, None));
        }
        for i in self.done..k {
            dmg = Rect::union(dmg, self.copy(canvas, s.seq[i], None));
        }
        self.done = k;
        // nozzle: the cells printed in the last moment of the current phase (as print.frag:
        // 0.6 % of the outline, 0.4 % of the fill)
        let from = if k <= no {
            k.saturating_sub((no as f32 * 0.006).ceil() as usize)
        } else {
            k.saturating_sub((nf as f32 * 0.004).ceil() as usize).max(no)
        };
        for i in from..k {
            let c = s.seq[i];
            dmg = Rect::union(dmg, self.copy(canvas, c, Some(self.accent)));
            self.nozzle.push(c);
        }
        dmg
    }

    fn copy(&self, canvas: &mut [u32], c: u32, fill: Option<u32>) -> Rect {
        let s = &self.scene;
        let r = s.cell_rect(c);
        let (x1, y1) = (r.x1.min(s.w), r.y1.min(s.h));
        for y in r.y0..y1 {
            let row = (y * s.w) as usize;
            let (a, b) = (row + r.x0 as usize, row + x1 as usize);
            match fill {
                Some(col) => canvas[a..b].fill(col),
                None => canvas[a..b].copy_from_slice(&s.pixels[a..b]),
            }
        }
        r
    }
}
