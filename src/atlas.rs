//! Rasterizes every candidate character of the font into a cell-sized coverage map,
//! and precomputes what the matcher needs: its density and its normalized shape.

use anyhow::{anyhow, Context, Result};
use fontdue::{Font, FontSettings};

pub struct Glyph {
    pub ch: char,
    /// Line glyph (drawn on outlines) rather than fill glyph (drawn by tone).
    pub line: bool,
    /// Ink coverage 0..1, `cw * ch` values, row-major.
    pub cov: Vec<f32>,
    /// Mean coverage, rescaled so the densest fill glyph is 1.
    pub density: f32,
    /// Coverage minus its mean, unit length (all zeros for a blank glyph).
    pub shape: Vec<f32>,
    /// Mean coverage of each of the cell's 2x3 regions, on the same scale as `density`:
    /// where in the cell the ink is. Fill glyphs are matched on this.
    pub regions: [f32; REGIONS],
    /// Share of the ink near the cell's borders (0..1). Repeated cell after cell, such a glyph
    /// joins its neighbours into lines (`\\\\`, `))))`, `----`): fine on an edge, wrong on a
    /// flat area, which wants compact marks (`: + * x %`) that repeat as an even texture.
    pub link: f32,
}

/// The cell is split in 2 columns x 3 rows (cells are about twice as tall as wide).
pub const REGIONS: usize = 6;

/// Region index (0..REGIONS) of pixel (x, y) in a `cw` x `ch` cell.
pub fn region(x: usize, y: usize, cw: usize, ch: usize) -> usize {
    (y * 3 / ch).min(2) * 2 + (x * 2 / cw).min(1)
}

/// Mean of `v` (a `cw` x `ch` cell, row-major) in each region.
pub fn region_means(v: impl Fn(usize, usize) -> f32, cw: usize, ch: usize) -> [f32; REGIONS] {
    let (mut sum, mut n) = ([0.0f32; REGIONS], [0.0f32; REGIONS]);
    for y in 0..ch {
        for x in 0..cw {
            let r = region(x, y, cw, ch);
            sum[r] += v(x, y);
            n[r] += 1.0;
        }
    }
    std::array::from_fn(|r| sum[r] / n[r].max(1.0))
}

pub struct Atlas {
    pub cw: usize,
    pub ch: usize,
    pub glyphs: Vec<Glyph>,
}

impl Atlas {
    pub fn new(font_bytes: &[u8], px: f32, fill: &[char], lines: &[char]) -> Result<Self> {
        let font = Font::from_bytes(font_bytes, FontSettings { scale: px, ..Default::default() })
            .map_err(|e| anyhow!("cannot read font: {e}"))?;
        let cw = font.metrics('M', px).advance_width.round().max(1.0) as usize;
        let ch = (px * 1.25).round().max(1.0) as usize;
        let lm = font.horizontal_line_metrics(px).context("font has no horizontal metrics")?;
        // center the ascent..descent band in the cell
        let baseline = ((ch as f32 - (lm.ascent - lm.descent)) / 2.0 + lm.ascent).round() as i32;

        let mut glyphs: Vec<Glyph> = Vec::new();
        let mut push = |c: char, line: bool, cov: Vec<f32>| {
            // two characters that render the same add nothing but ties
            if !glyphs.iter().any(|g| g.line == line && g.cov == cov) {
                glyphs.push(Glyph { ch: c, line, cov, density: 0.0, shape: Vec::new(), regions: [0.0; REGIONS], link: 0.0 });
            }
        };
        push(' ', false, vec![0.0; cw * ch]);
        let all = fill.iter().map(|&c| (c, false)).chain(lines.iter().map(|&c| (c, true)));
        for (c, line) in all {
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
            push(c, line, cov);
        }

        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let max_d = glyphs.iter().filter(|g| !g.line).map(|g| mean(&g.cov)).fold(0.0, f32::max).max(1e-6);
        for g in &mut glyphs {
            let m = mean(&g.cov);
            g.density = m / max_d;
            let (mut rim, mut all) = (0.0f32, 0.0f32);
            for y in 0..ch {
                for x in 0..cw {
                    let v = g.cov[y * cw + x];
                    all += v;
                    if x * 5 < cw || x * 5 >= cw * 4 || y * 4 < ch || y * 4 >= ch * 3 {
                        rim += v;
                    }
                }
            }
            g.link = if all > 0.0 { rim / all } else { 0.0 };
            g.regions = region_means(|x, y| g.cov[y * cw + x], cw, ch).map(|r| r / max_d);
            let mut s: Vec<f32> = g.cov.iter().map(|v| v - m).collect();
            let norm = s.iter().map(|v| v * v).sum::<f32>().sqrt();
            let k = if norm > 1e-4 { 1.0 / norm } else { 0.0 };
            s.iter_mut().for_each(|v| *v *= k);
            g.shape = s;
        }
        Ok(Self { cw, ch, glyphs })
    }
}

/// Built-in fill sets, sparse to dense. Anything else is taken as a literal list.
pub fn fill_set(name: &str) -> Vec<char> {
    match name {
        // mi-shell's ramp: horizontal, calm marks that read as tone, not as text
        "ramp" => " .·:-=+*#%@".chars().collect(),
        // marks with their ink in different places, for the shape matcher. No letters (it would
        // read as text) and no [] {} | (tall and even, they win every flat area: `]]]]`)
        "shapes" => " .,'`-_:;~^\"=+*!/\\()<>vx#%&@".chars().collect(),
        "dense" => " .'`^\",:;~-_+<>i!lI?/\\|()1{}[]rcvunxzjftLCJUYXZO0Qoahkbdpqwm*#MW&8%B@$".chars().collect(),
        "blocks" => " ░▒▓█".chars().collect(),
        "dots" => " ⠁⠃⠇⡇⣇⣧⣷⣿".chars().collect(),
        custom => custom.chars().collect(),
    }
}

/// Line glyphs for outlines, matched by the direction and curve of the edge.
pub fn line_set(name: &str) -> Vec<char> {
    match name {
        "lines" => "-_|/\\()<>".chars().collect(),
        "rich" => "-_|/\\()<>^v~'`,.=[]".chars().collect(),
        "box" => "─│╭╮╰╯╱╲┼".chars().collect(),
        "none" => Vec::new(),
        custom => custom.chars().collect(),
    }
}
