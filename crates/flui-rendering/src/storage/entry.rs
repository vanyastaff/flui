//! `RenderEntry` -- protocol-specific render-node storage.
//!
//! This module provides `RenderEntry<P>`, which stores a render object along
//! with its protocol-specific state and tree links. This is the internal
//! storage unit that gets wrapped by the `RenderNode` enum for heterogeneous
//! tree storage.
//!
//! # Single-writer ownership (no lock around the trait object)
//!
//! The render object is owned by plain value (`Box<dyn RenderObject<P>>`),
//! not wrapped in a lock. Mutable access goes through `&mut self`, which the
//! pipeline obtains via `&mut RenderTree` at phase boundaries (Build / Layout
//! / Paint). There is no `RwLock<Box<dyn RenderObject<P>>>`:
//! single-writer-per-frame discipline is enforced by Rust's
//! borrow checker on `&mut RenderTree`, which is the single-threaded
//! pipeline invariant.
//!
//! Pipeline bookkeeping bits (for example `WAS_REPAINT_BOUNDARY`) live on
//! `RenderState<P>::flags` (`crates/flui-rendering/src/storage/flags.rs`), a
//! `Cell`, and are flipped without touching the trait surface.

use std::fmt::Debug;

use flui_foundation::RenderId;

use super::{links::NodeLinks, state::RenderState};
use crate::pipeline::handle::AttachmentEpoch;
use crate::protocol::{LazyHostRecord, LeafLayoutContext, Protocol, RenderObject};

#[cfg(target_pointer_width = "64")]
const _: () = assert!(
    size_of::<AttachmentState>() == size_of::<crate::pipeline::LocalRenderInvalidationHandle>()
        && size_of::<AttachmentState>() == 24
);

/// Where a node stands in its attachment to a pipeline owner. The handle
/// that lets the node's own object mark it dirty lives in the attached
/// state and carries the attachment's epoch, so it exists exactly while the
/// node is attached, and the unattached states fit beside the handle's
/// non-null pointer: the whole state is the handle's size, 24 bytes on a
/// 64-bit target.
#[derive(Debug)]
enum AttachmentState {
    Unattached(UnattachedNode),
    Attached {
        invalidation: crate::pipeline::LocalRenderInvalidationHandle,
    },
}

/// A node outside an attached interval.
#[derive(Debug, Clone, Copy)]
enum UnattachedNode {
    /// Never attached, or detached after the interval it names.
    Detached(Option<AttachmentEpoch>),
    /// Leaving the interval it names: admission withdrawn, cleanup running.
    Detaching(AttachmentEpoch),
}

impl AttachmentState {
    const NEW: Self = Self::Unattached(UnattachedNode::Detached(None));

    fn next_epoch(&self) -> Option<AttachmentEpoch> {
        match *self {
            Self::Unattached(UnattachedNode::Detached(None)) => Some(AttachmentEpoch::FIRST),
            Self::Unattached(UnattachedNode::Detached(Some(previous))) => Some(previous.next()),
            Self::Attached { .. } | Self::Unattached(UnattachedNode::Detaching(_)) => None,
        }
    }

    fn epoch(&self) -> Option<AttachmentEpoch> {
        match *self {
            Self::Attached { ref invalidation } => Some(invalidation.epoch()),
            Self::Unattached(_) => None,
        }
    }

    fn is_detached_after(&self, epoch: AttachmentEpoch) -> bool {
        matches!(
            *self,
            Self::Unattached(UnattachedNode::Detached(Some(previous))) if previous == epoch
        )
    }

    /// Moves an attached node to detaching and withdraws its handle's
    /// admission. Calls no user code. Returns `false`, unchanged, when the
    /// node was not attached.
    fn begin_detachment(&mut self) -> bool {
        let Some(epoch) = self.epoch() else {
            return false;
        };
        let detaching = Self::Unattached(UnattachedNode::Detaching(epoch));
        if let Self::Attached { invalidation, .. } = std::mem::replace(self, detaching) {
            invalidation.withdraw();
        }
        true
    }

    /// Moves a detaching node to detached. Returns `false`, unchanged, when
    /// the node was not detaching.
    fn end_detachment(&mut self) -> bool {
        let Self::Unattached(UnattachedNode::Detaching(epoch)) = *self else {
            return false;
        };
        *self = Self::Unattached(UnattachedNode::Detached(Some(epoch)));
        true
    }

    fn invalidation(&self) -> Option<&crate::pipeline::LocalRenderInvalidationHandle> {
        match self {
            Self::Attached { invalidation, .. } => Some(invalidation),
            Self::Unattached(_) => None,
        }
    }
}

/// Protocol-specific render entry.
///
/// This is the internal storage unit for a render object in the tree.
/// Each entry contains:
/// - The render object itself (owned by value -- mutation discipline is
///   enforced by `&mut self` access from the pipeline holding `&mut
///   RenderTree`)
/// - Protocol-specific state (geometry, constraints, flags)
/// - Tree structure links (parent, children, depth)
///
/// # Type Parameters
///
/// - `P`: The protocol (BoxProtocol or SliverProtocol)
///
/// # Mutation discipline
///
/// The render object is owned plainly; there is no interior mutability on
/// the storage type. Pipeline phases obtain mutable access by holding `&mut
/// RenderTree` (the owner's own, never lent outside the crate) for the duration of
/// the phase. Re-entrant access from a parent to a child during layout goes
/// through the pipeline's `SubtreeArena`. State bits that
/// only need to be flipped (e.g. `WAS_REPAINT_BOUNDARY` written by the paint
/// phase) live on `RenderState<P>::flags`, a `Cell`, so flipping one takes
/// no lock.
pub struct RenderEntry<P: Protocol> {
    /// The render object. Owned by value; mutation via `&mut self`.
    render_object: Option<Box<dyn RenderObject<P>>>,

    /// Protocol-specific state (geometry, constraints, flags).
    state: RenderState<P>,

    /// Tree structure links (parent, children, depth).
    links: NodeLinks,

    /// Exact interval in which this node is attached to its pipeline owner.
    /// Kept outside `RenderState`: attachment is storage lifecycle, not
    /// protocol geometry or per-frame state.
    attachment: AttachmentState,

    /// Where the view that made this node was created; unknown for a node no view made.
    site: flui_foundation::CreationSite,
}

impl<P: Protocol> Drop for RenderEntry<P> {
    fn drop(&mut self) {
        self.attachment.begin_detachment();
        // The render object before its parent data. A destructor that panics
        // while the thread is already unwinding aborts, as in std (ADR-0281).
        let object = self.render_object.take();
        let parent_data = self.state.take_parent_data();
        drop(object);
        drop(parent_data);
    }
}

impl<P: Protocol> Debug for RenderEntry<P>
where
    P::Geometry: Debug,
    P::Constraints: Debug,
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderEntry")
            .field("state", &self.state)
            .field("links", &self.links)
            .finish_non_exhaustive()
    }
}

// ============================================================================
// CONSTRUCTION
// ============================================================================

impl<P: Protocol> RenderEntry<P> {
    /// Creates a new render entry with the given render object.
    ///
    /// The entry starts with:
    /// - Default state (needs_layout = true, needs_paint = true)
    /// - No parent (root node)
    /// - No children
    /// - Depth 0
    #[must_use]
    pub fn new(render_object: Box<dyn RenderObject<P>>) -> Self {
        let state = RenderState::new();
        if render_object.hit_test_stays_in_size() {
            state
                .flags()
                .set(crate::storage::flags::RenderFlags::HIT_TEST_STAYS_IN_SIZE);
        }
        Self {
            render_object: Some(render_object),
            state,
            links: NodeLinks::new(),
            attachment: AttachmentState::NEW,
            site: flui_foundation::CreationSite::unknown(),
        }
    }

    pub(crate) fn next_attachment_epoch(&self) -> Option<AttachmentEpoch> {
        self.attachment.next_epoch()
    }

    pub(crate) fn begin_attachment(
        &mut self,
        handle: crate::pipeline::LocalRenderInvalidationHandle,
    ) -> bool {
        if self.attachment.next_epoch() != Some(handle.epoch()) {
            return false;
        }
        self.attachment = AttachmentState::Attached {
            invalidation: handle,
        };
        true
    }

    /// Withdraw admission without calling user code. The whole selected batch
    /// enters this state before its first parent-data or render-object cleanup.
    pub(crate) fn begin_detachment(&mut self) -> bool {
        self.attachment.begin_detachment()
    }

    pub(crate) fn end_attachment(&mut self) -> bool {
        self.attachment.end_detachment()
    }

    pub(crate) fn local_invalidation(
        &self,
    ) -> Option<crate::pipeline::LocalRenderInvalidationHandle> {
        self.attachment.invalidation().cloned()
    }

    pub(crate) fn is_attached_for(&self, epoch: AttachmentEpoch) -> bool {
        self.attachment.epoch() == Some(epoch)
    }

    pub(crate) fn attachment_epoch(&self) -> Option<AttachmentEpoch> {
        self.attachment.epoch()
    }

    pub(crate) fn is_detached_after(&self, epoch: AttachmentEpoch) -> bool {
        self.attachment.is_detached_after(epoch)
    }
}

// ============================================================================
// RENDER OBJECT ACCESS
// ============================================================================

impl<P: Protocol> RenderEntry<P> {
    /// Returns an immutable reference to the render object, or `None` while
    /// checked out for an unborrowed update.
    #[inline]
    pub(crate) fn try_render_object(&self) -> Option<&dyn RenderObject<P>> {
        self.render_object.as_deref()
    }

    /// Returns a mutable reference to the render object, or `None` while
    /// checked out for an unborrowed update.
    #[inline]
    pub(crate) fn try_render_object_mut(&mut self) -> Option<&mut dyn RenderObject<P>> {
        self.render_object.as_deref_mut()
    }

    /// Checks out the render object from this entry, leaving the slot empty
    /// until [`restore_render_object`](Self::restore_render_object) returns it.
    #[inline]
    pub(crate) fn take_render_object(&mut self) -> Option<Box<dyn RenderObject<P>>> {
        self.render_object.take()
    }

    /// Returns a checked-out render object to this entry. Returns `Some(prev)`
    /// only if another render object was already present.
    #[inline]
    pub(crate) fn restore_render_object(
        &mut self,
        object: Box<dyn RenderObject<P>>,
    ) -> Option<Box<dyn RenderObject<P>>> {
        self.render_object.replace(object)
    }

    /// Returns an immutable reference to the render object.
    ///
    /// Always succeeds. No locking; the borrow checker enforces that no
    /// concurrent `&mut` access exists.
    #[inline]
    pub fn render_object(&self) -> &dyn RenderObject<P> {
        self.render_object
            .as_deref()
            .expect("BUG: a live render entry owns its render object")
    }

    /// Returns a mutable reference to the render object.
    ///
    /// Requires `&mut self`. Pipeline phases obtain this via `&mut RenderTree`
    /// (the owner's own, never lent outside the crate) for the duration of
    /// the phase.
    /// Parent-to-child re-entrant mutation during layout goes through the
    /// pipeline's `SubtreeArena`.
    #[inline]
    pub fn render_object_mut(&mut self) -> &mut dyn RenderObject<P> {
        self.render_object
            .as_deref_mut()
            .expect("BUG: a live render entry owns its render object")
    }

    /// Whether the render object is an `R` whose size and alignment, as the vtable it holds
    /// states them, are `R`'s as the calling image compiled it (ADR-0394 §2).
    pub(crate) fn holds_render_object_of<R: RenderObject<P>>(&self) -> bool {
        let object = self.render_object();
        let erased: &dyn std::any::Any = object;
        erased.is::<R>()
            && size_of_val(object) == size_of::<R>()
            && align_of_val(object) == align_of::<R>()
    }

    /// Moves the render object behind the vtable of `R` as the calling image compiled it, when
    /// [`holds_render_object_of`](Self::holds_render_object_of) `R`. Returns whether it moved;
    /// the render object is left untouched otherwise.
    pub(crate) fn rebox_render_object<R: RenderObject<P>>(&mut self) -> bool {
        if !self.holds_render_object_of::<R>() {
            return false;
        }
        let erased: Box<dyn std::any::Any> = self
            .render_object
            .take()
            .expect("BUG: a live render entry owns its render object");
        let Ok(object) = erased.downcast::<R>() else {
            unreachable!("BUG: the TypeId was compared above")
        };
        self.render_object = Some(object);
        true
    }
}

// ============================================================================
// STATE ACCESS
// ============================================================================

impl<P: Protocol> RenderEntry<P> {
    /// Where the view that made this node was created.
    #[inline]
    #[must_use]
    pub fn creation_site(&self) -> flui_foundation::CreationSite {
        self.site
    }

    /// Records where the view that made this node was created.
    #[inline]
    pub fn set_creation_site(&mut self, site: flui_foundation::CreationSite) {
        self.site = site;
    }

    /// Returns a reference to the render state.
    #[inline]
    pub fn state(&self) -> &RenderState<P> {
        &self.state
    }

    /// Returns a mutable reference to the render state.
    #[inline]
    pub fn state_mut(&mut self) -> &mut RenderState<P> {
        &mut self.state
    }

    // Convenience methods for common state operations

    /// Returns true if layout is needed.
    #[inline]
    pub fn needs_layout(&self) -> bool {
        self.state.needs_layout()
    }

    /// Returns true if paint is needed.
    #[inline]
    pub fn needs_paint(&self) -> bool {
        self.state.needs_paint()
    }

    // NOTE: mark_needs_layout() and mark_needs_paint() removed from RenderEntry.
    // These methods require element_id and tree access for dirty propagation.
    // They should be called through RenderTree or PipelineOwner instead.
}

// ============================================================================
// LINKS ACCESS
// ============================================================================

impl<P: Protocol> RenderEntry<P> {
    /// Returns a reference to the tree links.
    #[inline]
    pub fn links(&self) -> &NodeLinks {
        &self.links
    }

    /// Returns a mutable reference to the tree links.
    #[inline]
    pub(crate) fn links_mut(&mut self) -> &mut NodeLinks {
        &mut self.links
    }

    // Convenience methods for common link operations

    /// Returns the children IDs.
    #[inline]
    pub fn children(&self) -> &[RenderId] {
        self.links.children()
    }

    /// Returns the depth in the tree.
    #[inline]
    pub fn depth(&self) -> u16 {
        self.links.depth()
    }

    /// Returns the number of children.
    #[inline]
    pub fn child_count(&self) -> usize {
        self.links.child_count()
    }
}

// ============================================================================
// LAYOUT
// ============================================================================

impl<P: Protocol> RenderEntry<P> {
    /// Lays out this entry alone, as a node without children.
    ///
    /// An object that takes children sees none (`ctx.child_count() == 0`) and sizes itself as it
    /// does when empty, which is the wrong size for one that has them: such a node is laid out by
    /// `PipelineOwner::layout_dirty_root`.
    ///
    /// A panic of the object comes back as [`crate::error::RenderError::Poisoned`], and an error
    /// it returns comes back as it is. In both cases the geometry of the last layout stays and
    /// `NEEDS_LAYOUT` stays set, so the pipeline tries again.
    ///
    /// Returns the computed geometry on success.
    pub fn layout_leaf_only(
        &mut self,
        constraints: P::Constraints,
        text: crate::pipeline::TextSource<'_>,
        has_parent: bool,
    ) -> crate::error::RenderResult<P::Geometry>
    where
        P::Geometry: Clone,
        P::Constraints: Clone,
    {
        let mut dry_cache_invalidated = false;
        let mut provisional = false;
        self.layout_leaf_only_tracking(
            constraints,
            text,
            has_parent,
            None,
            &mut dry_cache_invalidated,
            &mut provisional,
        )
    }

    /// Runs leaf layout like [`Self::layout_leaf_only`] and sets
    /// `dry_cache_invalidated` / `provisional` when the node signalled them.
    /// `lazy_host` is the walk's record of a node that asks for children; `None` outside a walk.
    pub(crate) fn layout_leaf_only_tracking(
        &mut self,
        constraints: P::Constraints,
        text: crate::pipeline::TextSource<'_>,
        has_parent: bool,
        lazy_host: Option<LazyHostRecord<'_>>,
        dry_cache_invalidated: &mut bool,
        provisional: &mut bool,
    ) -> crate::error::RenderResult<P::Geometry>
    where
        P::Geometry: Clone,
        P::Constraints: Clone,
    {
        // Capture the kind BEFORE the &mut reborrow -- a shared
        // borrow against `&*self.render_object` cannot coexist with the
        // &mut needed inside the unwind closure, so we read the name
        // upfront and let it outlive the closure.
        let kind = self.render_object().kind();

        // SAFETY of AssertUnwindSafe: the render object's internal state
        // is opaque to us. If it panics, we treat the state as torn and
        // surface RenderError::Poisoned -- callers are required to drop
        // or replace the node before reusing it. The pipeline-side state
        // (geometry / constraints / flags) on `self.state` is not touched
        // before the panic site, so the render tree stays consistent.
        let render_object = self
            .render_object
            .as_deref_mut()
            .expect("BUG: a live render entry owns its render object");
        let mut leaf = LeafLayoutContext::<P>::new(constraints.clone(), text, lazy_host);
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0287: a leaf's perform_layout runs contained; a panic poisons the node"
        )]
        let unwind_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            render_object.perform_layout_raw(P::erase_leaf(&mut leaf))
        }));
        if leaf.dry_cache_invalidated() {
            self.state.clear_dry_layout_cache();
            *dry_cache_invalidated = true;
        }
        if leaf.provisional() {
            *provisional = true;
        }
        let geometry = match unwind_result {
            Ok(laid_out) => laid_out?,
            Err(payload) => {
                return Err(crate::error::RenderError::poisoned_by_layout_panic(
                    kind, payload,
                ));
            }
        };

        // Update state -- only on the success path. On panic, state remains
        // untouched and NEEDS_LAYOUT stays set so a retry is possible.
        P::validate_layout_output(kind, &constraints, &geometry)?;
        P::debug_assert_layout_output(&constraints, &geometry);
        // A leaf reads no child, so its pass reads no stand-in: a node that
        // lost the children a degraded pass read is healthy again here.
        self.state.record_committed_layout(false);
        self.state.set_geometry(geometry.clone());
        self.state.set_constraints(constraints);
        // It has no child to stamp; the semantics pass reads from the generation that
        // what the node describes may have changed.
        self.state.advance_layout_generation();

        P::bootstrap_relayout_boundary(&self.state, has_parent);

        self.state.clear_needs_layout();

        Ok(geometry)
    }
}
