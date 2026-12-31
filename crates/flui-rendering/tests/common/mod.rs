//! Scaffolding shared by the `rendering_it` integration-test modules.
//!
//! Every root test file compiles as a module of the single `rendering_it`
//! binary (see `main.rs`), so plumbing that used to be copied per file —
//! boxed-object aliases, layout drivers, geometry readers — lives here
//! once. Mock render objects (hosts, probes, stub slivers) stay local to
//! the tests that exercise them; only protocol-neutral plumbing belongs
//! in this module.

use flui_foundation::RenderId;
use flui_foundation::geometry::Size;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::{BoxConstraints, SliverConstraints, SliverGeometry},
    parent_data::ParentData,
    pipeline::PipelineOwner,
    protocol::{BoxProtocol, SliverProtocol},
    testing::{inspect, sliver as sliver_presets},
    traits::RenderObject,
};

/// A boxed Box-protocol render object, as stored in the pipeline tree.
pub type BoxedRenderObject = Box<dyn RenderObject<BoxProtocol>>;

/// A boxed Sliver-protocol render object, as stored in the pipeline tree.
pub type BoxedSliverObject = Box<dyn RenderObject<SliverProtocol>>;

/// A fresh pipeline owner. Tests
/// build the tree through the owner (or `flui_rendering::testing::raw_tree`
/// for a state the owner never builds) before
/// driving layout.
pub fn fresh_layout_pipeline() -> PipelineOwner {
    PipelineOwner::new(flui_rendering::TextContextHandle::standalone())
}

/// Installs `data` as the parent data of `child`, as the element tree stamps
/// a child at adoption, through the owner's marked edit.
pub fn seed_parent_data(owner: &mut PipelineOwner, child: RenderId, data: Box<dyn ParentData>) {
    let seeded = owner.update_parent_data(child, |parent_data| {
        parent_data.set(data);
        RenderUpdateImpact::NONE
    });
    assert!(seeded.is_some(), "the seeded node is live");
}

/// Installs `root` with the given root constraints, runs layout, and
/// returns the owner in the Layout phase for inspection.
pub fn laid_out_with(
    mut owner: PipelineOwner,
    root: RenderId,
    constraints: BoxConstraints,
) -> PipelineOwner {
    owner.set_root_id(Some(root));
    owner.set_root_constraints(Some(constraints));
    owner.layout_pass().run_layout().expect("layout succeeds");
    owner
}

/// [`laid_out_with`] under a tight 300×100 root — the shared viewport of
/// the sliver-family harness tests.
pub fn laid_out_tight_300x100(owner: PipelineOwner, root: RenderId) -> PipelineOwner {
    laid_out_with(owner, root, BoxConstraints::tight(Size::new(300.0, 100.0)))
}

/// [`laid_out_with`] under a tight 100×100 root.
pub fn laid_out_tight_100x100(owner: PipelineOwner, root: RenderId) -> PipelineOwner {
    laid_out_with(owner, root, BoxConstraints::tight(Size::new(100.0, 100.0)))
}

/// [`laid_out_with`] under a loose 0–200 × 0–200 root.
pub fn laid_out_loose_200x200(owner: PipelineOwner, root: RenderId) -> PipelineOwner {
    laid_out_with(owner, root, BoxConstraints::new(0.0, 200.0, 0.0, 200.0))
}

/// Reads the committed [`SliverGeometry`] for `id`, panicking when layout
/// has not produced one.
pub fn sliver_geometry(owner: &PipelineOwner, id: RenderId) -> SliverGeometry {
    inspect::sliver_geometry(owner, id).expect("sliver geometry is committed")
}

/// Vertical sliver constraints for the shared 300-wide × 100-tall test
/// viewport: 100 px of paint room, a 120 px cache window starting 20 px
/// before the leading edge.
pub fn vertical_constraints(scroll_offset: f64) -> SliverConstraints {
    sliver_presets::vertical()
        .scroll_offset(scroll_offset)
        .remaining_paint_extent(100.0)
        .cross_axis_extent(300.0)
        .viewport_main_axis_extent(100.0)
        .remaining_cache_extent(120.0)
        .cache_origin(-20.0)
        .build()
}
