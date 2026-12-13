//! Rasterizes every candidate character of the font into a cell-sized coverage map,
//! and precomputes what the matcher needs: its density and its normalized shape.

use anyhow::{anyhow, Context, Result};
use fontdue::{Font, FontSettings};

pub struct Glyph {
    pub ch: char,
    /// Ink coverage 0..1, `cw * ch` values, row-major.
    pub cov: Vec<f32>,
    /// Mean coverage, rescaled so the densest glyph of the set is 1.
    pub density: f32,
    /// Coverage minus its mean, unit length (all zeros for a blank glyph).
    pub shape: Vec<f32>,
}

pub struct Atlas {
    pub cw: usize,
    pub ch: usize,
    pub glyphs: Vec<Glyph>,
}

impl Atlas {
    pub fn new(font_bytes: &[u8], px: f32, chars: &[char]) -> Result<Self> {
        let font = Font::from_bytes(font_bytes, FontSettings { scale: px, ..Default::default() })
            .map_err(|e| anyhow!("cannot read font: {e}"))?;
        let cw = font.metrics('M', px).advance_width.round().max(1.0) as usize;
        let ch = (px * 1.25).round().max(1.0) as usize;
        let lm = font.horizontal_line_metrics(px).context("font has no horizontal metrics")?;
        // center the ascent..descent band in the cell
        let baseline = ((ch as f32 - (lm.ascent - lm.descent)) / 2.0 + lm.ascent).round() as i32;

        let mut glyphs: Vec<Glyph> = Vec::new();
        let mut push = |c: char, cov: Vec<f32>| {
            // two characters that render the same add nothing but ties
            if !glyphs.iter().any(|g| g.cov == cov) {
                glyphs.push(Glyph { ch: c, cov, density: 0.0, shape: Vec::new() });
            }
        };
        push(' ', vec![0.0; cw * ch]);
        for &c in chars {
            if c == ' ' || c.is_control() || font.lookup_glyph_index(c) == 0 {
                continue;
            }
            let (m, bmp) = font.rasterize(c, px);
            let mut cov = vec![0.0f32; cw * ch];
            let top = baseline - (m.ymin + m.height as i32);
            for y in 0..m.height {
                for x in 0..m.width {
                    let (cx, cy) = (m.xmin + x as i32, top + y as i32);
                    if cx < 0 || cy < 0 || cx >= cw as i32 || cy >= ch as i32 {
                        continue;
                    }
                    let i = cy as usize * cw + cx as usize;
                    cov[i] = (cov[i] + bmp[y * m.width + x] as f32 / 255.0).min(1.0);
                }
            }
            push(c, cov);
        }

        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let max_d = glyphs.iter().map(|g| mean(&g.cov)).fold(0.0, f32::max).max(1e-6);
        for g in &mut glyphs {
            let m = mean(&g.cov);
            g.density = m / max_d;
            let mut s: Vec<f32> = g.cov.iter().map(|v| v - m).collect();
            let norm = s.iter().map(|v| v * v).sum::<f32>().sqrt();
            let k = if norm > 1e-4 { 1.0 / norm } else { 0.0 };
            s.iter_mut().for_each(|v| *v *= k);
            g.shape = s;
        }
        Ok(Self { cw, ch, glyphs })
    }
}

/// Built-in character sets.
pub fn charset(name: &str) -> Vec<char> {
    match name {
        "ascii" => (0x20u8..0x7f).map(char::from).collect(),
        // symbols only: letters read as words and turn the image into noise
        "shapes" => " .,:;'`\"^-_~=+*<>/\\|()[]{}!?#%&$@".chars().collect(),
        "ramp" => " .·:-=+*#%@".chars().collect(),
        "blocks" => " ░▒▓█▀▄▌▐▖▗▘▝▚▞▙▛▜▟".chars().collect(),
        "lines" => " .,'`-_=|/\\()[]<>^v~:;+*#".chars().collect(),
        custom => custom.chars().collect(),
    }
}
