# glyphcast

A wallpaper for Wayland that turns into colored ASCII art and **prints itself like a 3D
printer**: the outlines are traced first, then the fill grows outward from them, with a red
nozzle on the drawing front. It's the wallpaper printer of
[mi-shell](https://github.com/quietcoil/dotfiles), as a standalone program.

```sh
glyphcast daemon ~/Pictures/wall.jpg   # start it (wlr-layer-shell: Hyprland, Sway, niri, KDE…)
glyphcast toggle                       # image ⇄ ASCII, printing the change
glyphcast set ~/Pictures/other.png     # new wallpaper, printed in the current mode
glyphcast ascii | normal | redraw | status
glyphcast accent '#d71921'             # nozzle color (e.g. follow your theme)
```

It remembers the last wallpaper and mode (`$XDG_STATE_HOME/glyphcast/state`) and logs errors
next to it (`log`). `set` with the wallpaper already shown does nothing, so a shell can sync it
freely.

## The ASCII art

Two layers, like the print:

| | how a cell is chosen | glyphs |
|---|---|---|
| **outline** | the image's contours, found like Canny on the cell grid: edge direction from the structure tensor, thinned to one cell, joined by hysteresis into long strokes. Each cell gets the glyph whose shape best correlates with the edge running through it | `- _ \| / \ ( ) < >` |
| **fill** | every other cell, by shape: the cell and each glyph are 6 numbers, the ink in each of a 2x3 split of the cell. Density always counts; where the ink sits counts as much as the cell really has a shape, so the edge of a form gets the glyph that leans its way and a flat area gets an even glyph, not stripes of `=`. Tones come after local contrast (so shapes read in flat or dark images) and a black point (so dark areas rest) | `:;~^=+*!/\()<>vx#%&@` |

Glyphs are rasterized from the real font at the cell size, so matching happens on what is
actually drawn. Color is sampled under each glyph's strokes. The `color` mode keeps the hue
and lets dull areas go gray. Then it is lit like a screen: a phosphor glow around the glyphs,
and the image itself, blurred and dim, underneath.

## The print

The same grid that chooses the glyphs gives the order they appear in. A pen traces each
outline, following the line and moving to the nearest next one. Then the fill grows from
those lines in rings, at a constant pace. The plain image is printed the same way, on a
grid of 3 px cells. Every printed cell lights up in the accent color and cools down to its
own, like phosphor; the pen tracing the outlines leaves a short solid cursor. At login the
wallpaper prints itself from black.

- **Native resolution.** Each output gets its own scene, built at its real pixel size and scale.
- **Built off the main thread.** The other mode is prepared in the background, so switching back is instant.
- **Cheap to animate.** Each frame copies only the cells just printed plus the nozzle, and damages only that area. The CPU and GPU stay idle once the print ends.

## Other commands

```sh
glyphcast preview wall.jpg print.gif      # record the printing (or a folder of PNG frames)
glyphcast render wall.jpg ascii.png --order order.png   # still image + order map
glyphcast order wall.jpg lines.png --cell 3             # order map of the plain image
```

Style options (for `daemon`, `render` and `preview`):

| option | default | |
|---|---|---|
| `--fill` | `shapes` | `shapes`, `ramp`, `dense`, `blocks`, `dots`, or literal characters |
| `--shape` | `1` | how much the shape inside a cell steers its glyph; `0` = brightness only |
| `--grain` | `0.12` | tone jitter per cell: flat areas become a texture, not rows of one glyph |
| `--lines` | `lines` | `lines`, `rich`, `box`, `none`, or literal characters |
| `--color` | `color` | `color`, `raw`, `mono`, `red` (grays, red only where the image is red) |
| `--outline` | `0.12` | share of cells that may be outline; `0` = fill only |
| `--detail` | `0.8` | local contrast, so shapes read in flat or dark images |
| `--black` | `0.12` | tones below this stay empty: figure and ground separate |
| `--glow` | `0.45` | phosphor bloom around the glyphs |
| `--ghost` | `0.3` | the image, blurred and dim, under the glyphs |
| `--dither` | `0` | error diffusion between fill cells (`0`: clean bands of tone) |
| `--gamma`, `--saturation`, `--bg` | `0.7`, `1`, `0` | |
| `--vignette` | `0.35` | darker corners, so the eye goes to the center |
| `--font`, `--font-size` | JetBrainsMono Nerd Font Bold, `11` | |

`daemon` also takes `--mode`, `--accent`, `--draw-ms` (4000), `--afterglow-ms` (450) and `--no-intro`.

## Build

```sh
cargo build --release   # target/release/glyphcast
```
