//! What a frame is rendered into and how much of it: the damage that bounds a
//! partial frame, the cost model that picks how it is redrawn, the retained
//! target that holds the last frame, the render target of one pass, the
//! protocol that turns a frame plan into GPU work, what a presented frame
//! tells the compositor it changed, and what a committed frame reports of the
//! painter's context-wide work.

pub(crate) mod damage;
pub(crate) mod left_out_panic;
pub(crate) mod outcome;
pub(crate) mod painter_reports;
pub(crate) mod present_damage;
pub(crate) mod protocol;
pub(crate) mod region_cost;
pub(crate) mod retained_target;

pub use outcome::{PresentOutcome, RedrawOwed};
