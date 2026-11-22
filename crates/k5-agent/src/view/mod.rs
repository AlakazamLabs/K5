//! What the pane shows (§5; the layout rules are §5.0's).
//!
//! - [`blocks`]: the stream as gutter-marked blocks; whole lines go to
//!   scrollback as they arrive.
//! - [`screen`]: inline drawing with relative moves only.
//! - [`ansi`]: lines to bytes, in the 16 colours only.
//! - [`input`]: the input box. [`status`]: the status line.
//! - [`band`]: the "Waiting on you" band.

pub mod ansi;
pub mod band;
pub mod blocks;
pub mod input;
pub mod screen;
pub mod status;
