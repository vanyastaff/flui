//! Render-object test harness — build real trees, drive the production
//! pipeline, inspect the result.
//!
//! Full API reference and examples: `crates/flui-rendering/docs/TESTING.md`.
//!
//! This module is compiled only for this crate's own tests (`cfg(test)`) or
//! when a consumer enables the `testing` feature. It exists so render
//! objects can be exercised through the **real** [`PipelineOwner`] pipeline
//! (not mocks), with one ergonomic, protocol-agnostic surface.
//!
//! # Shape
//!
//! 1. Describe a tree with [`box_node`] / [`sliver_node`], nesting children,
//!    tagging nodes with [`TreeNode::label`], and optionally attaching
//!    [`ParentDataSeed`] presets (stack positioning, flex factors, …) via
//!    [`TreeNode::with_parent_data_seed`].
//! 2. Hand it to [`RenderTester::mount`] and pick a run depth — each applies
//!    equally to Box and Sliver:
//!    - [`RenderTester::run_mount`] -> [`LayoutRun`] (mounted, not laid out);
//!    - [`RenderTester::run_layout`] -> [`LayoutRun`] (geometry/offsets,
//!      no frame);
//!    - [`RenderTester::run_frame`] -> [`FrameRun`] (full frame: layer
//!      structure, picture bounds, what it painted through
//!      [`FrameRun::paint`], [`FrameReport`], repeated `pump`).
//! 3. Inspect via the shared [`Probe`] trait (`offset`, `box_geometry`,
//!    `sliver_geometry`, `hit`, `id`) and, for proxy/leaf query contracts,
//!    [`BoxQueryRun`] (`min_intrinsic_width`, `dry_layout`, `dry_baseline`, …).
//! 4. Drive multi-frame / animation scenarios on [`FrameRun`]:
//!    [`FrameRun::advance_layout`] / [`FrameRun::advance_paint`] (mutate +
//!    one frame), [`FrameRun::simulate`] (tick loop + pump per step),
//!    [`FrameRun::pump_frames`] / [`FrameRun::pump_idle_frames`] (skip settled
//!    frames). Layout changes use [`FrameRun::update`]; paint-only changes use
//!    [`FrameRun::update_paint`] (Box and Sliver alike).
//!
//! [`PipelineOwner`]: crate::pipeline::PipelineOwner
//!
//! # Example
//!
//! ```
//! use flui_rendering::testing::{RenderTester, Probe, box_node};
//! use flui_rendering::{BoxLayoutContext, PaintContext, parent_data::BoxParentData, traits::RenderBox};
//! use flui_foundation::Leaf;
//! use flui_foundation::geometry::Size;
//!
//! // A minimal leaf render object used only to exercise the harness API.
//! // Concrete objects live in `flui_objects`; the harness itself is object-agnostic.
//! #[derive(Debug, Default)]
//! struct FixedBox;
//! impl flui_foundation::inspect::Inspect for FixedBox {
//!     fn kind(&self) -> &'static str { "FixedBox" }
//!     fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
//! }
//! impl RenderBox for FixedBox {
//!     type Arity = Leaf;
//!     type ParentData = BoxParentData;
//!     fn perform_layout(&mut self, _ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>) -> flui_rendering::RenderResult<Size> {
//!         Ok(Size::new(40.0, 40.0))
//!     }
//!     fn paint(&self, _ctx: &mut PaintContext<'_, Leaf>) {}
//! }
//!
//! let run = RenderTester::mount(box_node(FixedBox).label("root"))
//!     .run_frame();
//!
//! let root = run.id("root");
//! assert_eq!(run.box_geometry(root), Size::new(40.0, 40.0));
//! assert!(run.painted());
//! ```

pub mod assertions;
pub mod frame;
mod frame_paint;
mod harness;
pub mod heap;
pub mod inspect;
pub mod parent_data;
mod predictions;
mod probes;
pub mod queries;
pub mod raw_tree;
mod report;
pub mod scene;
pub mod seam;
pub mod sliver;
pub mod snapshot;
pub mod stale;
#[cfg(feature = "strategy")]
pub mod strategy;
pub mod tree;
pub mod unwind;

pub use assertions::{
    assert_descendant_properties, assert_has_committed_geometry, assert_has_committed_size,
    assert_properties,
};
pub use frame::{DrawList, RenderGeometry, RenderObjectCount, RenderReads};
pub use frame_paint::FramePaint;
pub use harness::{
    FrameRun, LayoutRun, PaintRun, RenderTester, SemanticsRun, edit_render_object,
    update_render_object,
};
pub use heap::{BoxLayoutHeapMeter, SliverLayoutHeapMeter};
pub use inspect::{Probe, hit_path_with_transforms, localize_hit_point};
pub use parent_data::ParentDataSeed;
pub use predictions::{
    BoxMisprediction, Coverage, Misprediction, Mispredictions, Question, check_predictions,
};
pub use probes::PipelineProbes;
pub(crate) use probes::{LeaderWatchTotals, ProbeTotals};
pub use queries::BoxQueryRun;
pub use report::FrameReport;
pub use scene::{SceneHost, compose_root};
pub use snapshot::{
    serialize_layer_subtree, serialize_layer_tree, snapshot_subtree, snapshot_tree,
};
pub use tree::{
    RenderLabelRegistry, TreeNode, append_child, box_node, box_node_boxed, sliver_node,
    sliver_node_boxed,
};

// Harness self-tests belong in integration tests, not lib unit tests: a lib
// unit test cannot import from `flui_objects` without creating a
// duplicate-crate-version error (flui-objects has a production dep on flui-rendering; the lib-under-test
// and flui-objects' copy of flui-rendering are distinct compiled artifacts).
// Integration tests link the already-built library and do not have this problem.
