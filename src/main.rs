use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand};
use glyphcast::daemon::{self, parse_color};
use glyphcast::scene::{cover, Mode, Printer, Scene, Style};
use glyphcast::{fill_set, ipc, line_set, order, ColorMode, Params};
use image::imageops;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// ASCII-art wallpaper for Wayland that prints itself like a 3D printer: outlines first,
/// then the fill, with a red nozzle on the drawing front.
///
/// Start the wallpaper with `glyphcast daemon`, then drive it with `set`, `toggle`,
/// `ascii`, `normal`.
#[derive(Parser)]
#[command(version)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the wallpaper (one background layer per output)
    Daemon(DaemonArgs),
    /// Print a new wallpaper in the current mode
    Set { image: PathBuf },
    /// Switch between the image and its ASCII version, printing it
    Toggle,
    /// Switch to the ASCII version
    Ascii,
    /// Switch to the plain image
    Normal,
    /// Print the current wallpaper again
    Redraw,
    /// Color of the nozzle, #rrggbb
    Accent { color: String },
    /// Mode and wallpaper of the running daemon
    Status,
    /// Render the ASCII version to a PNG (and its print order, for other printers)
    Render(RenderArgs),
    /// Print order map of the plain image, for other printers
    Order(OrderArgs),
    /// Record the printing as a GIF (or a folder of PNG frames)
    Preview(PreviewArgs),
}

#[derive(Args)]
struct StyleArgs {
    /// Font file (default: fc-match "JetBrainsMono Nerd Font:style=Bold", then "monospace")
    #[arg(long)]
    font: Option<PathBuf>,
    /// Font size in px: smaller is more detail, larger reads more as characters
    #[arg(long, default_value_t = 11.0)]
    font_size: f32,
    /// Fill characters: shapes, ramp, dense, blocks, dots, or a literal list
    #[arg(long, default_value = "shapes")]
    fill: String,
    /// Outline characters: lines, rich, box, none, or a literal list
    #[arg(long, default_value = "lines")]
    lines: String,
    #[arg(long, value_enum, default_value_t = ColorMode::Color)]
    color: ColorMode,
    /// Fraction of cells that may be outline in the ASCII version; 0 = fill only
    #[arg(long, default_value_t = 0.12)]
    outline: f32,
    /// Error diffusion between fill cells, 0..1 (0: clean bands of tone)
    #[arg(long, default_value_t = 0.0)]
    dither: f32,
    /// Local contrast, so shapes read in flat or dark images; 0 = off
    #[arg(long, default_value_t = 1.4)]
    detail: f32,
    /// Tones below this are left empty, 0..1
    #[arg(long, default_value_t = 0.17)]
    black: f32,
    #[arg(long, default_value_t = 0.7)]
    gamma: f32,
    /// How much the shape inside each cell steers the glyph (0 = brightness only)
    #[arg(long, default_value_t = 1.0)]
    shape: f32,
    /// Tone jitter per cell: flat areas become a texture, not rows of one glyph
    #[arg(long, default_value_t = 0.06)]
    grain: f32,
    /// Color saturation (glyphs are thin, their color needs a push to read as the image's)
    #[arg(long, default_value_t = 1.4)]
    saturation: f32,
    /// Fill each cell's background with its dimmed color, 0..1 (0 = black)
    #[arg(long, default_value_t = 0.0)]
    bg: f32,
    /// Phosphor glow around the glyphs, 0 = none
    #[arg(long, default_value_t = 0.45)]
    glow: f32,
    /// The image, blurred and dim, under the glyphs; 0 = pure black
    #[arg(long, default_value_t = 0.3)]
    ghost: f32,
    /// Darker corners, so the eye goes to the center; 0 = none
    #[arg(long, default_value_t = 0.35)]
    vignette: f32,
}

impl StyleArgs {
    fn style(&self) -> Result<Style> {
        let font = std::fs::read(match &self.font {
            Some(p) => p.clone(),
            None => find_font()?,
        })
        .context("cannot read the font")?;
        Ok(Style {
            params: Params {
                outline: self.outline,
                dither: self.dither,
                detail: self.detail,
                black: self.black,
                gamma: self.gamma,
                shape: self.shape,
                grain: self.grain,
                color: self.color,
                saturation: self.saturation,
                bg: self.bg,
                ..Params::default()
            },
            font,
            font_size: self.font_size,
            fill: fill_set(&self.fill),
            lines: line_set(&self.lines),
            line_cell: 3.0,
            line_amount: 0.14,
            glow: self.glow,
            ghost: self.ghost,
            vignette: self.vignette,
        })
    }
}

#[derive(Args)]
struct DaemonArgs {
    /// Wallpaper (default: the last one)
    image: Option<PathBuf>,
    /// Mode to start in (default: the last one)
    #[arg(long, value_enum)]
    mode: Option<Mode>,
    /// Nozzle color
    #[arg(long, default_value = "#d71921")]
    accent: String,
    /// How long a print takes, in milliseconds (outline + fill)
    #[arg(long, default_value_t = 4000)]
    draw_ms: u64,
    /// How long each printed cell glows in the accent before settling, in milliseconds
    #[arg(long, default_value_t = 450)]
    afterglow_ms: u64,
    /// Show the wallpaper at once at startup instead of printing it
    #[arg(long)]
    no_intro: bool,
    #[command(flatten)]
    style: StyleArgs,
}

#[derive(Args)]
struct RenderArgs {
    image: PathBuf,
    output: PathBuf,
    /// Also write the print order map of this exact grid
    #[arg(long)]
    order: Option<PathBuf>,
    /// Also write the characters as plain text, one line per row
    #[arg(long)]
    txt: Option<PathBuf>,
    #[arg(long, default_value = "1920x1080")]
    size: String,
    #[command(flatten)]
    style: StyleArgs,
}

#[derive(Args)]
struct OrderArgs {
    image: PathBuf,
    output: PathBuf,
    /// Cell size in px: N or WxH
    #[arg(long, default_value = "3")]
    cell: String,
    #[arg(long, default_value = "1920x1080")]
    size: String,
    /// Fraction of cells that are outline
    #[arg(long, default_value_t = 0.14)]
    amount: f32,
}

#[derive(Args)]
struct PreviewArgs {
    image: PathBuf,
    /// .gif, or a folder for PNG frames
    output: PathBuf,
    /// What is printed
    #[arg(long, value_enum, default_value_t = Mode::Ascii)]
    to: Mode,
    #[arg(long, default_value = "960x540")]
    size: String,
    #[arg(long, default_value_t = 4.0)]
    secs: f32,
    #[arg(long, default_value_t = 20)]
    fps: u32,
    #[command(flatten)]
    style: StyleArgs,
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Daemon(a) => daemon::run(daemon::Options {
            style: a.style.style()?,
            wallpaper: a.image.map(|p| std::fs::canonicalize(&p).unwrap_or(p)),
            mode: a.mode,
            accent: parse_color(&a.accent)?,
            draw: Duration::from_millis(a.draw_ms),
            afterglow: Duration::from_millis(a.afterglow_ms),
            intro: !a.no_intro,
        }),
        Cmd::Set { image } => {
            let p = std::fs::canonicalize(&image).with_context(|| format!("not found: {}", image.display()))?;
            client(&format!("set {}", p.display()))
        }
        Cmd::Toggle => client("toggle"),
        Cmd::Ascii => client("ascii"),
        Cmd::Normal => client("normal"),
        Cmd::Redraw => client("redraw"),
        Cmd::Accent { color } => client(&format!("accent {color}")),
        Cmd::Status => client("status"),
        Cmd::Render(a) => render_cmd(a),
        Cmd::Order(a) => order_cmd(a),
        Cmd::Preview(a) => preview_cmd(a),
    }
}

fn client(cmd: &str) -> Result<()> {
    println!("{}", ipc::send(cmd)?);
    Ok(())
}

fn render_cmd(a: RenderArgs) -> Result<()> {
    let (w, h) = pair(&a.size, 'x')?;
    let img = open(&a.image)?;
    let scene = Scene::build(&img, Mode::Ascii, w, h, 1.0, &a.style.style()?)?;
    to_image(&scene.pixels, w, h).save(&a.output)?;
    eprintln!("saved: {}", a.output.display());
    if let Some(op) = a.order {
        order_png(&scene).save(&op)?;
        eprintln!("order: {}  ({} outline cells)", op.display(), scene.n_outline);
    }
    if let Some(tp) = a.txt {
        std::fs::write(&tp, &scene.text)?;
        eprintln!("text: {}", tp.display());
    }
    eprintln!("grid: --cell {}x{} --offset {},{}", scene.cell.0, scene.cell.1, scene.offset.0, scene.offset.1);
    Ok(())
}

/// The order map in the format mi-shell's print.frag reads, rebuilt from the scene.
fn order_png(s: &Scene) -> image::RgbaImage {
    let n = s.seq.len();
    let rows = n as u32 / s.cols;
    let (mut t, mut mask) = (vec![0.0f32; n], vec![false; n]);
    let nf = (n - s.n_outline).max(2) - 1;
    for (k, &c) in s.seq.iter().enumerate() {
        let c = c as usize;
        if k < s.n_outline {
            mask[c] = true;
            t[c] = k as f32 / (s.n_outline.max(2) - 1) as f32;
        } else {
            t[c] = (k - s.n_outline) as f32 / nf as f32;
        }
    }
    order::to_png(&t, &mask, s.cols as usize, rows as usize, s.cell, (s.w, s.h), s.offset)
}

fn order_cmd(a: OrderArgs) -> Result<()> {
    let (w, h) = pair(&a.size, 'x')?;
    let (gw, gh) = if a.cell.contains('x') {
        pair(&a.cell, 'x')?
    } else {
        let n = a.cell.parse()?;
        (n, n)
    };
    let (cols, rows) = (w / gw, h / gh);
    let area = imageops::crop_imm(&cover(&open(&a.image)?, w, h), 0, 0, cols * gw, rows * gh).to_image();
    let f = glyphcast::analyze::Field::new(&area, 1.0, false, 1.5);
    let edges = f.cell_edges(cols as usize, rows as usize, gw as usize, gh as usize);
    let mask = order::outline_mask(&edges, cols as usize, rows as usize, a.amount, 6);
    let t = order::schedule(&mask, cols as usize, rows as usize);
    order::to_png(&t, &mask, cols as usize, rows as usize, (gw, gh), (w, h), (0, 0)).save(&a.output)?;
    eprintln!("saved: {}  ({} outline cells, grid {cols}x{rows})", a.output.display(), mask.iter().filter(|&&m| m).count());
    Ok(())
}

/// Prints `to` over the other mode, like a Super+W in mi-shell, and records it.
fn preview_cmd(a: PreviewArgs) -> Result<()> {
    let (w, h) = pair(&a.size, 'x')?;
    let style = a.style.style()?;
    let img = open(&a.image)?;
    let from = Scene::build(&img, a.to.other(), w, h, 1.0, &style)?;
    let to = Arc::new(Scene::build(&img, a.to, w, h, 1.0, &style)?);
    let mut canvas = from.pixels.clone();
    let afterglow = 0.45 / a.secs;
    let mut printer = Printer::new(to, 0xd71921, afterglow);
    let frames = (a.secs * (1.0 + afterglow) * a.fps as f32).ceil() as usize;
    let gif = a.output.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif"));
    let mut enc = if gif {
        let f = std::fs::File::create(&a.output)?;
        let mut e = image::codecs::gif::GifEncoder::new_with_speed(f, 20);
        e.set_repeat(image::codecs::gif::Repeat::Infinite)?;
        Some(e)
    } else {
        std::fs::create_dir_all(&a.output)?;
        None
    };
    // a still moment before and after, so the loop reads
    let hold = a.fps as usize / 2;
    for f in 0..frames + 2 * hold + 1 {
        let p = (f.saturating_sub(hold)) as f32 / frames as f32 * (1.0 + afterglow);
        printer.step(&mut canvas, p.min(1.0 + afterglow));
        let rgba = image::DynamicImage::ImageRgb8(to_image(&canvas, w, h)).to_rgba8();
        match &mut enc {
            Some(e) => {
                let delay = image::Delay::from_saturating_duration(Duration::from_millis(1000 / a.fps as u64));
                e.encode_frame(image::Frame::from_parts(rgba, 0, 0, delay))?;
            }
            None => rgba.save(a.output.join(format!("{f:04}.png")))?,
        }
    }
    eprintln!("saved: {}", a.output.display());
    Ok(())
}

fn to_image(px: &[u32], w: u32, h: u32) -> image::RgbImage {
    image::RgbImage::from_fn(w, h, |x, y| {
        let [_, r, g, b] = px[(y * w + x) as usize].to_be_bytes();
        image::Rgb([r, g, b])
    })
}

fn open(p: &PathBuf) -> Result<image::RgbImage> {
    Ok(image::open(p).with_context(|| format!("cannot open {}", p.display()))?.to_rgb8())
}

fn pair(s: &str, sep: char) -> Result<(u32, u32)> {
    let (a, b) = s.split_once(sep).with_context(|| format!("expected two numbers separated by '{sep}': {s}"))?;
    Ok((a.trim().parse()?, b.trim().parse()?))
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
