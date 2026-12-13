<div align="center">

# glyphcast

**A Wayland wallpaper that turns into colored ASCII art and prints itself like a 3D printer.**

Outlines first, then the fill growing out from them, with a nozzle in your accent color.

![Rust](https://img.shields.io/badge/Rust-stable-dea584?style=flat-square&logo=rust&logoColor=black)
![Wayland](https://img.shields.io/badge/Wayland-wlr--layer--shell-FFBC00?style=flat-square&logo=wayland&logoColor=black)
![CPU](https://img.shields.io/badge/render-CPU_only-2a2a2a?style=flat-square)
![License](https://img.shields.io/badge/license-MIT-lightgrey?style=flat-square)

<img src="https://raw.githubusercontent.com/quietcoil/dotfiles/main/docs/ascii.gif" alt="a wallpaper printing itself as ASCII art, outlines first and then the fill" width="100%">

<sub><i>Wallpaper: <a href="https://www.pixiv.net/en/artworks/79989985">「エメラルドに沈み込んで」</a> by <a href="https://www.pixiv.net/en/users/6898512">三日</a>, all rights belong to the artist.</i></sub>

</div>

glyphcast is the wallpaper printer of [mi-shell](https://github.com/quietcoil/dotfiles), as a
program of its own. It runs as a small daemon on the background layer, draws at each
monitor's real resolution and goes idle once the print ends. Any compositor with
wlr-layer-shell can host it: Hyprland, Sway, niri, river, KDE.

## ✦ Features

| | |
|---|---|
| **Shape-aware ASCII** | on edges, each character is chosen by *where* its ink sits, not only how much, so it leans the way the form does. Elsewhere, compact marks that repeat as an even texture: no stripes, no letter soup |
| **Real outlines** | contours found like Canny on the character grid and drawn with line glyphs that follow their direction: `/ \ ( ) _ \|` |
| **The print** | toggling or changing the wallpaper prints it: a pen traces the outlines, the fill grows from them in rings, each cell flashes in the accent and cools down like phosphor |
| **Screen-like light** | a phosphor glow around the glyphs, the image itself blurred and dim underneath, a soft vignette |
| **Native resolution** | one scene per output, built at its real size and scale |
| **Cheap** | scenes are built off the main thread (the other mode is ready before you ask), each frame damages only what changed, nothing runs once the print ends |
| **Scriptable** | a tiny CLI over a unix socket: `toggle`, `set`, `accent`… Remembers the wallpaper and mode across restarts |

## ✦ Install

Needs Rust (stable) and a Wayland compositor with wlr-layer-shell.

```sh
cargo install --locked --git https://github.com/quietcoil/glyphcast
```

That puts `glyphcast` in `~/.cargo/bin` (run it again to update). From a clone:
`cargo build --release`. The default font is JetBrains Mono Nerd Font Bold if installed,
else your `monospace`.

## ✦ Usage

```sh
glyphcast daemon ~/Pictures/wall.jpg   # start it (prints itself from black)
glyphcast toggle                       # image ⇄ ASCII, printing the change
glyphcast set ~/Pictures/other.png     # new wallpaper, printed in the current mode
glyphcast ascii | normal | redraw | status
glyphcast accent '#d71921'             # nozzle color: follow your theme
```

Start it with your session and bind a key, for example in Sway:

```
exec glyphcast daemon ~/Pictures/wall.jpg
bindsym $mod+w exec glyphcast toggle
```

State lives in `$XDG_STATE_HOME/glyphcast/` (`state`, and `log` for errors). `set` with the
wallpaper already shown does nothing, so a shell can sync it as often as it likes.

Without the daemon:

```sh
glyphcast render wall.jpg ascii.png             # a still (e.g. for a lock screen)
glyphcast preview wall.jpg print.gif            # record the printing as a GIF
glyphcast render wall.jpg ascii.png --order order.png   # plus the print order map
```

## ✦ How it works

The image is cut into a grid of character cells, and every cell goes into one of two layers.

**1. Outlines.** Edges are found like Canny, on the cell grid: direction from the structure
tensor, thinned to one cell across, joined by hysteresis so strokes stay long and connected,
short ones dropped. Each outline cell gets the line glyph whose rasterized shape correlates
best with the edge running through it, so a diagonal draws `/`, a curve `(`, a horizon `_`.

**2. Fill.** Every other cell. A cell and each glyph are described by 6 numbers, the ink in a
2 × 3 split of the cell, and matched on them:

- **density** always counts;
- **where the ink sits** counts on real edges (the gradient at cell scale), as much as the
  cell has a shape there, so the edge of a form gets the glyph that leans its way;
- **off edges**, glyphs whose ink reaches the cell's borders are avoided: repeated, they join
  their neighbours into lines (`\\\\`, `))))`, `----`). Compact marks (`: + x %`) repeat as
  an even texture instead. Texture inside a cell (foliage, brush strokes) is *not* treated as
  shape: matched stroke by stroke it turns into a soup of odd glyphs.

Before matching, tones get local contrast (shapes read in flat or dark images), a black
point (dark areas rest) and a little grain (flat areas become a texture, not rows of one
glyph). Glyphs are rasterized from the real font at the real cell size, so matching happens
on what is actually drawn. Color is sampled under each glyph's strokes and keeps the image's
hue, letting dull areas go gray.

**The print order** comes from the same grid: a pen traces each outline, moving to the
nearest next one with as little turning as possible; then the fill grows outward from those
lines in rings, at an even pace. The plain image is printed the same way on a 3 px grid.

### Measured, not eyeballed

Changes to the algorithm are scored on 12 varied images (anime, painting, photos, abstract,
3D, a synthetic test chart): SSIM against the original at viewing distance and at the scale
of one character, the share of the image's light that survives, and how much the two most
used glyphs dominate (a sign of monotony or glyph soup).

| fill | SSIM, viewing distance | SSIM, one character | light kept |
|---|---|---|---|
| by brightness only | 0.897 | 0.704 | 43 % |
| **by shape, gated by edges** (current) | **0.912** | **0.732** | **57 %** |

Better or equal on every image of the set, at the same speed (≈ 0.75 s for a 1080p scene).

## ✦ Options

Style (for `daemon`, `render` and `preview`):

| option | default | |
|---|---|---|
| `--fill` | `shapes` | `shapes`, `ramp`, `dense`, `blocks`, `dots`, or literal characters |
| `--shape` | `1` | how much the shape of an edge steers its glyph; `0` = brightness only |
| `--grain` | `0.12` | tone jitter per cell: flat areas become a texture, not rows of one glyph |
| `--lines` | `lines` | `lines`, `rich`, `box`, `none`, or literal characters |
| `--color` | `color` | `color`, `raw`, `mono`, `red` (grays, red only where the image is red) |
| `--outline` | `0.12` | share of cells that may be outline; `0` = fill only |
| `--detail` | `0.8` | local contrast, so shapes read in flat or dark images |
| `--black` | `0.12` | tones below this stay empty: figure and ground separate |
| `--glow` | `0.45` | phosphor bloom around the glyphs |
| `--ghost` | `0.3` | the image, blurred and dim, under the glyphs |
| `--vignette` | `0.35` | darker corners, so the eye goes to the center |
| `--dither` | `0` | error diffusion between fill cells |
| `--gamma`, `--saturation`, `--bg` | `0.7`, `1`, `0` | |
| `--font`, `--font-size` | JetBrains Mono Nerd Font Bold, `11` | |

`daemon` also takes `--mode`, `--accent`, `--draw-ms` (4000), `--afterglow-ms` (450) and
`--no-intro`. `glyphcast <command> --help` lists everything.

## ✦ License

[MIT](LICENSE)

<div align="center"><sub>made by <a href="https://github.com/quietcoil">quietcoil</a></sub></div>
