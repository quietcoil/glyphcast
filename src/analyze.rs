//! Image analysis shared by the renderer and the print order: tone and edges, per pixel and
//! per cell.

use image::RgbImage;
use rayon::prelude::*;

pub struct Field {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<[f32; 3]>,
    /// Brightness 0..1 after percentile stretch and gamma.
    pub tone: Vec<f32>,
    /// Edge strength 0..1 (gradient of the blurred tone, 1 = the 99th percentile).
    pub edge: Vec<f32>,
    /// The gradient itself (Sobel on the blurred tone), for edge directions.
    pub gx: Vec<f32>,
    pub gy: Vec<f32>,
}

/// Per cell: edge strength and the direction of the gradient across it.
pub struct CellEdges {
    pub mag: Vec<f32>,
    /// Gradient angle, radians (-pi/2..pi/2), from the structure tensor: the dominant
    /// direction in the cell, robust to noise and to the two signs of a line's sides.
    pub angle: Vec<f32>,
}

impl Field {
    /// `color_aware`: half of the brightness is the strongest channel, so saturated colors
    /// (a deep blue, which luminance barely counts) don't go dark.
    pub fn new(img: &RgbImage, gamma: f32, color_aware: bool, blur: f32) -> Self {
        let (w, h) = (img.width() as usize, img.height() as usize);
        let rgb: Vec<[f32; 3]> = img.pixels().map(|p| p.0.map(|c| c as f32 / 255.0)).collect();
        let mut tone: Vec<f32> = rgb
            .par_iter()
            .map(|&[r, g, b]| {
                let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                if color_aware { 0.5 * l + 0.5 * r.max(g).max(b) } else { l }
            })
            .collect();
        let (lo, hi) = (percentile(&tone, 0.02), percentile(&tone, 0.98));
        let span = (hi - lo).max(1e-6);
        tone.par_iter_mut().for_each(|v| *v = ((*v - lo) / span).clamp(0.0, 1.0).powf(gamma));

        let soft = gaussian(&tone, w, h, blur);
        let (gx, gy): (Vec<f32>, Vec<f32>) = (0..w * h)
            .into_par_iter()
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                    return (0.0, 0.0);
                }
                let p = |dx: isize, dy: isize| soft[(y as isize + dy) as usize * w + (x as isize + dx) as usize];
                let gx = p(1, -1) + 2.0 * p(1, 0) + p(1, 1) - p(-1, -1) - 2.0 * p(-1, 0) - p(-1, 1);
                let gy = p(-1, 1) + 2.0 * p(0, 1) + p(1, 1) - p(-1, -1) - 2.0 * p(0, -1) - p(1, -1);
                (gx, gy)
            })
            .unzip();
        let mut edge: Vec<f32> = gx.par_iter().zip(&gy).map(|(a, b)| (a * a + b * b).sqrt()).collect();
        let top = percentile(&edge, 0.99).max(1e-6);
        edge.par_iter_mut().for_each(|v| *v = (*v / top).min(1.0));
        Self { w, h, rgb, tone, edge, gx, gy }
    }

    /// Edge strength and direction of each `cw` x `ch` cell.
    pub fn cell_edges(&self, cols: usize, rows: usize, cw: usize, ch: usize) -> CellEdges {
        let (mag, angle) = (0..cols * rows)
            .into_par_iter()
            .map(|i| {
                let (cx, cy) = (i % cols, i / cols);
                let (mut m, mut jxx, mut jyy, mut jxy) = (0.0, 0.0, 0.0, 0.0);
                for y in 0..ch {
                    let row = (cy * ch + y) * self.w + cx * cw;
                    for k in row..row + cw {
                        let (a, b) = (self.gx[k], self.gy[k]);
                        m += self.edge[k];
                        jxx += a * a;
                        jyy += b * b;
                        jxy += a * b;
                    }
                }
                (m / (cw * ch) as f32, 0.5 * (2.0 * jxy).atan2(jxx - jyy))
            })
            .unzip();
        CellEdges { mag, angle }
    }

    /// Mean of `buf` over each `cw` x `ch` cell of a `cols` x `rows` grid at (0, 0).
    pub fn cell_mean(&self, buf: &[f32], cols: usize, rows: usize, cw: usize, ch: usize) -> Vec<f32> {
        (0..cols * rows)
            .into_par_iter()
            .map(|i| {
                let (cx, cy) = (i % cols, i / cols);
                let mut s = 0.0;
                for y in 0..ch {
                    let row = (cy * ch + y) * self.w + cx * cw;
                    s += buf[row..row + cw].iter().sum::<f32>();
                }
                s / (cw * ch) as f32
            })
            .collect()
    }
}

/// Approximate percentile from up to ~200k samples.
pub fn percentile(v: &[f32], q: f32) -> f32 {
    let step = (v.len() / 200_000).max(1);
    let mut s: Vec<f32> = v.iter().step_by(step).copied().collect();
    if s.is_empty() {
        return 0.0;
    }
    s.sort_by(f32::total_cmp);
    s[((s.len() - 1) as f32 * q) as usize]
}

/// Separable gaussian blur with clamped borders.
pub fn gaussian(src: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    if sigma <= 0.0 {
        return src.to_vec();
    }
    let r = (sigma * 3.0).ceil() as isize;
    let k: Vec<f32> = (-r..=r).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let ks: f32 = k.iter().sum();
    let k: Vec<f32> = k.iter().map(|v| v / ks).collect();
    let mut tmp = vec![0.0; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, out) in row.iter_mut().enumerate() {
            *out = (-r..=r)
                .map(|i| src[y * w + (x as isize + i).clamp(0, w as isize - 1) as usize] * k[(i + r) as usize])
                .sum();
        }
    });
    let mut out = vec![0.0; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for (x, o) in row.iter_mut().enumerate() {
            *o = (-r..=r)
                .map(|i| tmp[(y as isize + i).clamp(0, h as isize - 1) as usize * w + x] * k[(i + r) as usize])
                .sum();
        }
    });
    out
}
