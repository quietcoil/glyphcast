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

/// Prints the grid in the terminal the way mi-shell prints the wallpaper: outlines traced
/// first, then the fill in rings, with a red cursor on the drawing front. `t` is
/// order::schedule's output for this grid.
pub fn animate(grid: &Grid, t: &[f32], secs: f32, with_bg: bool) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut seq: Vec<usize> = (0..grid.cells.len()).collect();
    // outline phase first, then fill; each by its own clock
    seq.sort_by(|&a, &b| (!grid.cells[a].outline, t[a]).partial_cmp(&(!grid.cells[b].outline, t[b])).unwrap());
    let outline = grid.cells.iter().filter(|c| c.outline).count();
    let frames = (secs * 60.0).max(1.0) as usize;
    // the outline gets 40 % of the time, whatever its share of cells
    let out_frames = if outline > 0 { (frames * 2 / 5).max(1) } else { 0 };
    let fill_frames = (frames - out_frames).max(1);
    let fill = seq.len() - outline;

    let mut out = std::io::stdout().lock();
    let mut buf = String::from("\x1b[?25l\x1b[2J");
    let put = |buf: &mut String, i: usize, head: bool| {
        let c = &grid.cells[i];
        let (x, y) = (i % grid.cols, i / grid.cols);
        let _ = write!(buf, "\x1b[{};{}H", y + 1, x + 1);
        if with_bg {
            let [r, g, b] = c.bg;
            let _ = write!(buf, "\x1b[48;2;{r};{g};{b}m");
        }
        if head {
            buf.push_str("\x1b[38;2;215;25;33m█");
        } else {
            let [r, g, b] = c.fg;
            let _ = write!(buf, "\x1b[38;2;{r};{g};{b}m{}", c.ch);
        }
    };
    let (mut done, mut head) = (0usize, None);
    for f in 1..=out_frames + fill_frames {
        let upto = if f <= out_frames {
            outline * f / out_frames
        } else {
            outline + fill * (f - out_frames) / fill_frames
        };
        if let Some(h) = head.take() {
            put(&mut buf, h, false);
        }
        for &i in &seq[done..upto] {
            put(&mut buf, i, false);
        }
        if upto > done && upto < seq.len() {
            put(&mut buf, seq[upto - 1], true);
            head = Some(seq[upto - 1]);
        }
        done = upto;
        out.write_all(buf.as_bytes())?;
        out.flush()?;
        buf.clear();
        std::thread::sleep(std::time::Duration::from_millis(16));
    }
    if let Some(h) = head {
        put(&mut buf, h, false);
    }
    let _ = write!(buf, "\x1b[0m\x1b[{};1H\x1b[?25h", grid.rows + 1);
    out.write_all(buf.as_bytes())?;
    out.flush()
}
