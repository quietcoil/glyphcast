//! glyphcast: images to colored ASCII art that follows the shapes of the image, not only
//! its brightness.

pub mod atlas;
pub mod convert;
pub mod render;

pub use atlas::{charset, Atlas};
pub use convert::{convert, Cell, ColorMode, Grid, Params};
