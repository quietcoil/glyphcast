//! Picks one glyph and one color per cell, in two layers, like the print:
//!
//!   outline  cells on the image's contours (order::outline_mask) get a line glyph: the one
//!            whose shape best correlates with the edge running through the cell, so a
//!            diagonal draws `/`, a curve `(`, a horizon `_`
//!   fill     every other cell gets the fill glyph closest to it in shape: both are 6 numbers,
//!            the ink in each of the cell's 2x3 regions. The cell's are the image's tone there,
//!            with its contrast inside the cell pushed (`shape`), so a dark top-left corner
//!            asks for a glyph with its ink bottom-right, and the edge of a shape stays sharp
//!            instead of being averaged into one gray. Shape only counts on real edges (the
//!            gradient at cell scale): matched by shape, mere texture (foliage, brush strokes)
//!            turns into a soup of odd glyphs. Off edges, glyphs that join their neighbours
//!            into lines (`\\\\`, `))))`, `----`) are avoided in favour of compact ones
//!            (`: + x %`) that repeat as an even texture. Optionally the tone error is diffused
//!            to the next fill cells (Floyd-Steinberg, serpentine)

use crate::analyze::Field;
use crate::atlas::{region_means, Atlas, REGIONS};
use crate::order;
use image::RgbImage;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ColorMode {
    /// Original hue; dull areas go gray, saturated ones keep their color
    Color,
    /// Exact average color under the strokes
    Raw,
    /// White/gray only
    Mono,
    /// Grays, and red only where the image is red (EVA-01)
    Red,
}

#[derive(Clone, Debug)]
pub struct Params {
    /// Fraction of cells that may be outline (0 = no outline layer).
    pub outline: f32,
    /// Outlines shorter than this many cells are dropped.
    pub min_line: usize,
    /// Fraction of the tone error passed on to the neighbours (0 = none).
    pub dither: f32,
    /// Local contrast: how much each cell's tone is pushed away from its surroundings
    /// (a blur a few cells wide), so shapes read even in flat, dark or washed-out images.
    pub detail: f32,
    /// Tones below this become empty cells: figure and ground separate, dark areas rest.
    pub black: f32,
    pub gamma: f32,
    /// How much the contrast inside a cell is pushed before matching its shape
    /// (0 = match on tone only, like a plain density ramp).
    pub shape: f32,
    /// Random jitter of each cell's tone, so flat areas get a texture of neighbouring glyphs
    /// instead of rows of the same one.
    pub grain: f32,
    pub color: ColorMode,
    /// Multiplies saturation before coloring.
    pub saturation: f32,
    /// Cell background = average color * this (0 = black).
    pub bg: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            outline: 0.12,
            min_line: 6,
            dither: 0.0,
            detail: 1.4,
            black: 0.17,
            gamma: 0.7,
            shape: 1.0,
            grain: 0.06,
            color: ColorMode::Color,
            saturation: 1.4,
            bg: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub glyph: usize,
    pub ch: char,
    pub outline: bool,
    pub fg: [u8; 3],
    pub bg: [u8; 3],
}

pub struct Grid {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Cell>,
}

impl Grid {
    pub fn at(&self, x: usize, y: usize) -> &Cell {
        &self.cells[y * self.cols + x]
    }

    pub fn outline_mask(&self) -> Vec<bool> {
        self.cells.iter().map(|c| c.outline).collect()
    }
}

/// `img` must be exactly `cols * atlas.cw` by `rows * atlas.ch` pixels.
pub fn convert(img: &RgbImage, atlas: &Atlas, cols: usize, rows: usize, p: &Params) -> Grid {
    let (cw, ch) = (atlas.cw, atlas.ch);
    assert_eq!((img.width() as usize, img.height() as usize), (cols * cw, rows * ch));
    // edges on a blur scaled to the cell: one stroke per contour, not one per pixel of texture
    let f = Field::new(img, p.gamma, p.color != ColorMode::Mono, cw as f32 / 5.0);
    let tone = shape_tone(f.cell_mean(&f.tone, cols, rows, cw, ch), cols, rows, p);
    let edges = f.cell_edges(cols, rows, cw, ch);
    let edge = &edges.mag;
    let lines: Vec<usize> = (0..atlas.glyphs.len()).filter(|&g| atlas.glyphs[g].line).collect();
    let mask = if p.outline > 0.0 && !lines.is_empty() {
        order::outline_mask(&edges, cols, rows, p.outline, p.min_line)
    } else {
        vec![false; cols * rows]
    };

    let mut choice = vec![0usize; cols * rows];
    // outline: best correlation between the edge pattern in the cell and the glyph's shape
    choice.par_iter_mut().enumerate().filter(|(i, _)| mask[*i]).for_each(|(i, out)| {
        let (cx, cy) = (i % cols, i / cols);
        let n = cw * ch;
        let mut patch = Vec::with_capacity(n);
        for y in 0..ch {
            let row = (cy * ch + y) * f.w + cx * cw;
            patch.extend_from_slice(&f.edge[row..row + cw]);
        }
        let m = patch.iter().sum::<f32>() / n as f32;
        patch.iter_mut().for_each(|v| *v -= m);
        let dot = |g: usize| atlas.glyphs[g].shape.iter().zip(&patch).map(|(s, e)| s * e).sum::<f32>();
        *out = *lines.iter().max_by(|&&a, &&b| dot(a).total_cmp(&dot(b))).unwrap();
    });

    // fill: what each cell asks for, region by region, and how much shape it really has
    let want: Vec<([f32; REGIONS], f32)> = (0..cols * rows)
        .into_par_iter()
        .map(|i| {
            let (cx, cy) = (i % cols, i / cols);
            let t = tone[i];
            let r = region_means(|x, y| f.tone[(cy * ch + y) * f.w + cx * cw + x], cw, ch);
            let mx = r.iter().copied().fold(0.0, f32::max);
            let mn = r.iter().copied().fold(1.0, f32::min);
            if p.shape <= 0.0 || mx < 1e-3 || t <= 0.0 {
                return ([t; REGIONS], 0.0);
            }
            // relative to the cell's own range, contrast pushed, then back to its tone: the
            // mean stays what shape_tone decided, the regions say where the ink goes. A cell
            // that is flat stays flat (the spread is scaled by how much there really is)
            let spread = ((mx - mn) / mx).min(1.0);
            let k = 1.0 + 2.0 * p.shape * spread;
            let rel = r.map(|v| (v / mx).max(0.0).powf(k));
            let m = rel.iter().sum::<f32>() / REGIONS as f32;
            (rel.map(|v| (v * t / m.max(1e-4)).min(1.2)), spread)
        })
        .collect();

    // how much each cell is on a real edge (0..1): gradient at cell scale, against the image's
    // own strong edges. Texture inside a cell (foliage, grain, brush strokes) doesn't count:
    // matched by shape, it turns into a soup of odd glyphs
    let strong = crate::analyze::percentile(edge, 0.9).max(1e-4);
    let on_edge: Vec<f32> = edge.iter().map(|e| ((e / strong - 0.25) / 0.6).clamp(0.0, 1.0)).collect();

    // fill: nearest glyph in shape; outline cells neither take nor pass error
    let fills: Vec<usize> = (0..atlas.glyphs.len()).filter(|&g| !atlas.glyphs[g].line).collect();
    let mut t = vec![0.0f32; cols * rows];
    for y in 0..rows {
        let ltr = y % 2 == 0;
        for k in 0..cols {
            let x = if ltr { k } else { cols - 1 - k };
            let i = y * cols + x;
            if mask[i] {
                continue;
            }
            // tone: the cell's own, a little grain (so a flat area is a texture, not rows of
            // one glyph), and the error carried from the neighbours
            let (want_i, spread) = want[i];
            let grain = p.grain * (hash(x as u32, y as u32) - 0.5);
            let w = want_i.map(|v| (v + t[i] + grain).clamp(0.0, 1.2));
            let wm = w.iter().sum::<f32>() / REGIONS as f32;
            // density always; where the ink sits, as much as the cell has a shape *and* sits on
            // a real edge. Off edges, glyphs that join their neighbours into lines are avoided
            let k = on_edge[i];
            let lambda = p.shape * spread * k;
            let flat = 0.25 * (1.0 - k);
            let gap = |g: usize| {
                let gl = &atlas.glyphs[g];
                let dev = (0..REGIONS)
                    .map(|k| ((w[k] - wm) - (gl.regions[k] - gl.density)).powi(2))
                    .sum::<f32>();
                (wm - gl.density).powi(2) * REGIONS as f32 + lambda * dev + flat * gl.link
            };
            let best = *fills.iter().min_by(|&&a, &&b| gap(a).total_cmp(&gap(b))).unwrap();
            choice[i] = best;
            let err = (wm - grain - atlas.glyphs[best].density) * p.dither;
            let fwd: isize = if ltr { 1 } else { -1 };
            for (dx, dy, w) in [(fwd, 0, 7.0), (-fwd, 1, 3.0), (0, 1, 5.0), (fwd, 1, 1.0)] {
                let nx = x as isize + dx;
                if nx >= 0 && (nx as usize) < cols && y + dy < rows {
                    let j = (y + dy) * cols + nx as usize;
                    if !mask[j] {
                        t[j] += err * w / 16.0;
                    }
                }
            }
        }
    }

    let cells = (0..cols * rows)
        .into_par_iter()
        .map(|i| {
            let (cx, cy) = (i % cols, i / cols);
            let g = &atlas.glyphs[choice[i]];
            // color of what the strokes cover; plain average if the glyph is blank
            let (mut ink, mut all, mut wsum) = ([0.0f32; 3], [0.0f32; 3], 0.0);
            for y in 0..ch {
                for x in 0..cw {
                    let px = f.rgb[(cy * ch + y) * f.w + cx * cw + x];
                    let a = g.cov[y * cw + x];
                    for c in 0..3 {
                        ink[c] += px[c] * a;
                        all[c] += px[c];
                    }
                    wsum += a;
                }
            }
            let avg = all.map(|v| v / (cw * ch) as f32);
            let mut src = if wsum > 0.5 { ink.map(|v| v / wsum) } else { avg };
            // outlines are drawn a little lit, so the contour reads even across dark areas
            // (replaced below by the light side of the contour, when it has one)
            let mut v = if mask[i] { tone[i].max(0.25 + 0.75 * edge[i].min(1.0)) } else { tone[i] };
            if mask[i] {
                // a contour parts a light side from a dark one: draw it in the light side's
                // color and brightness (true to the image, and it still reads as a line)
                let (mut sum_t, mut n) = (0.0f32, 0.0f32);
                for y in 0..ch {
                    for x in 0..cw {
                        sum_t += f.tone[(cy * ch + y) * f.w + cx * cw + x];
                        n += 1.0;
                    }
                }
                let mean_t = sum_t / n;
                let (mut lc, mut lt, mut ln) = ([0.0f32; 3], 0.0f32, 0.0f32);
                for y in 0..ch {
                    for x in 0..cw {
                        let j = (cy * ch + y) * f.w + cx * cw + x;
                        if f.tone[j] >= mean_t {
                            let px = f.rgb[j];
                            for c in 0..3 {
                                lc[c] += px[c];
                            }
                            lt += f.tone[j];
                            ln += 1.0;
                        }
                    }
                }
                if ln > 0.0 {
                    let light = lc.map(|c| c / ln);
                    let lv = ((lt / ln - p.black) / (1.0 - p.black).max(1e-3)).clamp(0.0, 1.0);
                    src = light;
                    v = tone[i].max(lv);
                }
            }
            let mut fg = style(src, v, p);
            // the glyph already carries the tone in its ink: its color brightness should only
            // make up the difference (ink x brightness = tone), not repeat the tone a second
            // time, which sinks the midtones (0.5 came out as 0.34)
            // halfway: the other half keeps the punch of a little extra contrast
            let comp = 0.5;
            if !mask[i] && g.density > 0.05 {
                let b = fg[0].max(fg[1]).max(fg[2]).max(1e-4);
                let want = (v / g.density).clamp(0.0, 1.0);
                let nb = b + comp * (want - b);
                fg = fg.map(|c| c / b * nb);
            }
            Cell { glyph: choice[i], ch: g.ch, outline: mask[i], fg: to_u8(fg), bg: to_u8(avg.map(|c| c * p.bg)) }
        })
        .collect();
    Grid { cols, rows, cells }
}

/// Cell tones: local contrast against a blur ~3 cells wide, then the black point.
fn shape_tone(mut tone: Vec<f32>, cols: usize, rows: usize, p: &Params) -> Vec<f32> {
    if p.detail > 0.0 {
        let base = crate::analyze::gaussian(&tone, cols, rows, 3.0);
        tone.iter_mut().zip(&base).for_each(|(t, b)| *t += p.detail * (*t - b));
    }
    let span = (1.0 - p.black).max(1e-3);
    tone.iter_mut().for_each(|t| *t = ((*t - p.black) / span).clamp(0.0, 1.0));
    tone
}

fn style(px: [f32; 3], v: f32, p: &Params) -> [f32; 3] {
    let white = [0.94f32; 3];
    let mx = px[0].max(px[1]).max(px[2]);
    let mn = px[0].min(px[1]).min(px[2]);
    match p.color {
        ColorMode::Raw => px,
        ColorMode::Mono => white.map(|c| c * (0.3 + 0.7 * v)),
        ColorMode::Red => {
            let redness = (px[0] - px[1].max(px[2])).max(0.0) / px[0].max(1e-6);
            if redness > 0.35 && px[0] > 0.25 {
                [0.843, 0.098, 0.129].map(|c| c * (0.45 + 0.55 * v))
            } else {
                white.map(|c| c * (0.3 + 0.7 * v))
            }
        }
        ColorMode::Color => {
            let sat = if mx > 1e-6 { (mx - mn) / mx * p.saturation } else { 0.0 };
            // pure hue (top channel = 1) mixed with white by saturation: only near-grays
            // (under 5 %) are drawn gray, the rest keeps its hue. Colored strokes get a little
            // more light to read.
            let k = (sat / 0.05).clamp(0.0, 1.0);
            let (g0, c0) = (0.35, 0.3);
            let bright = (1.0 - k) * (g0 + (1.0 - g0) * v) + k * (c0 + (1.0 - c0) * v);
            std::array::from_fn(|c| {
                let pure = if mx > 1e-6 { px[c] / mx } else { 1.0 };
                ((1.0 - k) * white[c] + k * pure) * bright
            })
        }
    }
}

/// Deterministic white noise in 0..1 per cell.
fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65535.0
}

fn to_u8(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}
