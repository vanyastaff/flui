//! RenderTreeRootElement - marker trait for the render-tree root element.
//!
//! FLUI has no element-side child-mutation seam (insert / move / remove /
//! attach / detach of a child render object on the parent element): the
//! first build of a render element inserts its render object under the
//! nearest one above it. The live model lives in this crate's
//! `ARCHITECTURE.md` (`## Mapping decisions` → "A first build creates the
//! render object at its place"); a render object with nothing above it is
//! refused (`crates/flui-view/tests/orphaned_render_mount.rs`).

/// Marker trait for root elements that bootstrap a new render tree.
///
/// RenderTreeRootElement is special in that it:
/// - Does NOT insert its render object into a parent render object
/// - Instead, sets pipelineOwner.rootNode = renderObject
/// - Creates its own PipelineOwner (or uses a provided one)
///
/// Attach / detach to the pipeline owner is implemented inline in
/// `mount()` / `unmount()` on the concrete root element (see
/// `RootRenderElement::mount` in `view/root.rs`).
pub trait RenderTreeRootElement {
    /// Get the [`PipelineCell`](flui_rendering::pipeline::PipelineCell) for
    /// this render tree.
    ///
    /// The RenderTreeRootElement owns or references the `PipelineOwner`
    /// that manages the render tree rooted at this element.
    fn pipeline_owner(&self) -> Option<flui_rendering::pipeline::PipelineCell>;

    /// Set the [`PipelineCell`](flui_rendering::pipeline::PipelineCell) for
    /// this render tree.
    fn set_pipeline_owner(&mut self, owner: flui_rendering::pipeline::PipelineCell);
}
