//! Rich context implementations for layout and hit testing.
//!
//! This module provides high-level context types that wrap the capability
//! traits and provide ergonomic APIs for common operations.
//!
//! # Context Types
//!
//! - [`LayoutContext`]: Rich layout API with constraint helpers and child
//!   operations
//! - [`HitTestContext`]: Rich hit testing API with position helpers and child
//!   testing
//! - [`PaintContext`]: Sans-IO fragment-recording paint context (see
//!   [`paint_ctx`](self) module docs for the model)
//!
//! # Type Aliases for RenderBox
//!
//! - [`BoxLayoutContext`]: Layout context for box protocol
//! - [`BoxHitTestContext`]: Hit test context for box protocol
//!
//! # Example
//!
//! ```
//! # use flui_foundation::Single;
//! # use flui_foundation::geometry::{Point, Rect, Size};
//! # use flui_painting::paint::Paint;
//! use flui_rendering::context::{BoxHitTestContext, BoxLayoutContext, PaintContext};
//! use flui_rendering::parent_data::BoxParentData;
//! use flui_rendering::traits::RenderBox;
//!
//! # #[derive(Debug, Default)]
//! # struct MyWidget;
//! # impl flui_foundation::inspect::Inspect for MyWidget {
//! #     fn kind(&self) -> &'static str { "MyWidget" }
//! #     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
//! # }
//! impl RenderBox for MyWidget {
//!     type Arity = Single;
//!     type ParentData = BoxParentData;
//!
//!     fn perform_layout(
//!         &mut self,
//!         ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
//!     ) -> flui_rendering::RenderResult<Size> {
//!         let child_size = ctx.layout_single_child_loose()?;
//!         ctx.position_single_child_at_origin();
//!         Ok(ctx.constrain(child_size))
//!     }
//!
//!     fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
//!         // Draw self in LOCAL coordinates (origin pre-translated).
//!         let bounds = Rect::from_origin_size(Point::ZERO, ctx.size());
//!         ctx.canvas().draw_rect(bounds, &Paint::default());
//!         // Splice the child at its laid-out offset.
//!         ctx.paint_child();
//!     }
//!
//!     fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
//!         if !ctx.is_within_own_size() {
//!             return false;
//!         }
//!         ctx.register_self_hit_entry();
//!         true
//!     }
//! }
//! ```

mod hit_test;
mod intrinsics;
mod layout;
mod paint;
pub mod proxy_queries;

pub use hit_test::HitTestContext;
pub use intrinsics::{
    BoxDryBaselineContext, BoxDryLayoutContext, BoxIntrinsicsContext, DryBaselineChildRequest,
    DryBaselineChildResponse, DryLayoutChildRequest, DryLayoutChildResponse,
};
pub use layout::LayoutContext;
// FragmentRecorder and PaintContext are unconditionally pub: FragmentRecorder
// appears in the public `RenderObject::paint_raw` trait signature (users must
// be able to name the type), and PaintContext is the render-object paint surface.
// PaintFragment is pub because it is the return type of `FragmentRecorder::finish`.
//
// FragmentOp is crate-private in its definition (only the recorder writes ops,
// only the pipeline composer reads them). It is re-exported as `pub` only when
// the `testing` feature (or `#[cfg(test)]`) is active, so flui-objects' test
// build (which enables `flui-rendering/testing` via its dev-dep) can
// pattern-match on recorded ops without ossifying the paint IR as stable API.
// PaintFragment itself is pub (needed for finish() return type), but its
// `.ops` field is crate-private; the testing-gated `PaintFragment::ops()`
// accessor exposes it to cross-crate tests.
//
// FragmentScope (née FragmentClip — it now also carries the ShaderMask and
// BackdropFilter scope variants, not just clips) has ZERO cross-crate
// consumers (used only crate-internally by the paint encoder in paint.rs
// and the composer in pipeline/owner). It is not re-exported as `pub` —
// only as `pub(crate)` for the pipeline composer.
#[cfg(any(test, feature = "testing"))]
pub use paint::FragmentOp;
#[cfg(not(any(test, feature = "testing")))]
pub(crate) use paint::FragmentOp;
pub(crate) use paint::{AbandonedRecording, FragmentScope};
pub use paint::{FragmentRecorder, PaintAnchor, PaintContext, PaintFragment};

// ============================================================================
// Protocol Type Aliases
// ============================================================================
use crate::protocol::{BoxProtocol, SliverProtocol};

// ────────────────────────────────────────────────────────────────────────────
// Box Protocol
// ────────────────────────────────────────────────────────────────────────────

/// Layout context for RenderBox.
///
/// This is the context type passed to `RenderBox::perform_layout()`.
pub type BoxLayoutContext<'ctx, A, PD> = LayoutContext<'ctx, BoxProtocol, A, PD>;

/// Hit test context for RenderBox.
///
/// This is the context type passed to `RenderBox::hit_test()`.
pub type BoxHitTestContext<'ctx, A, PD> = HitTestContext<'ctx, BoxProtocol, A, PD>;

// ────────────────────────────────────────────────────────────────────────────
// Sliver Protocol
// ────────────────────────────────────────────────────────────────────────────

/// Layout context for RenderSliver.
///
/// This is the context type passed to `RenderSliver::perform_layout()`.
pub type SliverLayoutContext<'ctx, A, PD> = LayoutContext<'ctx, SliverProtocol, A, PD>;

/// Hit test context for RenderSliver.
///
/// This is the context type passed to `RenderSliver::hit_test()`.
pub type SliverHitTestContext<'ctx, A, PD> = HitTestContext<'ctx, SliverProtocol, A, PD>;
