//! Picks one glyph and one color per cell.
//!
//! A cell's cost against a glyph has two parts:
//!   tone       (cell brightness - glyph density)^2
//!   structure  1 - correlation(cell pattern, glyph shape)
//! Structure only weighs in where the cell actually has a pattern (local contrast), so flat
//! areas are chosen by density and edges by shape: a diagonal gets `/`, a vertical edge `|`.
//! The tone error left by each choice is diffused to the neighbours (Floyd-Steinberg), so
//! gradients keep their average brightness with only a handful of densities.

use crate::atlas::Atlas;
use image::RgbImage;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ColorMode {
    /// Original hue; dull areas go gray, saturated ones keep their color
    Color,
    /// Exact average color of the area under the strokes
    Raw,
    /// White/gray only
    Mono,
    /// Grays, and red only where the image is red
    Red,
}

#[derive(Clone, Debug)]
pub struct Params {
    /// Weight of shape against tone (0 = classic brightness ramp).
    pub structure: f32,
    /// Fraction of the tone error passed on to the neighbours (0 = none).
    pub dither: f32,
    pub gamma: f32,
    pub color: ColorMode,
    /// Multiplies saturation before coloring.
    pub saturation: f32,
    /// Cell background = average color * this (0 = black).
    pub bg: f32,
}

impl Default for Params {
    fn default() -> Self {
        Self { structure: 0.35, dither: 0.7, gamma: 0.7, color: ColorMode::Color, saturation: 1.0, bg: 0.0 }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Cell {
    pub glyph: usize,
    pub ch: char,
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
}

struct Stat {
    tone: f32,
    contrast: f32,
    corr: Vec<f32>,
}

/// `img` must be exactly `cols * atlas.cw` by `rows * atlas.ch` pixels.
pub fn convert(img: &RgbImage, atlas: &Atlas, cols: usize, rows: usize, p: &Params) -> Grid {
    let (cw, ch) = (atlas.cw, atlas.ch);
    assert_eq!((img.width() as usize, img.height() as usize), (cols * cw, rows * ch));
    let rgb: Vec<[f32; 3]> = img.pixels().map(|px| px.0.map(|c| c as f32 / 255.0)).collect();
    let lum = tone_map(&rgb, p);
    let w = cols * cw;
    let n = cw * ch;

    let stats: Vec<Stat> = (0..cols * rows)
        .into_par_iter()
        .map(|i| {
            let (cx, cy) = (i % cols, i / cols);
            let mut patch = Vec::with_capacity(n);
            for y in 0..ch {
                let row = (cy * ch + y) * w + cx * cw;
                patch.extend_from_slice(&lum[row..row + cw]);
            }
            let m = patch.iter().sum::<f32>() / n as f32;
            patch.iter_mut().for_each(|v| *v -= m);
            let norm = patch.iter().map(|v| v * v).sum::<f32>().sqrt();
            let corr = if norm > 1e-4 {
                atlas
                    .glyphs
                    .iter()
                    .map(|g| g.shape.iter().zip(&patch).map(|(a, b)| a * b).sum::<f32>() / norm)
                    .collect()
            } else {
                vec![0.0; atlas.glyphs.len()]
            };
            Stat { tone: m, contrast: norm / (n as f32).sqrt(), corr }
        })
        .collect();

    // sequential pass: error diffusion needs the previous choices. Serpentine rows avoid
    // the diagonal drift of always scanning left to right.
    let mut tone: Vec<f32> = stats.iter().map(|s| s.tone).collect();
    let mut choice = vec![0usize; cols * rows];
    for y in 0..rows {
        let ltr = y % 2 == 0;
        for k in 0..cols {
            let x = if ltr { k } else { cols - 1 - k };
            let i = y * cols + x;
            let s = &stats[i];
            let t = tone[i].clamp(0.0, 1.0);
            let wst = p.structure * smoothstep(0.05, 0.20, s.contrast);
            let (best, _) = atlas
                .glyphs
                .iter()
                .enumerate()
                .map(|(gi, g)| {
                    let d = t - g.density;
                    (gi, d * d + wst * (1.0 - s.corr[gi]))
                })
                .fold((0, f32::INFINITY), |a, b| if b.1 < a.1 { b } else { a });
            choice[i] = best;
            let err = (t - atlas.glyphs[best].density) * p.dither;
            let fwd: isize = if ltr { 1 } else { -1 };
            let mut give = |dx: isize, dy: usize, f: f32| {
                let nx = x as isize + dx;
                if nx >= 0 && (nx as usize) < cols && y + dy < rows {
                    tone[(y + dy) * cols + nx as usize] += err * f;
                }
            };
            give(fwd, 0, 7.0 / 16.0);
            give(-fwd, 1, 3.0 / 16.0);
            give(0, 1, 5.0 / 16.0);
            give(fwd, 1, 1.0 / 16.0);
        }
    }

    let cells = (0..cols * rows)
        .into_par_iter()
        .map(|i| {
            let (cx, cy) = (i % cols, i / cols);
            let g = &atlas.glyphs[choice[i]];
            // color of what the strokes cover; plain average if the glyph is blank
            let (mut ink, mut all) = ([0.0f32; 3], [0.0f32; 3]);
            let mut wsum = 0.0;
            for y in 0..ch {
                for x in 0..cw {
                    let px = rgb[(cy * ch + y) * w + cx * cw + x];
                    let a = g.cov[y * cw + x];
                    for c in 0..3 {
                        ink[c] += px[c] * a;
                        all[c] += px[c];
                    }
                    wsum += a;
                }
            }
            let avg = all.map(|v| v / n as f32);
            let src = if wsum > 0.5 { ink.map(|v| v / wsum) } else { avg };
            Cell {
                glyph: choice[i],
                ch: g.ch,
                fg: to_u8(style(src, stats[i].tone, p)),
                bg: to_u8(avg.map(|v| v * p.bg)),
            }
        })
        .collect();
    Grid { cols, rows, cells }
}

/// Per-pixel brightness 0..1: color-aware luminance, stretched between the 2nd and 98th
/// percentile, then gamma.
fn tone_map(rgb: &[[f32; 3]], p: &Params) -> Vec<f32> {
    let mut lum: Vec<f32> = rgb
        .par_iter()
        .map(|&[r, g, b]| {
            let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            // luminance barely counts blue: a deep blue would come out black. With color on,
            // half of it is the strongest channel, so saturated colors don't go dull
            if p.color == ColorMode::Mono { l } else { 0.5 * l + 0.5 * r.max(g).max(b) }
        })
        .collect();
    let step = (lum.len() / 200_000).max(1);
    let mut sample: Vec<f32> = lum.iter().step_by(step).copied().collect();
    sample.sort_by(f32::total_cmp);
    let pct = |q: f32| sample[((sample.len() - 1) as f32 * q) as usize];
    let (lo, hi) = (pct(0.02), pct(0.98));
    let span = (hi - lo).max(1e-6);
    lum.par_iter_mut().for_each(|v| *v = ((*v - lo) / span).clamp(0.0, 1.0).powf(p.gamma));
    lum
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
            // pure hue (top channel = 1) mixed with white by saturation: tints from 8 %,
            // full color from 38 %. Colored strokes need more light to read.
            let k = ((sat - 0.08) / 0.30).clamp(0.0, 1.0);
            let bright = (1.0 - k) * (0.35 + 0.65 * v) + k * (0.6 + 0.4 * v);
            std::array::from_fn(|c| {
                let pure = if mx > 1e-6 { px[c] / mx } else { 1.0 };
                ((1.0 - k) * white[c] + k * pure) * bright
            })
        }
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn to_u8(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}
