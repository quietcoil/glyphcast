# glyphcast

Rust CLI + Wayland wallpaper daemon: image → colored ASCII that matches glyph **shapes**, not just
brightness, drawn with a "printer" animation. It's the wallpaper engine of mi-shell
(github.com/quietcoil/dotfiles). Public repo, MIT. The README is the user doc.

## Ground rules
- **Public repo:** no usernames, home paths, hostnames or personal details. English everywhere.
- Commit messages: short summary of the visible change (see `git log`).
- Keep the README's Usage/Options sections in sync with the clap CLI.

## Layout (`src/`)
`main.rs` (clap CLI) · `lib.rs` · `analyze.rs` (image analysis) · `atlas.rs` (glyph atlas,
fontdue) · `convert.rs` (shape matching) · `render.rs` · `order.rs` (print order) · `scene.rs` ·
`daemon.rs` (Wayland layer surface via smithay-client-toolkit) · `ipc.rs` (daemon commands).

## Build and check
```sh
cargo build --release          # release profile: thin LTO, 1 codegen unit
cargo clippy --all-targets
cargo fmt --check
./target/release/glyphcast render in.jpg out.png [--txt art.txt] [--order order.png]
./target/release/glyphcast preview in.jpg out.gif
```
- No unit tests yet. Verify visual changes with `render` on several images and **look at the PNGs**
  (Read them). The output is tuned on a set of real images, so check that a change doesn't regress
  the others.
- Don't start or kill the running wallpaper daemon without asking: it's the user's live desktop.
  `glyphcast status` is safe.
