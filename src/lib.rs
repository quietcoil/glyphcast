//! glyphcast: an ASCII-art wallpaper for Wayland that prints itself like a 3D printer:
//! outlines first, then the fill.

pub mod analyze;
pub mod atlas;
pub mod convert;
pub mod daemon;
pub mod ipc;
pub mod order;
pub mod render;
pub mod scene;

pub use atlas::{fill_set, line_set, Atlas};
pub use convert::{convert, Cell, ColorMode, Grid, Params};
