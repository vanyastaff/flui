//! Layout protocols: the sealed [`Protocol`] trait and its two implementors.
//!
//! - [`BoxProtocol`]: 2D layout, `BoxConstraints` in and `Size` out, hit-tested
//!   at an `Offset`. Most render objects use it.
//! - [`SliverProtocol`]: scrollable content, `SliverConstraints` in and
//!   `SliverGeometry` out, hit-tested at a [`MainAxisPosition`].
//!
//! A protocol names its types as associated types (`P::Constraints`,
//! `P::Geometry`, `P::Position`, …). A layout runs in two halves: the walk hands a render object
//! [`Protocol::ErasedLayoutContext`] ([`ErasedLayoutContext`] with what the protocol adds,
//! [`ErasedBoxLayoutContext`] or [`ErasedSliverLayoutContext`]), which knows neither the node's
//! arity nor its parent data type, and the [`RenderObject`] blanket impls wrap it in the
//! [`LayoutContext`](crate::context::LayoutContext) that `perform_layout` is written against.

mod box_protocol;
mod child_rects;
mod erased_layout;
#[expect(
    clippy::module_inception,
    reason = "`protocol.rs` inside `protocol/` holds the core `Protocol` trait"
)]
mod protocol;
mod sliver_protocol;

pub use box_protocol::{BoxProtocol, ErasedBoxLayoutContext};
pub(crate) use box_protocol::{ChildStanding, DriverBoxLayoutContext, ErasedChildState};
#[doc(hidden)]
pub use child_rects::ChildRects;
pub use erased_layout::ErasedLayoutContext;
pub(crate) use erased_layout::{
    DegradationProbe, LazyHostRecord, LeafLayoutContext, ProvisionalProbe,
};
pub use protocol::Protocol;
pub use sliver_protocol::{
    BoxChildLayoutCallback, BoxChildSize, ChildLayout, ErasedSliverLayoutContext, MainAxisPosition,
    SliverProtocol,
};
pub(crate) use sliver_protocol::{
    DriverSliverLayoutContext, ErasedSliverChildState, StagedTransform,
};

pub use crate::traits::RenderObject;
