//! Wrap widget — flow layout that wraps children to a new run on overflow.

mod overflow_indicator;
mod wrap;

pub use overflow_indicator::{OverflowIndicator, WrapSplitState};
pub use wrap::Wrap;
