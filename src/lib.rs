//! glyphcast: images to colored ASCII art that follows the shapes of the image, not only
//! its brightness.

pub mod analyze;
pub mod atlas;
pub mod convert;
pub mod order;
pub mod render;

pub use atlas::{fill_set, line_set, Atlas};
pub use convert::{convert, Cell, ColorMode, Grid, Params};
