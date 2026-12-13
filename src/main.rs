use anyhow::{bail, Context, Result};
use clap::Parser;
use glyphcast::{charset, convert, render, Atlas, ColorMode, Params};
use image::imageops::{self, FilterType};
use std::path::PathBuf;

/// Image to colored ASCII art. Characters are chosen by shape as well as brightness.
///
/// Output by extension: .png renders a wallpaper (--size), .txt is plain text, .ans is ANSI
/// color. Without -o it prints ANSI color to the terminal.
#[derive(Parser)]
#[command(version)]
struct Cli {
    input: PathBuf,
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Canvas size for .png output, WIDTHxHEIGHT
    #[arg(long, default_value = "1920x1080")]
    size: String,
    /// Columns for text/terminal output (default: terminal width)
    #[arg(long)]
    cols: Option<usize>,
    /// Font file (default: fc-match "JetBrainsMono Nerd Font:style=Bold", then "monospace")
    #[arg(long)]
    font: Option<PathBuf>,
    #[arg(long, default_value_t = 13.0)]
    font_size: f32,
    /// shapes, ascii, ramp, blocks, lines, or a literal list of characters
    #[arg(long, default_value = "shapes")]
    charset: String,
    #[arg(long, value_enum, default_value_t = ColorMode::Color)]
    color: ColorMode,
    /// Shape vs brightness weight; 0 = classic brightness ramp
    #[arg(long, default_value_t = 0.35)]
    structure: f32,
    /// Error diffusion between cells, 0..1
    #[arg(long, default_value_t = 0.7)]
    dither: f32,
    #[arg(long, default_value_t = 0.7)]
    gamma: f32,
    #[arg(long, default_value_t = 1.0)]
    saturation: f32,
    /// Fill each cell's background with its dimmed color, 0..1 (0 = black)
    #[arg(long, default_value_t = 0.0)]
    bg: f32,
}

fn main() -> Result<()> {
    let a = Cli::parse();
    let font_bytes = std::fs::read(match &a.font {
        Some(p) => p.clone(),
        None => find_font()?,
    })
    .context("cannot read the font")?;
    let atlas = Atlas::new(&font_bytes, a.font_size, &charset(&a.charset))?;
    let params = Params {
        structure: a.structure,
        dither: a.dither,
        gamma: a.gamma,
        color: a.color,
        saturation: a.saturation,
        bg: a.bg,
    };
    let img = image::open(&a.input).with_context(|| format!("cannot open {}", a.input.display()))?.to_rgb8();
    let (cw, ch) = (atlas.cw as u32, atlas.ch as u32);
    let ext = a.output.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str()).map(str::to_lowercase);

    if ext.as_deref() == Some("png") {
        let (w, h) = parse_size(&a.size)?;
        let (cols, rows) = (w / cw, h / ch);
        let (ox, oy) = ((w - cols * cw) / 2, (h - rows * ch) / 2);
        // cover the canvas like a wallpaper, then keep the part the grid spans
        let fitted = cover(&img, w, h);
        let area = imageops::crop_imm(&fitted, ox, oy, cols * cw, rows * ch).to_image();
        let grid = convert(&area, &atlas, cols as usize, rows as usize, &params);
        let out = a.output.unwrap();
        render::png(&grid, &atlas, w, h, (ox, oy)).save(&out)?;
        eprintln!("saved: {}", out.display());
        eprintln!("grid: --cell {cw}x{ch} --offset {ox},{oy}");
        return Ok(());
    }

    let cols = a
        .cols
        .or_else(|| terminal_size::terminal_size().map(|(w, _)| w.0 as usize))
        .unwrap_or(100)
        .max(1);
    let rows = ((cols as f32 * img.height() as f32 / img.width() as f32 * cw as f32 / ch as f32).round() as usize).max(1);
    let fitted = imageops::resize(&img, cols as u32 * cw, rows as u32 * ch, FilterType::Lanczos3);
    let grid = convert(&fitted, &atlas, cols, rows, &params);
    let with_bg = a.bg > 0.0;
    match (ext.as_deref(), &a.output) {
        (Some("txt"), Some(p)) => std::fs::write(p, render::text(&grid))?,
        (_, Some(p)) => std::fs::write(p, render::ansi(&grid, with_bg))?,
        (_, None) => print!("{}", render::ansi(&grid, with_bg)),
    }
    Ok(())
}

fn parse_size(s: &str) -> Result<(u32, u32)> {
    let (w, h) = s.split_once('x').context("--size must be WIDTHxHEIGHT")?;
    Ok((w.trim().parse()?, h.trim().parse()?))
}

/// Scale to cover `w` x `h` and crop the center (like CSS `object-fit: cover`).
fn cover(img: &image::RgbImage, w: u32, h: u32) -> image::RgbImage {
    let k = (w as f32 / img.width() as f32).max(h as f32 / img.height() as f32);
    let (sw, sh) = (((img.width() as f32 * k).ceil() as u32).max(w), ((img.height() as f32 * k).ceil() as u32).max(h));
    let scaled = imageops::resize(img, sw, sh, FilterType::Lanczos3);
    imageops::crop_imm(&scaled, (sw - w) / 2, (sh - h) / 2, w, h).to_image()
}

fn find_font() -> Result<PathBuf> {
    for pattern in ["JetBrainsMono Nerd Font:style=Bold", "monospace:style=Bold", "monospace"] {
        if let Ok(o) = std::process::Command::new("fc-match").args(["-f", "%{file}", pattern]).output() {
            let p = PathBuf::from(String::from_utf8_lossy(&o.stdout).trim());
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    bail!("no font found; pass one with --font")
}
