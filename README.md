# glyphcast

Images to colored ASCII art, drawn the way a 3D printer prints: **outlines first, then the
fill**. Built for [mi-shell](https://github.com/quietcoil/dotfiles)'s ASCII wallpaper, usable
anywhere: PNG wallpaper, terminal, plain text.

## Two layers

| | how a cell is chosen | glyphs |
|---|---|---|
| **outline** | the strongest edges of the image, in connected lines; each cell gets the glyph whose shape best correlates with the edge running through it | `- _ \| / \ ( ) < >` |
| **fill** | every other cell, by tone, with light error diffusion so gradients keep their brightness | ` .·:-=+*#%@` |

Glyphs are rasterized from the real font at the cell size, so matching happens on what is
actually drawn. Color is sampled under each glyph's strokes, not the whole cell. The `color`
mode keeps the hue and lets dull areas go gray.

## Print order

The same grid gives the order the art is "printed" in. A pen traces each outline, following
the line and moving to the nearest next one. Then the fill grows outward from those lines in
rings, at a constant pace. The map is a PNG that mi-shell's print shader reads directly:
R,G is the 16-bit time within its phase, B is 255 on outline cells.

## Usage

```sh
glyphcast photo.jpg                          # terminal, ANSI truecolor
glyphcast photo.jpg --animate                # ...printed live, with a red cursor
glyphcast photo.jpg -o wall.png --order wall-order.png   # wallpaper + its print order
glyphcast photo.jpg -o art.txt --cols 120    # plain text
glyphcast order photo.jpg lines.png --cell 3 # print order of the plain image
```

| option | default | |
|---|---|---|
| `--fill` | `ramp` | `ramp`, `dense`, `blocks`, `dots`, or literal characters |
| `--lines` | `lines` | `lines`, `rich`, `box`, `none`, or literal characters |
| `--color` | `color` | `color`, `raw`, `mono`, `red` (grays, red only where the image is red) |
| `--outline` | `0.12` | fraction of cells that may be outline; `0` = fill only |
| `--dither` | `0.35` | error diffusion between fill cells |
| `--gamma`, `--saturation` | `0.7`, `1` | |
| `--bg` | `0` | fill each cell's background with its dimmed color |
| `--size`, `--font`, `--font-size` | `1920x1080`, JetBrainsMono Nerd Font Bold, `13` | |

## Build

```sh
cargo build --release   # target/release/glyphcast
```
