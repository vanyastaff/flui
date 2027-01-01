//! RenderNode - Type-erased render node for heterogeneous tree storage.
//!
//! This module provides `RenderNode`, an enum that wraps protocol-specific
//! `RenderEntry<P>` variants for storage in `RenderTree`.

use flui_foundation::{PopupId, RenderId};

use super::{entry::RenderEntry, links::NodeLinks};
use crate::protocol::{BoxProtocol, RenderObject, SliverProtocol};

/// Delegates to the same expression on either protocol's entry.
///
/// Both variants wrap a `RenderEntry<P>` whose common surface is identical
/// modulo the protocol type parameter; this macro collapses the `match`
/// that would otherwise repeat the same arm body for `Box` and `Sliver`.
macro_rules! with_entry {
    ($self:expr, $entry:ident => $body:expr) => {
        match $self {
            Self::Box($entry) => $body,
            Self::Sliver($entry) => $body,
        }
    };
}

/// Render node enum for heterogeneous tree storage.
///
/// This enum wraps protocol-specific `RenderEntry<P>` variants, allowing
/// a single `RenderTree` to store both Box and Sliver nodes.
///
/// # Protocols
///
/// - `Box`: 2D cartesian layout (most widgets)
/// - `Sliver`: Scrollable content layout (lists, grids)
///
/// # Usage
///
/// Operations common to both protocols (`needs_layout`, ...) work on any
/// variant; protocol-specific access goes through `as_box` / `as_sliver` or a
/// `match`.
#[derive(Debug)]
#[expect(
    clippy::exhaustive_enums,
    reason = "each layout protocol has its own node, and every walk dispatches on the protocol"
)]
pub enum RenderNode {
    /// Box protocol node (2D cartesian layout).
    Box(RenderEntry<BoxProtocol>),

    /// Sliver protocol node (scrollable layout).
    Sliver(RenderEntry<SliverProtocol>),
}

// ============================================================================
// CONSTRUCTION
// ============================================================================

impl RenderNode {
    /// Creates a new Box protocol node.
    #[must_use]
    pub fn new_box(render_object: Box<dyn RenderObject<BoxProtocol>>) -> Self {
        Self::Box(RenderEntry::new(render_object))
    }

    /// Creates a new Sliver protocol node.
    #[must_use]
    pub fn new_sliver(render_object: Box<dyn RenderObject<SliverProtocol>>) -> Self {
        Self::Sliver(RenderEntry::new(render_object))
    }
}

// ============================================================================
// FROM CONVERSIONS
// ============================================================================

impl From<Box<dyn RenderObject<BoxProtocol>>> for RenderNode {
    fn from(render_object: Box<dyn RenderObject<BoxProtocol>>) -> Self {
        Self::new_box(render_object)
    }
}

impl From<Box<dyn RenderObject<SliverProtocol>>> for RenderNode {
    fn from(render_object: Box<dyn RenderObject<SliverProtocol>>) -> Self {
        Self::new_sliver(render_object)
    }
}

// ============================================================================
// PROTOCOL CHECK
// ============================================================================

impl RenderNode {
    /// Returns true if this is a Box protocol node.
    #[inline]
    pub fn is_box(&self) -> bool {
        matches!(self, Self::Box(_))
    }

    /// Returns the protocol name.
    pub fn protocol_name(&self) -> &'static str {
        match self {
            Self::Box(_) => "Box",
            Self::Sliver(_) => "Sliver",
        }
    }

    /// Hot-reload hook: mark this render object for reprocessing.
    ///
    /// Dispatches to [`RenderObject::reassemble`] on the underlying object.
    pub(crate) fn reassemble(&mut self) {
        with_entry!(self, entry => entry.render_object_mut().reassemble());
    }

    /// The scene this node's paint effects stated a track in was drawn with one of them settled
    /// by `at` (ADR-0439 §6): dispatches to [`RenderObject::track_settled`] on the underlying
    /// object and answers the marks it returns.
    pub(crate) fn track_settled(&mut self, at: flui_layer::TrackTime) -> crate::RenderUpdateImpact {
        with_entry!(self, entry => entry.render_object_mut().track_settled(at))
    }

    /// Dispatches to [`RenderObject::sample_animations`] on the underlying object.
    pub(crate) fn sample_animations(
        &mut self,
        sampling: &mut crate::layout::Sampling,
    ) -> crate::RenderUpdateImpact {
        with_entry!(self, entry => entry.render_object_mut().sample_animations(sampling))
    }

    /// Dispatches to [`RenderObject::take_draft`] on the underlying object.
    pub(crate) fn take_draft(&mut self) -> Option<crate::layout::DueDraft> {
        with_entry!(self, entry => {
            let was_asked = entry.state().has_answers();
            let draft = entry.render_object_mut().take_draft()?;
            Some(draft.of_a_node_asked(was_asked))
        })
    }

    /// Dispatches to [`RenderObject::settle_draft`] on the underlying object.
    pub(crate) fn settle_draft(
        &mut self,
        draft: crate::layout::DueDraft,
        verdict: crate::layout::Verdict,
    ) -> Option<crate::layout::Settled> {
        with_entry!(self, entry => entry.render_object_mut().settle_draft(draft, verdict))
    }

    /// Tree-lifecycle hook (ADR-0013): hands the freshly-inserted render
    /// object a self-dirty handle bound to its own node.
    ///
    /// Dispatches to [`RenderObject::attach`] on the underlying object.
    pub(crate) fn next_attachment_epoch(&self) -> Option<crate::pipeline::handle::AttachmentEpoch> {
        with_entry!(self, entry => entry.next_attachment_epoch())
    }

    pub(crate) fn is_attached_for(&self, epoch: crate::pipeline::handle::AttachmentEpoch) -> bool {
        match self {
            Self::Box(entry) => entry.is_attached_for(epoch),
            Self::Sliver(entry) => entry.is_attached_for(epoch),
        }
    }

    pub(crate) fn attachment_epoch(&self) -> Option<crate::pipeline::handle::AttachmentEpoch> {
        match self {
            Self::Box(entry) => entry.attachment_epoch(),
            Self::Sliver(entry) => entry.attachment_epoch(),
        }
    }

    pub(crate) fn is_detached_after(
        &self,
        epoch: crate::pipeline::handle::AttachmentEpoch,
    ) -> bool {
        match self {
            Self::Box(entry) => entry.is_detached_after(epoch),
            Self::Sliver(entry) => entry.is_detached_after(epoch),
        }
    }

    pub(crate) fn attach(
        &mut self,
        handle: crate::pipeline::LocalRenderInvalidationHandle,
    ) -> bool {
        match self {
            Self::Box(entry) => {
                if !entry.begin_attachment(handle.clone()) {
                    return false;
                }
                entry.render_object_mut().attach(handle);
            }
            Self::Sliver(entry) => {
                if !entry.begin_attachment(handle.clone()) {
                    return false;
                }
                entry.render_object_mut().attach(handle);
            }
        }
        true
    }

    pub(crate) fn local_invalidation(
        &self,
    ) -> Option<crate::pipeline::LocalRenderInvalidationHandle> {
        with_entry!(self, entry => entry.local_invalidation())
    }

    /// Close admission before any member of the selected batch calls user code.
    pub(crate) fn begin_detachment(&mut self) -> bool {
        with_entry!(self, entry => entry.begin_detachment())
    }

    /// Tree-lifecycle hook (ADR-0013): tears down whatever `attach`
    /// subscribed to, called before this node is removed from the tree.
    ///
    /// Dispatches to [`RenderObject::detach`] on the underlying object.
    pub(crate) fn detach(&mut self) -> bool {
        with_entry!(self, entry => {
            if !entry.end_attachment() {
                return false;
            }
            entry.render_object_mut().detach();
        });
        true
    }
}

// ============================================================================
// TYPED ACCESS
// ============================================================================

impl RenderNode {
    /// Whether this node's render object leaves its subtree out of the
    /// semantics tree, as offstage content and `ExcludeSemantics` do.
    #[inline]
    pub fn excludes_semantics_subtree(&self) -> bool {
        match self {
            Self::Box(entry) => entry.render_object().excludes_semantics_subtree(),
            Self::Sliver(entry) => entry.render_object().excludes_semantics_subtree(),
        }
    }

    /// Where this node is read among its siblings (`RenderObject::reading_rank`).
    #[inline]
    pub(crate) fn reading_rank(&self) -> i32 {
        with_entry!(self, entry => entry.render_object().reading_rank())
    }

    /// What this node's render object keeps painted over the leading edge once the child in
    /// `child_slot` is scrolled to it.
    pub(crate) fn pinned_before_child(
        &self,
        child_slot: usize,
        parent_data: Option<&dyn crate::parent_data::ParentData>,
    ) -> crate::traits::PinnedBefore {
        with_entry!(self, entry => {
            entry.render_object().pinned_before_child(child_slot, parent_data)
        })
    }

    /// Returns a reference to the Box entry, if this is a Box node.
    #[inline]
    pub fn as_box(&self) -> Option<&RenderEntry<BoxProtocol>> {
        match self {
            Self::Box(entry) => Some(entry),
            Self::Sliver(_) => None,
        }
    }

    /// Returns a mutable reference to the Box entry, if this is a Box node.
    #[inline]
    pub(crate) fn as_box_mut(&mut self) -> Option<&mut RenderEntry<BoxProtocol>> {
        match self {
            Self::Box(entry) => Some(entry),
            Self::Sliver(_) => None,
        }
    }

    /// Returns a reference to the Sliver entry, if this is a Sliver node.
    #[inline]
    pub fn as_sliver(&self) -> Option<&RenderEntry<SliverProtocol>> {
        match self {
            Self::Sliver(entry) => Some(entry),
            Self::Box(_) => None,
        }
    }

    /// Returns a mutable reference to the Sliver entry, if this is a Sliver
    /// node.
    #[inline]
    pub(crate) fn as_sliver_mut(&mut self) -> Option<&mut RenderEntry<SliverProtocol>> {
        match self {
            Self::Sliver(entry) => Some(entry),
            Self::Box(_) => None,
        }
    }
}

// ============================================================================
// LINKS ACCESS (Common across all protocols)
// ============================================================================

impl RenderNode {
    /// Returns a reference to the tree links.
    #[inline]
    pub fn links(&self) -> &NodeLinks {
        with_entry!(self, entry => entry.links())
    }

    /// Returns a mutable reference to the tree links.
    #[inline]
    pub(crate) fn links_mut(&mut self) -> &mut NodeLinks {
        with_entry!(self, entry => entry.links_mut())
    }

    // Convenience methods

    /// Returns the children IDs.
    #[inline]
    pub fn children(&self) -> &[RenderId] {
        self.links().children()
    }

    /// Returns the depth in the tree.
    #[inline]
    pub fn depth(&self) -> u16 {
        self.links().depth()
    }

    /// Returns the number of children.
    #[inline]
    pub fn child_count(&self) -> usize {
        self.links().child_count()
    }

    /// Adds a child.
    #[inline]
    pub(crate) fn add_child(&mut self, child: RenderId) {
        self.links_mut().add_child(child);
    }

    /// Removes a child.
    #[inline]
    pub(crate) fn remove_child(&mut self, child: RenderId) -> bool {
        self.links_mut().remove_child(child)
    }

    /// Returns true if this is a leaf node.
    #[inline]
    pub fn is_leaf(&self) -> bool {
        self.links().is_leaf()
    }
}

// ============================================================================
// STATE ACCESS (Common across all protocols)
// ============================================================================

impl RenderNode {
    /// Returns true if layout is needed.
    #[inline]
    pub fn needs_layout(&self) -> bool {
        with_entry!(self, entry => entry.needs_layout())
    }

    /// Whether this node's last layout pass left `NEEDS_LAYOUT` set because an
    /// unpoisoned descendant failed during it.
    #[inline]
    pub(crate) fn layout_unsettled(&self) -> bool {
        with_entry!(self, entry => entry.state().layout_unsettled())
    }

    /// Whether this node's last committed geometry came from a degraded pass
    /// (see `RenderFlags::GEOMETRY_DEGRADED`).
    #[inline]
    #[must_use]
    pub fn geometry_degraded(&self) -> bool {
        with_entry!(self, entry => entry.state().geometry_degraded())
    }

    /// Returns true if paint is needed.
    #[inline]
    pub fn needs_paint(&self) -> bool {
        with_entry!(self, entry => entry.needs_paint())
    }

    /// Sets the `NEEDS_LAYOUT` flag on this node's state — **flag-only**, no
    /// propagation. Added to support the
    /// [`PipelineOwner::mark_needs_layout`](crate::pipeline::PipelineOwner::mark_needs_layout)
    /// ancestor-walk: each step of the walk flips one node's flag, and the
    /// owner is responsible for the ancestor traversal and dirty-queue push
    /// at the boundary.
    ///
    /// The previously-removed `RenderNode::mark_needs_layout()` did
    /// propagation; the new owner-side walk supersedes it. Direct callers
    /// should still use `PipelineOwner::mark_needs_layout` for correct
    /// relayout-boundary semantics.
    #[inline]
    pub(crate) fn mark_layout_flag(&self) {
        with_entry!(self, entry => entry.state().mark_needs_layout());
    }

    /// Whether the last layout of this node committed and holds no stand-in, no failure to try again
    /// and no builder still to be built: one a later layout may leave as it is.
    pub(crate) fn holds_healthy_layout(&self) -> bool {
        use crate::storage::flags::RenderFlags;
        const IN_DOUBT: RenderFlags = RenderFlags::GEOMETRY_DEGRADED
            .union(RenderFlags::LAYOUT_UNSETTLED)
            .union(RenderFlags::LAYOUT_UNCOMMITTED)
            .union(RenderFlags::LAYOUT_PROVISIONAL)
            .union(RenderFlags::HOLDS_UNBUILT);
        with_entry!(self, entry => {
            let state = entry.state();
            state.geometry().is_some()
                && state.constraints().is_some()
                && !state.flags().load().intersects(IN_DOUBT)
        })
    }

    /// Whether a layout above may rest on more of this node than the size it holds
    /// (`RenderFlags::LINE_READ`, `RenderFlags::ANSWER_TAKEN`, `RenderFlags::SIZED_AGAIN`).
    pub(crate) fn tells_parent_more_than_size(&self) -> bool {
        use crate::storage::flags::RenderFlags;
        with_entry!(self, entry => entry.state().flags().load().intersects(
            RenderFlags::LINE_READ | RenderFlags::ANSWER_TAKEN | RenderFlags::SIZED_AGAIN
        ))
    }

    /// Whether the last layout of the parent laid this node out more than once
    /// (`RenderFlags::SIZED_AGAIN`).
    pub(crate) fn is_sized_again(&self) -> bool {
        use crate::storage::flags::RenderFlags;
        with_entry!(self, entry => entry.state().flags().load().intersects(RenderFlags::SIZED_AGAIN))
    }

    /// Whether a layout above rests on what this node answered or was under other constraints than
    /// its last, which a relayout boundary does not keep from it: a fixed room fixes one size.
    pub(crate) fn tells_past_a_boundary(&self) -> bool {
        use crate::storage::flags::RenderFlags;
        with_entry!(self, entry => entry.state().flags().load().intersects(
            RenderFlags::ANSWER_TAKEN | RenderFlags::SIZED_AGAIN
        ))
    }

    /// Records that an answer of this node was taken (`RenderFlags::ANSWER_TAKEN`).
    #[inline]
    pub(crate) fn note_answer_taken(&self) {
        use crate::storage::flags::RenderFlags;
        with_entry!(self, entry => entry.state().flags().set(RenderFlags::ANSWER_TAKEN));
    }

    /// Records that a layout read a line through this node (`RenderFlags::LINE_READ`).
    #[inline]
    pub(crate) fn note_line_read(&self) {
        use crate::storage::flags::RenderFlags;
        with_entry!(self, entry => entry.state().flags().set(RenderFlags::LINE_READ));
    }

    /// Records whether the layout that commits laid this node out more than once
    /// (`RenderFlags::SIZED_AGAIN`).
    #[inline]
    pub(crate) fn record_sized_again(&self, again: bool) {
        use crate::storage::flags::RenderFlags;
        with_entry!(self, entry => if again {
            entry.state().flags().set(RenderFlags::SIZED_AGAIN);
        } else {
            entry.state().flags().remove(RenderFlags::SIZED_AGAIN);
        });
    }

    /// Clears this node's layout calculation cache (memoized intrinsics /
    /// dry layout / dry baselines), returning whether anything WAS cached.
    ///
    /// `true` means an ancestor's layout consumed this node's intrinsic
    /// queries: the invalidation walk must escalate to the parent even
    /// across a relayout boundary. Sliver nodes carry no cache yet and
    /// always return `false`.
    #[inline]
    pub(crate) fn clear_layout_cache(&mut self) -> bool {
        with_entry!(self, entry => entry.state_mut().clear_layout_cache())
    }

    /// Drops cached dry-layout sizes and dry baselines on this node, leaving
    /// cached intrinsic dimensions intact. Returns `true` if any dry entry was
    /// cleared.
    #[inline]
    pub(crate) fn clear_dry_layout_cache(&mut self) -> bool {
        with_entry!(self, entry => entry.state_mut().clear_dry_layout_cache())
    }

    /// Drops this node's layout cache allocation when no cached answers remain.
    #[inline]
    pub(crate) fn release_empty_layout_cache(&mut self) {
        with_entry!(self, entry => entry.state_mut().release_empty_layout_cache());
    }

    /// Sets the `NEEDS_PAINT` flag on this node's state — flag-only,
    /// no propagation.
    ///
    /// Additive helper mirroring [`Self::mark_layout_flag`]. The canonical
    /// owner-side [`PipelineOwner::mark_needs_paint`](crate::pipeline::PipelineOwner::mark_needs_paint)
    /// walk uses this at every ancestor up to the established repaint
    /// boundary. Initial attachment is scheduled separately because
    /// `RenderState::new()` already starts with `NEEDS_PAINT = true`.
    #[inline]
    pub(crate) fn mark_paint_flag(&self) {
        with_entry!(self, entry => entry.state().flags().mark_needs_paint());
    }

    /// Sets the `NEEDS_COMPOSITED_LAYER_UPDATE` flag on this node's state —
    /// flag-only, no propagation and no paint mark.
    ///
    /// The enclosing repaint boundary is enqueued separately by
    /// `Scheduler::commit_needs_composited_layer_update`, which is the only
    /// caller: the whole point of this flag is that the node is NOT dirty for
    /// paint, so nothing here may touch `NEEDS_PAINT`.
    #[inline]
    pub(crate) fn mark_composited_layer_update_flag(&self) {
        with_entry!(self, entry => entry.state().flags().mark_needs_composited_layer_update());
    }

    /// Reads the `NEEDS_COMPOSITED_LAYER_UPDATE` flag.
    #[inline]
    pub fn needs_composited_layer_update(&self) -> bool {
        with_entry!(self, entry => entry.state().needs_composited_layer_update())
    }

    /// Whether the paint walk owes this node anything since it last reached
    /// it: a layout, a mark for paint on it or below it up to the next
    /// repaint boundary, or an update of its own composited layers. Reads the
    /// flags the walk takes when it paints the node, and takes none.
    #[inline]
    pub(crate) fn owes_paint_work(&self) -> bool {
        with_entry!(self, entry => entry.state().flags().load().intersects(
            crate::storage::flags::RenderFlags::NEEDS_LAYOUT
                | crate::storage::flags::RenderFlags::NEEDS_PAINT
                | crate::storage::flags::RenderFlags::LAID_OUT_SINCE_PAINT
                | crate::storage::flags::RenderFlags::PAINT_CHANGED
                | crate::storage::flags::RenderFlags::NEEDS_COMPOSITED_LAYER_UPDATE,
        ))
    }

    /// Clears the `LAID_OUT_SINCE_PAINT` flag and answers whether it was
    /// set: whether the node laid out since the paint walk last reached it.
    #[inline]
    pub(crate) fn take_laid_out_since_paint(&self) -> bool {
        with_entry!(self, entry => entry.state().flags().take_laid_out_since_paint())
    }

    /// Sets the `PAINT_CHANGED` flag: the node itself, not a descendant, was
    /// marked for paint. Answers whether it was set.
    #[inline]
    pub(crate) fn mark_paint_changed(&self) -> bool {
        with_entry!(self, entry => entry.state().flags().mark_paint_changed())
    }

    /// Clears the `PAINT_CHANGED` flag and answers whether it was set:
    /// whether the node was marked for paint since the paint walk last
    /// reached it.
    #[inline]
    pub(crate) fn take_paint_changed(&self) -> bool {
        with_entry!(self, entry => entry.state().flags().take_paint_changed())
    }

    /// Whether the node itself changed since the paint walk last reached it: a layout of it, a paint
    /// mark of it, a composited-layer update of it. A mark of a node below it alone is none.
    pub(crate) fn owes_change_of_its_own(&self) -> bool {
        use crate::storage::RenderFlags;
        let own = RenderFlags::LAID_OUT_SINCE_PAINT
            | RenderFlags::PAINT_CHANGED
            | RenderFlags::NEEDS_COMPOSITED_LAYER_UPDATE;
        with_entry!(self, entry => entry.state().flags().load().intersects(own))
    }

    /// Returns true if this is a repaint boundary.
    ///
    /// Reads the static `RenderObject::is_repaint_boundary()` trait answer.
    /// This is the per-instance, type-level value (constant for a given
    /// render object). For the runtime per-state flag value (as bootstrapped
    /// by `PipelineOwner::bootstrap_repaint_boundary_flag` on insert), use
    /// [`Self::is_repaint_boundary_flag`].
    pub fn is_repaint_boundary(&self) -> bool {
        with_entry!(self, entry => entry.render_object().is_repaint_boundary())
    }

    /// Returns true if descendants measure their paint position from this
    /// node (`RenderObject::is_paint_anchor`).
    pub fn is_paint_anchor(&self) -> bool {
        with_entry!(self, entry => entry.render_object().is_paint_anchor())
    }

    /// Whether this node's subtree is shown on a popup's surface
    /// (`RenderObject::popup`). Only a repaint boundary is asked, so the walks that
    /// ask each node pay a flag read for the others.
    pub(crate) fn is_popup_boundary(&self) -> bool {
        self.is_repaint_boundary_flag() && self.popup().is_some()
    }

    /// The popup the render object names, whatever the flag.
    pub(crate) fn popup(&self) -> Option<PopupId> {
        with_entry!(self, entry => entry.render_object().popup())
    }

    /// Reads the `IS_REPAINT_BOUNDARY` storage flag.
    ///
    /// The flag is bootstrapped on insert from the trait answer via
    /// `PipelineOwner::bootstrap_repaint_boundary_flag`. The scheduler
    /// reads the flag, not the trait answer, so that a mark runs no code of the
    /// render object.
    #[inline]
    pub fn is_repaint_boundary_flag(&self) -> bool {
        with_entry!(self, entry => entry.state().flags().is_repaint_boundary())
    }

    /// Sets the `IS_REPAINT_BOUNDARY` storage flag.
    ///
    /// Called by `PipelineOwner::bootstrap_repaint_boundary_flag` at insert
    /// time after reading the trait answer; not called from layout/paint
    /// hot paths (the flag is configuration, not dirty state).
    #[inline]
    pub(crate) fn set_repaint_boundary_flag(&self, is_boundary: bool) {
        with_entry!(self, entry => entry.state().flags().set_repaint_boundary(is_boundary));
    }

    /// Returns true if this node is a relayout boundary.
    ///
    /// The node's last layout recorded it
    /// ([`RenderState::compute_relayout_boundary`](crate::storage::RenderState::compute_relayout_boundary)).
    #[inline]
    pub fn is_relayout_boundary(&self) -> bool {
        with_entry!(self, entry => entry.state().is_relayout_boundary())
    }

    /// Returns the persistent parent data for this node, if set.
    ///
    /// Parent data is stored on the child's `RenderState` and persists
    /// across frames. Returns `None` if no parent data has been set yet.
    #[inline]
    pub fn parent_data(&self) -> Option<&dyn crate::parent_data::ParentData> {
        with_entry!(self, entry => entry.state().parent_data())
    }

    /// Mutable access to the persistent parent data for this node.
    ///
    /// Returns `None` if no parent data has been set yet.
    #[inline]
    pub(crate) fn parent_data_mut(&mut self) -> Option<&mut dyn crate::parent_data::ParentData> {
        with_entry!(self, entry => entry.state_mut().parent_data_mut())
    }

    /// Moves this node's parent data out, leaving it with none.
    ///
    /// The layout walk lends a child's parent data to the parent laying it out and gives it back
    /// with [`Self::set_parent_data`] when that parent's layout ends, so a pass copies none.
    #[inline]
    pub(crate) fn take_parent_data(&mut self) -> Option<Box<dyn crate::parent_data::ParentData>> {
        with_entry!(self, entry => entry.state_mut().take_parent_data())
    }

    /// Installs `data` as this node's parent data, replacing any previously
    /// stored value.
    ///
    /// Used by the deferred-insert path to seed a freshly-inserted node with
    /// the parent-data box that the build backend pre-built (e.g.
    /// `SliverMultiBoxAdaptorParentData { index: logical_index }`).  Prefer
    /// [`Self::parent_data_mut`] when the node already has parent-data and
    /// only a field needs updating.
    #[inline]
    pub(crate) fn set_parent_data(&mut self, data: Box<dyn crate::parent_data::ParentData>) {
        with_entry!(self, entry => entry.state_mut().set_parent_data(data));
    }

    /// Detaches and removes this node's persistent parent data.
    ///
    /// Returns `true` when parent data existed. Repeated calls are no-ops.
    pub(crate) fn clear_parent_data(&mut self) -> bool {
        match self {
            Self::Box(entry) => entry.state_mut().clear_parent_data(),
            Self::Sliver(entry) => entry.state_mut().clear_parent_data(),
        }
    }

    // 2B field dedup: `RenderNode::paint_bounds` was deleted. It had zero
    // call sites workspace-wide (a dead producer — the paint pipeline does
    // no bounds-based culling yet) and, once geometry moved to
    // `RenderState`, derived an *untransformed* rect that silently dropped
    // `RenderTransform`'s corner-mapped bounds. A future culling consumer
    // must reintroduce it transform-aware (apply `paint_effects().transform`
    // to the committed `RenderState` geometry), not resurrect a half-correct
    // producer.

    /// Where the view that made this node was created; unknown for a node no view made.
    #[inline]
    #[must_use]
    pub fn creation_site(&self) -> flui_foundation::CreationSite {
        with_entry!(self, entry => entry.creation_site())
    }

    /// Records where the view that made this node was created.
    #[inline]
    pub(crate) fn set_creation_site(&mut self, site: flui_foundation::CreationSite) {
        with_entry!(self, entry => entry.set_creation_site(site));
    }

    /// The stored render object's [`Inspect::kind`](flui_foundation::inspect::Inspect::kind).
    #[inline]
    pub fn kind(&self) -> &'static str {
        with_entry!(self, entry => flui_foundation::inspect::Inspect::kind(entry.render_object()))
    }

    /// [`std::any::TypeId`] of the parent-data type this node expects
    /// on each child — see [`RenderObject::child_parent_data_type_id`].
    #[inline]
    pub fn child_parent_data_type_id(&self) -> std::any::TypeId {
        with_entry!(self, entry => entry.render_object().child_parent_data_type_id())
    }

    /// Whether this node's render object requests, at its committed size, that child paint be skipped.
    ///
    /// Returns `true` when the node is fully transparent (e.g. `RenderOpacity`
    /// at alpha=0). The pipeline
    /// owner calls this before recording child fragments to avoid invisible GPU
    /// draws.
    #[inline]
    pub fn skip_paint(&self) -> bool {
        let size = self.committed_size();
        with_entry!(self, entry => entry.render_object().skip_paint(size))
    }

    /// Whether the stored render object adds input regions — see
    /// [`RenderObject::reports_input_regions`].
    #[inline]
    pub fn reports_input_regions(&self) -> bool {
        with_entry!(self, entry => entry.render_object().reports_input_regions())
    }

    /// This node's own paint effects (opacity, clip, filter, transform),
    /// resolved at its committed size.
    ///
    /// The laid-out size is resolved from
    /// [`RenderState`](crate::storage::RenderState) (geometry's sole owner)
    /// and threaded in so an alignment-relative effect reads it instead of
    /// caching its own size: box → committed `Size`; sliver → absolute paint
    /// size. See [`RenderObject::paint_effects`] for the value's purity
    /// contract — pure in `(self, size)`, no user code, safe to call outside
    /// a paint walk.
    ///
    /// Of a node that has no child and draws nothing itself ([`RenderObject::draws_itself`]) the
    /// clip alone is left: an opacity, its fade and a filter may colour or clear pixels nothing is
    /// drawn on, and a transform would be a layer around nothing.
    #[inline]
    pub fn paint_effects(&self) -> Option<crate::traits::PaintEffects> {
        let size = self.committed_size();
        if !self.children().is_empty() || self.draws_itself() {
            return with_entry!(self, entry => entry.render_object().paint_effects(size));
        }
        let clip = with_entry!(self, entry => entry.render_object().paint_effects(size))?.clip?;
        Some(crate::traits::PaintEffects::NONE.with_clip(clip))
    }

    /// How far this node's whole drawing is shown from where it lies, at its committed size
    /// ([`RenderObject::own_move`]). An answer that is not finite is no move.
    #[inline]
    pub(crate) fn own_move(&self) -> Option<flui_foundation::geometry::Offset> {
        let size = self.laid_out_size()?;
        with_entry!(self, entry => entry.render_object().own_move(size)).filter(|by| by.is_finite())
    }

    /// Whether the picture of the node is that of its children ([`RenderObject::only_holds_children`]).
    pub(crate) fn only_holds_children(&self) -> bool {
        with_entry!(self, entry => entry.render_object().only_holds_children())
    }

    fn draws_itself(&self) -> bool {
        with_entry!(self, entry => entry.render_object().draws_itself())
    }

    /// The size the paint hooks are asked at: that of the last layout, zero before the first.
    fn committed_size(&self) -> flui_foundation::geometry::Size {
        match self {
            Self::Box(entry) => entry.state().geometry().unwrap_or_default(),
            Self::Sliver(entry) => entry.state().absolute_paint_size(),
        }
    }

    /// This node's committed laid-out size, or `None` before its first layout.
    ///
    /// Box → committed `Size`. Sliver → absolute paint size, which needs **both**
    /// a committed geometry and committed constraints; `absolute_paint_size`
    /// silently returns `Size::ZERO` when either is missing, so the presence
    /// check happens here instead.
    #[inline]
    pub fn laid_out_size(&self) -> Option<flui_foundation::geometry::Size> {
        match self {
            Self::Box(entry) => entry.state().geometry(),
            Self::Sliver(entry) => {
                let state = entry.state();
                (state.geometry().is_some() && state.constraints().is_some())
                    .then(|| state.absolute_paint_size())
            }
        }
    }

    /// The mapping from child `child`'s local space, offset by `child_offset`,
    /// into this node's local space, as this node draws it: a layer is drawn on the plane of the
    /// one around it and keeps no depth for it, so the step is the map the object's matrix makes
    /// of the plane ([`Matrix4::flattened`](flui_foundation::geometry::Matrix4::flattened),
    /// ADR-0437).
    ///
    /// Private to the tree: the transform a sliver placed the child under is not in it, and
    /// [`RenderTree::child_step`](super::RenderTree) composes both.
    ///
    /// `None` when this node has **not been laid out**, and the caller must not
    /// treat that as "no transform": a size-dependent object (a `FittedBox`, a
    /// rotation about its centre, a `RenderFractionalTranslation`, a `RenderFlow`)
    /// produces a *different, plausible-looking* matrix at `Size::ZERO`.
    /// Substituting zero here made [`PipelineOwner::transform_to`] quietly wrong
    /// before the first layout (ADR-0021). Callers must have a size; the
    /// accessor refuses rather than inventing one.
    ///
    /// Forwards to
    /// [`crate::traits::RenderObject::apply_paint_transform`].
    ///
    /// [`PipelineOwner::transform_to`]: crate::pipeline::PipelineOwner::transform_to
    #[inline]
    #[must_use]
    pub(super) fn paint_step(
        &self,
        child: usize,
        child_offset: flui_foundation::geometry::Offset,
    ) -> Option<flui_foundation::geometry::Matrix4> {
        let size = self.laid_out_size()?;
        let mut step = flui_foundation::geometry::Matrix4::IDENTITY;
        with_entry!(self, entry => entry
            .render_object()
            .apply_paint_transform(child, child_offset, size, &mut step));
        Some(step.flattened())
    }

    /// Whether a sliver placed this node under a transform, which the tree holds.
    #[inline]
    pub(crate) fn is_placed_under_transform(&self) -> bool {
        with_entry!(self, entry => entry
            .state()
            .flags()
            .contains(crate::storage::flags::RenderFlags::PLACED_UNDER_TRANSFORM))
    }

    /// Says whether the tree holds a transform this node is placed under. The tree's record of
    /// them ([`ChildTransforms`](super::ChildTransforms)) is the only writer.
    pub(super) fn set_placed_under_transform(&self, placed: bool) {
        use crate::storage::flags::RenderFlags;
        with_entry!(self, entry => if placed {
            entry.state().flags().set(RenderFlags::PLACED_UNDER_TRANSFORM);
        } else {
            entry.state().flags().remove(RenderFlags::PLACED_UNDER_TRANSFORM);
        });
    }

    /// Records this node's paint fragment through the protocol blanket.
    ///
    /// The node's laid-out paint size is resolved from
    /// [`RenderState`](crate::storage::RenderState) (geometry's sole
    /// owner) and threaded into `paint_raw` so the render object reads
    /// `ctx.size()` instead of caching its own `size` field (2B field
    /// dedup). Box → committed `Size`; sliver → absolute paint size.
    #[inline]
    pub(crate) fn paint_raw(
        &self,
        recorder: &mut crate::context::FragmentRecorder,
        text: crate::pipeline::TextSource<'_>,
        child_count: usize,
    ) {
        match self {
            Self::Box(entry) => {
                let size = entry
                    .state()
                    .geometry()
                    .unwrap_or(flui_foundation::geometry::Size::ZERO);
                entry
                    .render_object()
                    .paint_raw(recorder, text, child_count, size);
            }
            Self::Sliver(entry) => {
                let size = entry.state().absolute_paint_size();
                entry
                    .render_object()
                    .paint_raw(recorder, text, child_count, size);
            }
        }
    }

    /// Returns this node's parent-relative offset.
    #[inline]
    pub fn offset(&self) -> flui_foundation::geometry::Offset {
        with_entry!(self, entry => entry.state().offset())
    }

    /// The offset `parent`'s layout starts this child from, see
    /// `RenderState::offset_placed_by`.
    #[inline]
    pub(crate) fn offset_placed_by(
        &self,
        parent: flui_foundation::RenderId,
    ) -> flui_foundation::geometry::Offset {
        with_entry!(self, entry => entry.state().offset_placed_by(parent))
    }

    /// Whether another parent than `parent` placed this node last, see
    /// `RenderState::is_placed_by_another`.
    #[inline]
    pub(crate) fn is_placed_by_another(&self, parent: flui_foundation::RenderId) -> bool {
        with_entry!(self, entry => entry.state().is_placed_by_another(parent))
    }

    /// Sets this node's parent-relative offset.
    #[inline]
    pub(crate) fn set_offset(&self, offset: flui_foundation::geometry::Offset) {
        with_entry!(self, entry => entry.state().set_offset(offset));
    }

    /// This node's current layout generation — see
    /// `RenderState::layout_generation`.
    #[inline]
    pub fn layout_generation(&self) -> u32 {
        with_entry!(self, entry => entry.state().layout_generation())
    }

    /// Advance to a fresh layout generation and return it — see
    /// `RenderState::advance_layout_generation` for why this belongs at the
    /// commit rather than at layout entry.
    #[inline]
    pub(crate) fn advance_layout_generation(&self) -> u32 {
        with_entry!(self, entry => entry.state().advance_layout_generation())
    }

    /// Record that `parent` laid this node out during its `parent_generation`
    /// pass — see `RenderState::set_placed_by` for why both halves are stored.
    #[inline]
    pub(crate) fn set_placed_by(&self, parent: flui_foundation::RenderId, parent_generation: u32) {
        with_entry!(self, entry => entry.state().set_placed_by(parent, parent_generation));
    }

    /// Records that `parent` left this node out of its `parent_generation` pass.
    #[inline]
    pub(crate) fn set_left_out_by(
        &self,
        parent: flui_foundation::RenderId,
        parent_generation: u32,
    ) {
        with_entry!(self, entry => entry.state().set_left_out_by(parent, parent_generation));
    }

    /// Whether this node was laid out as a child during the parent's current
    /// pass — see `RenderState::was_placed_by`.
    #[inline]
    pub fn was_placed_by(&self, parent: flui_foundation::RenderId, parent_generation: u32) -> bool {
        with_entry!(self, entry => entry.state().was_placed_by(parent, parent_generation))
    }

    /// Reads the cached `HIT_TEST_STAYS_IN_SIZE` storage flag without calling
    /// into the render object (safe to invoke outside panic containment).
    #[inline]
    pub(crate) fn hit_test_stays_in_size_flag(&self) -> bool {
        with_entry!(self, entry => entry
            .state()
            .flags()
            .contains(crate::storage::flags::RenderFlags::HIT_TEST_STAYS_IN_SIZE))
    }

    /// Whether this node's render object is hit only inside its own laid-out
    /// size (`RenderObject::hit_test_stays_in_size`), which the hit-test walk
    /// holds it to (ADR-0440).
    #[inline]
    pub(crate) fn hit_test_stays_in_size(&self) -> bool {
        with_entry!(self, entry => {
            let flag = entry
                .state()
                .flags()
                .contains(crate::storage::flags::RenderFlags::HIT_TEST_STAYS_IN_SIZE);
            debug_assert_eq!(
                flag,
                entry.render_object().hit_test_stays_in_size(),
                "BUG: HIT_TEST_STAYS_IN_SIZE flag disagreed with RenderObject::hit_test_stays_in_size()"
            );
            flag
        })
    }

    /// Records whether every child of this node that the layout did not leave out was laid out by the layout
    /// being committed and is hit only inside its own size
    /// (`RenderFlags::CHILDREN_STAY_IN_SIZE`). The box walk alone reads it; a child a sliver placed
    /// under a transform is hit where the transform puts it.
    #[inline]
    pub(crate) fn set_children_stay_in_size(&self, stay: bool) {
        use crate::storage::flags::RenderFlags;
        with_entry!(self, entry => if stay {
            entry.state().flags().set(RenderFlags::CHILDREN_STAY_IN_SIZE);
        } else {
            entry.state().flags().remove(RenderFlags::CHILDREN_STAY_IN_SIZE);
        });
    }

    /// The handlers this node's entry of a hit path carries
    /// ([`RenderObject::targets`]).
    pub(crate) fn targets(&self) -> crate::layout::Targets {
        with_entry!(self, entry => entry.render_object().targets())
    }

    /// Whether this node's last committed layout laid out every child that it did not leave out, and
    /// each is hit only inside its own size. It describes that layout, so a
    /// reader checks [`Self::needs_layout`] too.
    #[inline]
    pub(crate) fn children_stay_in_size(&self) -> bool {
        with_entry!(self, entry => entry
            .state()
            .flags()
            .contains(crate::storage::flags::RenderFlags::CHILDREN_STAY_IN_SIZE))
    }

    /// Returns the size for Box protocol nodes (None for Sliver nodes).
    pub fn size(&self) -> Option<flui_foundation::geometry::Size> {
        match self {
            Self::Box(entry) => entry.state().geometry(),
            Self::Sliver(_) => None,
        }
    }

    /// Returns the geometry for this node (Size for Box, SliverGeometry for
    /// Sliver).
    pub fn geometry_box(&self) -> Option<flui_foundation::geometry::Size> {
        self.as_box().and_then(|entry| entry.state().geometry())
    }

    /// Returns the sliver geometry for Sliver protocol nodes (None for Box
    /// nodes).
    pub fn geometry_sliver(&self) -> Option<crate::constraints::SliverGeometry> {
        self.as_sliver().and_then(|entry| entry.state().geometry())
    }

    /// Downcasts this node's render object to a concrete type `T`, regardless
    /// of protocol (Box or Sliver). Returns `None` if the stored object is not
    /// a `T`.
    ///
    /// [`PipelineOwner::update_render_object`](crate::pipeline::PipelineOwner::update_render_object)
    /// lends it to an update this way and applies the impact the update returns.
    pub(crate) fn downcast_render_object_mut<T: std::any::Any>(&mut self) -> Option<&mut T> {
        with_entry!(self, entry => {
            let object: &mut dyn std::any::Any = entry.try_render_object_mut()?;
            object.downcast_mut::<T>()
        })
    }

    /// Downcasts this node's render object to a concrete type `T` for reading:
    /// a read of the live render object's own state (a lazy sliver's item
    /// count, a configuration knob) without checking the node out mutably.
    /// Returns `None` if the render object is another type or currently
    /// checked out for an unborrowed update.
    pub fn downcast_render_object<T: std::any::Any>(&self) -> Option<&T> {
        with_entry!(self, entry => {
            let object: &dyn std::any::Any = entry.try_render_object()?;
            object.downcast_ref::<T>()
        })
    }

    /// Checks out this node's render object when it is live and its type is
    /// `type_id`, leaving the entry's slot empty until
    /// [`restore_render_object`](Self::restore_render_object) returns it. Leaves
    /// the entry untouched and returns `None` if the render object is another
    /// type or already checked out.
    ///
    /// The type comes as a value, so this is compiled once, whatever render
    /// object type a caller checks out.
    pub(crate) fn checkout_render_object(
        &mut self,
        type_id: std::any::TypeId,
    ) -> Option<CheckedOutObject> {
        match self {
            Self::Box(entry) => {
                let object: &dyn std::any::Any = entry.try_render_object()?;
                if object.type_id() != type_id {
                    return None;
                }
                entry.take_render_object().map(CheckedOutObject::Box)
            }
            Self::Sliver(entry) => {
                let object: &dyn std::any::Any = entry.try_render_object()?;
                if object.type_id() != type_id {
                    return None;
                }
                entry.take_render_object().map(CheckedOutObject::Sliver)
            }
        }
    }

    /// Restores a checked-out render object to this node. Returns `None` on
    /// normal restore, or `Some(leftover)` if the protocol does not match or
    /// the slot was already occupied so the caller can drop it outside the
    /// pipeline borrow.
    pub(crate) fn restore_render_object(
        &mut self,
        object: CheckedOutObject,
    ) -> Option<CheckedOutObject> {
        match (self, object) {
            (Self::Box(entry), CheckedOutObject::Box(obj)) => {
                entry.restore_render_object(obj).map(CheckedOutObject::Box)
            }
            (Self::Sliver(entry), CheckedOutObject::Sliver(obj)) => entry
                .restore_render_object(obj)
                .map(CheckedOutObject::Sliver),
            (_, object) => Some(object),
        }
    }

    /// Clears the needs_paint flag.
    #[inline]
    pub(crate) fn clear_needs_paint(&self) {
        with_entry!(self, entry => entry.state().clear_needs_paint());
    }

    /// Clears the composited-layer-update flag.
    #[inline]
    pub(crate) fn clear_needs_composited_layer_update(&self) {
        with_entry!(self, entry => entry.state().clear_needs_composited_layer_update());
    }

    /// Clears the needs_layout flag.
    #[inline]
    pub(crate) fn clear_needs_layout(&self) {
        with_entry!(self, entry => entry.state().clear_needs_layout());
    }

    /// Reads the `WAS_REPAINT_BOUNDARY` storage flag.
    ///
    /// Set by the paint phase after a node was painted as a repaint
    /// boundary: with `IS_REPAINT_BOUNDARY`, it holds output of its own that a
    /// repaint or a layer update can stop at.
    #[inline]
    pub fn was_repaint_boundary(&self) -> bool {
        with_entry!(self, entry => entry.state().flags().was_repaint_boundary())
    }

    /// Writes the `WAS_REPAINT_BOUNDARY` storage flag.
    ///
    /// Called by the paint phase before a node paints, so the paint marks that
    /// follow know which boundaries hold output of their own.
    #[inline]
    pub(crate) fn set_was_repaint_boundary(&self, was_boundary: bool) {
        with_entry!(self, entry => entry.state().flags().set_was_repaint_boundary(was_boundary));
    }
}

/// A render object temporarily checked out from its [`RenderNode`] slot so an
/// update or unmount hook can run without holding the [`PipelineCell`](crate::pipeline::PipelineCell)
/// borrow.
pub(crate) enum CheckedOutObject {
    Box(Box<dyn RenderObject<BoxProtocol>>),
    Sliver(Box<dyn RenderObject<SliverProtocol>>),
}

impl CheckedOutObject {
    /// The checked-out render object, for a caller to downcast to its type.
    pub(crate) fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        match self {
            Self::Box(object) => object.as_mut(),
            Self::Sliver(object) => object.as_mut(),
        }
    }
}

/// What a node leaves behind when it goes out of the tree: the render object
/// and any parent data, the values whose destructors are the application's
/// code. They drop in this order, once the caller's own records are in order;
/// the rest of the node went with its slot.
#[must_use = "dropping it runs the application's destructors"]
pub(crate) struct RemovedNode {
    object: Option<CheckedOutObject>,
    #[expect(dead_code, reason = "held for its destructor")]
    parent_data: Option<Box<dyn crate::parent_data::ParentData>>,
}

impl RemovedNode {
    /// What the render object calls itself; "render object" when it was checked out as its node
    /// left.
    pub(crate) fn kind(&self) -> &'static str {
        match &self.object {
            Some(CheckedOutObject::Box(object)) => object.kind(),
            Some(CheckedOutObject::Sliver(object)) => object.kind(),
            None => "render object",
        }
    }
}

impl std::fmt::Debug for RemovedNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemovedNode").finish_non_exhaustive()
    }
}

impl RenderNode {
    /// Takes out what must outlive the node's slot, which leaves nothing in
    /// the node whose destructor is not this crate's own.
    pub(super) fn take_remains(&mut self) -> RemovedNode {
        let object = match self {
            Self::Box(entry) => entry.take_render_object().map(CheckedOutObject::Box),
            Self::Sliver(entry) => entry.take_render_object().map(CheckedOutObject::Sliver),
        };
        RemovedNode {
            object,
            parent_data: self.take_parent_data(),
        }
    }
}
