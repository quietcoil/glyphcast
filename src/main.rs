use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use glyphcast::analyze::Field;
use glyphcast::{convert, fill_set, line_set, order, render, Atlas, ColorMode, Params};
use image::imageops::{self, FilterType};
use std::path::PathBuf;

/// Image to colored ASCII art, in two layers like a print: line glyphs that follow the
/// image's contours, and a tone fill around them.
///
/// Output by extension: .png renders a wallpaper (--size), .txt is plain text, .ans is ANSI
/// color. Without -o it prints to the terminal (--animate to watch it being printed).
#[derive(Parser)]
#[command(version, args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    #[command(flatten)]
    render: RenderArgs,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print order map for a plain (non-ASCII) image, on a grid of small cells
    Order(OrderArgs),
}

#[derive(Args)]
struct RenderArgs {
    #[arg(required = true)]
    input: Option<PathBuf>,
    #[arg(short, long)]
    output: Option<PathBuf>,
    /// Also write the print order map (mi-shell) of this exact grid; .png output only
    #[arg(long)]
    order: Option<PathBuf>,
    /// Canvas size for .png output, WIDTHxHEIGHT
    #[arg(long, default_value = "1920x1080")]
    size: String,
    /// Columns for text/terminal output (default: terminal width)
    #[arg(long)]
    cols: Option<usize>,
    /// In the terminal, print it like mi-shell does: outlines, then fill (seconds)
    #[arg(long, num_args = 0..=1, default_missing_value = "3")]
    animate: Option<f32>,
    /// Font file (default: fc-match "JetBrainsMono Nerd Font:style=Bold", then "monospace")
    #[arg(long)]
    font: Option<PathBuf>,
    #[arg(long, default_value_t = 13.0)]
    font_size: f32,
    /// Fill characters: ramp, dense, blocks, dots, or a literal list
    #[arg(long, default_value = "ramp")]
    fill: String,
    /// Outline characters: lines, rich, box, none, or a literal list
    #[arg(long, default_value = "lines")]
    lines: String,
    #[arg(long, value_enum, default_value_t = ColorMode::Color)]
    color: ColorMode,
    /// Fraction of cells that may be outline; 0 = no outline layer
    #[arg(long, default_value_t = 0.12)]
    outline: f32,
    /// Error diffusion between fill cells, 0..1
    #[arg(long, default_value_t = 0.35)]
    dither: f32,
    #[arg(long, default_value_t = 0.7)]
    gamma: f32,
    #[arg(long, default_value_t = 1.0)]
    saturation: f32,
    /// Fill each cell's background with its dimmed color, 0..1 (0 = black)
    #[arg(long, default_value_t = 0.0)]
    bg: f32,
}

#[derive(Args)]
struct OrderArgs {
    input: PathBuf,
    output: PathBuf,
    /// Cell size in px: N or WxH
    #[arg(long, default_value = "3")]
    cell: String,
    /// Grid offset in px: X,Y
    #[arg(long, default_value = "0,0")]
    offset: String,
    #[arg(long, default_value = "1920x1080")]
    size: String,
    /// Fraction of cells that are outline
    #[arg(long, default_value_t = 0.14)]
    amount: f32,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Some(Cmd::Order(a)) => order_cmd(a),
        None => render_cmd(cli.render),
    }
}

fn render_cmd(a: RenderArgs) -> Result<()> {
    let input = a.input.unwrap();
    let font_bytes = std::fs::read(match &a.font {
        Some(p) => p.clone(),
        None => find_font()?,
    })
    .context("cannot read the font")?;
    let atlas = Atlas::new(&font_bytes, a.font_size, &fill_set(&a.fill), &line_set(&a.lines))?;
    let params = Params {
        outline: a.outline,
        dither: a.dither,
        gamma: a.gamma,
        color: a.color,
        saturation: a.saturation,
        bg: a.bg,
        ..Params::default()
    };
    let img = image::open(&input).with_context(|| format!("cannot open {}", input.display()))?.to_rgb8();
    let (cw, ch) = (atlas.cw as u32, atlas.ch as u32);
    let ext = a.output.as_ref().and_then(|p| p.extension()).and_then(|e| e.to_str()).map(str::to_lowercase);

    if ext.as_deref() == Some("png") {
        let (w, h) = pair(&a.size, 'x')?;
        let (cols, rows) = (w / cw, h / ch);
        let (ox, oy) = ((w - cols * cw) / 2, (h - rows * ch) / 2);
        // cover the canvas like a wallpaper, then keep the part the grid spans
        let area = imageops::crop_imm(&cover(&img, w, h), ox, oy, cols * cw, rows * ch).to_image();
        let grid = convert(&area, &atlas, cols as usize, rows as usize, &params);
        let out = a.output.unwrap();
        render::png(&grid, &atlas, w, h, (ox, oy)).save(&out)?;
        eprintln!("saved: {}", out.display());
        if let Some(op) = a.order {
            let mask = grid.outline_mask();
            let t = order::schedule(&mask, grid.cols, grid.rows);
            order::to_png(&t, &mask, grid.cols, grid.rows, (cw, ch), (w, h), (ox, oy)).save(&op)?;
            eprintln!("order: {}  ({} outline cells)", op.display(), mask.iter().filter(|&&m| m).count());
        }
        eprintln!("grid: --cell {cw}x{ch} --offset {ox},{oy}");
        return Ok(());
    }
    if a.order.is_some() {
        bail!("--order needs a .png output");
    }

    let term = terminal_size::terminal_size().map(|(w, h)| (w.0 as usize, h.0 as usize));
    let aspect = img.height() as f32 / img.width() as f32 * cw as f32 / ch as f32;
    let mut cols = a.cols.or(term.map(|t| t.0)).unwrap_or(100).max(1);
    // the animation draws in place: it has to fit the screen
    if let (Some(_), Some((_, th))) = (a.animate, term) {
        cols = cols.min(((th.saturating_sub(1)) as f32 / aspect) as usize).max(1);
    }
    let rows = ((cols as f32 * aspect).round() as usize).max(1);
    let fitted = imageops::resize(&img, cols as u32 * cw, rows as u32 * ch, FilterType::Lanczos3);
    let grid = convert(&fitted, &atlas, cols, rows, &params);
    let with_bg = a.bg > 0.0;
    match (ext.as_deref(), &a.output) {
        (Some("txt"), Some(p)) => std::fs::write(p, render::text(&grid))?,
        (_, Some(p)) => std::fs::write(p, render::ansi(&grid, with_bg))?,
        (_, None) => match a.animate {
            Some(secs) => {
                let t = order::schedule(&grid.outline_mask(), cols, rows);
                render::animate(&grid, &t, secs, with_bg)?
            }
            None => print!("{}", render::ansi(&grid, with_bg)),
        },
    }
    Ok(())
}

/// The order map of the plain image (mi-shell's normal mode), same format as the ASCII one.
fn order_cmd(a: OrderArgs) -> Result<()> {
    let (w, h) = pair(&a.size, 'x')?;
    let (gw, gh) = if a.cell.contains('x') { pair(&a.cell, 'x')? } else { let n = a.cell.parse()?; (n, n) };
    let (ox, oy) = pair(&a.offset, ',')?;
    let (cols, rows) = ((w - ox) / gw, (h - oy) / gh);
    let img = image::open(&a.input).with_context(|| format!("cannot open {}", a.input.display()))?.to_rgb8();
    let area = imageops::crop_imm(&cover(&img, w, h), ox, oy, cols * gw, rows * gh).to_image();
    let f = Field::new(&area, 1.0, false, 1.5);
    let edge = f.cell_mean(&f.edge, cols as usize, rows as usize, gw as usize, gh as usize);
    let mask = order::outline_mask(&edge, cols as usize, rows as usize, a.amount, 6);
    let t = order::schedule(&mask, cols as usize, rows as usize);
    order::to_png(&t, &mask, cols as usize, rows as usize, (gw, gh), (w, h), (ox, oy)).save(&a.output)?;
    eprintln!("saved: {}  ({} outline cells, grid {cols}x{rows})", a.output.display(), mask.iter().filter(|&&m| m).count());
    Ok(())
}

fn pair(s: &str, sep: char) -> Result<(u32, u32)> {
    let (a, b) = s.split_once(sep).with_context(|| format!("expected two numbers separated by '{sep}': {s}"))?;
    Ok((a.trim().parse()?, b.trim().parse()?))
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
