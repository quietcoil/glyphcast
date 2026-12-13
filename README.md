# glyphcast

Images to colored ASCII art. A brightness ramp (` .:-=+*#%@`) only follows tone. glyphcast
also compares the **shape** of each cell with every glyph of the font, so the art follows
the image's edges: `/` on diagonals, `|` and `_` on borders, `(` on curves.

## How it works

1. **Atlas.** Every character of the set is rasterized with the real font at the cell size.
   Each glyph gets its ink density and its normalized shape.
2. **Matching.** Each cell costs `(tone - density)² + w · (1 - correlation(cell, glyph))`.
   `w` grows with the cell's local contrast. Flat areas are chosen by density, edges by shape.
3. **Dithering.** The tone error of each choice is diffused to the neighbors
   (Floyd–Steinberg, serpentine), so gradients keep their brightness.
4. **Color.** The color is sampled under the glyph's strokes, not the whole cell, then
   styled. `color` keeps the hue and grays dull areas. The other modes are `raw`, `mono` and `red`.

## Usage

```sh
glyphcast photo.jpg                              # ANSI truecolor in the terminal
glyphcast photo.jpg -o wall.png --size 1920x1080 # wallpaper
glyphcast photo.jpg -o art.txt --cols 120        # plain text
glyphcast photo.jpg --structure 0                # classic ramp, for comparison
```

Main options: `--charset shapes|ascii|ramp|blocks|lines|"<chars>"` (default `shapes`: symbols only, since letters read as words), `--color color|raw|mono|red`,
`--structure`, `--dither`, `--gamma`, `--saturation`, `--bg` (dimmed cell backgrounds),
`--font`, `--font-size`.

## Build

```sh
cargo build --release   # target/release/glyphcast
```
