//! The Box-protocol render objects that show a window into larger content and
//! scroll it by a [`ViewportOffset`](flui_rendering::view::ViewportOffset).
//!
//! Two host sliver children. [`RenderViewport`] fills its incoming main axis
//! and lays its slivers out around a `center` child;
//! [`RenderShrinkWrappingViewport`] sizes its main axis to its slivers. Both
//! are a `ViewportCore` (the child walk, paint, hit testing and clips) plus
//! their own sizing rule. [`RenderSingleChildViewport`] scrolls one box and
//! takes that box's size on both axes, as far as its parent allows. The
//! offset, and the subscription that lays the viewport out again when the
//! offset moves, are a `SubscribedOffset` in all three.

mod core;
mod shrink_wrapping;
mod single_child;
mod subscribed_offset;
#[expect(
    clippy::module_inception,
    reason = "the module is the viewport family; `viewport` is its RenderViewport beside `shrink_wrapping`"
)]
mod viewport;
mod way;

pub use shrink_wrapping::RenderShrinkWrappingViewport;
pub use single_child::RenderSingleChildViewport;
pub use viewport::RenderViewport;
