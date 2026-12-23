//! `RenderSubtreeAnchor` — a transparent proxy that publishes **its own
//! `RenderId`** while it is mounted.
//!
//! # What problem this solves
//!
//! A `RenderId` names a node's coordinate space. Code outside the render tree —
//! a routing layer, an overlay controller — often needs to say *"measure this
//! subtree relative to that one"* (`PipelineOwner::transform_to`,
//! `PipelineOwner::box_size`), and so needs a **stable, addressable render node**
//! at the root of a subtree it owns.
//!
//! Nothing else in the framework can hand that out:
//!
//! * A `RenderId` exists only for a render-object element; a stateful view owns
//!   none.
//! * `BuildContext::find_render_object()` walks strict **ancestors**, so a view
//!   can never learn the id of the subtree *below* it.
//! * A `GlobalKey` on a `RepaintBoundary` would work, but it costs a registry
//!   lookup, a keyed element and a repaint boundary that is not otherwise needed.
//!
//! The first — and only — lifecycle hook where a render object's own id is
//! guaranteed is [`RenderBox::attach`], which receives a [`LocalRenderInvalidationHandle`]
//! carrying it. [`RenderBox::detach`] is its exact mirror. So this object
//! publishes on `attach` and clears on `detach`: mount-driven, no key, no element
//! walk, nothing acquired during build / layout / paint.
//!
//! # It is transparent
//!
//! Layout, paint, hit-test, intrinsics and baselines pass straight through to the
//! single child. Unlike a regular proxy box, the anchor adds no bounds gate of
//! its own: a transformed child that paints outside the anchor's layout bounds
//! remains hittable there, just as it was before the identity node was inserted.
//! This object is not a repaint boundary and does not force compositing. Its only
//! effect is to exist, so that something above it has a `RenderId` to point at.
//! It is the narrower object: identity without the compositing side effect.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Size};
use flui_rendering::pipeline::LocalRenderInvalidationHandle;

use flui_foundation::RenderId;
use flui_rendering::{
    constraints::SliverGeometry,
    context::{
        BoxHitTestContext, BoxLayoutContext, PaintContext, SliverHitTestContext,
        SliverLayoutContext,
    },
    parent_data::{BoxParentData, SliverPhysicalParentData},
    traits::{RenderBox, RenderSliver},
};

use crate::sliver::pass_through;

/// The cell a [`RenderSubtreeAnchor`] publishes its `RenderId` into.
///
/// Cloneable and `'static`: the owner keeps a clone, the render object keeps a
/// clone, and they name the same slot. `None` before the first `attach` and after
/// `detach`, which is what makes a stale handle **inert rather than wrong** — a
/// caller cannot resolve the id of a subtree that has left the tree.
///
/// The slot is owner-thread state (ADR-0323 §1): the element and its render
/// object live on one UI thread, so the anchor is `Rc` and neither `Send` nor
/// `Sync`. [`get`](Self::get) copies the id out (`RenderId` is `Copy`).
#[derive(Clone, Default)]
pub struct SubtreeAnchor {
    published: Rc<Cell<Option<RenderId>>>,
}

impl SubtreeAnchor {
    /// An anchor naming nothing yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The anchored subtree's root `RenderId`, or `None` when it is not mounted.
    ///
    /// Resolving to `Some` means the render object is in the tree. It does **not**
    /// mean the subtree has been laid out: ask
    /// [`PipelineOwner::box_size`](flui_rendering::pipeline::PipelineOwner::box_size),
    /// which returns `None` before the first layout commits.
    #[must_use]
    pub fn get(&self) -> Option<RenderId> {
        self.published.get()
    }

    /// Whether a mounted render object is currently publishing into this anchor.
    #[must_use]
    pub fn is_anchored(&self) -> bool {
        self.get().is_some()
    }

    pub(crate) fn publish(&self, id: RenderId) {
        self.published.set(Some(id));
    }

    pub(crate) fn clear(&self, id: RenderId) {
        if self.published.get() == Some(id) {
            self.published.set(None);
        }
    }

    /// Replaces the anchor a render object holds. While the object is
    /// `mounted`, the one it held stops naming it and `next` starts to.
    pub(crate) fn rebind(held: &mut Option<Self>, next: Option<Self>, mounted: Option<RenderId>) {
        if let Some(id) = mounted {
            if let Some(previous) = held {
                previous.clear(id);
            }
            if let Some(next) = &next {
                next.publish(id);
            }
        }
        *held = next;
    }
}

impl std::fmt::Debug for SubtreeAnchor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubtreeAnchor")
            .field("render_id", &self.get())
            .finish()
    }
}

/// A layout/paint/hit-test-transparent proxy that publishes its own `RenderId`
/// into a [`SubtreeAnchor`] for as long as it is mounted.
///
/// See the module docs for why this exists and why `attach`/`detach` are the only
/// hooks that establish and retract the mounted identity. Rebinding the anchor
/// while attached transfers that same identity to the new slot.
#[derive(Debug, Default)]
pub struct RenderSubtreeAnchor {
    anchor: SubtreeAnchor,
    mounted_id: Option<RenderId>,
    /// Whether a child was attached at the last layout — gates hit-testing, so a
    /// childless anchor does not absorb hits.
    has_child: bool,
}

impl Clone for RenderSubtreeAnchor {
    fn clone(&self) -> Self {
        // Mount identity belongs to the inserted object, not its copies.
        Self::new(self.anchor.clone())
    }
}

impl RenderSubtreeAnchor {
    /// A proxy that publishes into `anchor` while mounted.
    #[must_use]
    pub fn new(anchor: SubtreeAnchor) -> Self {
        Self {
            anchor,
            mounted_id: None,
            has_child: false,
        }
    }

    /// Changes the publication slot without replacing the mounted render node.
    /// An unmounted object publishes nothing until its next attach.
    pub fn set_anchor(&mut self, anchor: SubtreeAnchor) {
        if Rc::ptr_eq(&self.anchor.published, &anchor.published) {
            return;
        }
        if let Some(id) = self.mounted_id {
            self.anchor.clear(id);
            anchor.publish(id);
        }
        self.anchor = anchor;
    }

    /// The anchor this object publishes into.
    #[must_use]
    pub fn anchor(&self) -> &SubtreeAnchor {
        &self.anchor
    }
}

impl flui_foundation::inspect::Inspect for RenderSubtreeAnchor {
    fn kind(&self) -> &'static str {
        "RenderSubtreeAnchor"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        // Absent while unmounted.
        out.field("render_id", &self.anchor.get());
    }
}

impl RenderBox for RenderSubtreeAnchor {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// Pass-through: the child is laid out under this object's own constraints and
    /// its size adopted, so inserting an anchor changes no geometry.
    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Single, BoxParentData>,
    ) -> flui_rendering::RenderResult<Size> {
        let constraints = *ctx.constraints();
        if ctx.child_count() > 0 {
            self.has_child = true;
            ctx.layout_child(0, constraints)
        } else {
            self.has_child = false;
            Ok(constraints.smallest())
        }
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        ctx.paint_child();
    }

    /// Pure pass-through: the anchor is hit iff its child is.
    ///
    /// There is intentionally no `is_within_own_size` gate here. This is an
    /// identity node, not a clipping or interaction boundary; adding it must not
    /// make a transformed overflow region unhittable.
    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        self.has_child && ctx.hit_test_child_at_offset(0, Offset::ZERO)
    }

    /// The publication. `LocalRenderInvalidationHandle::id()` is the render object's own id, and
    /// this is the first moment it exists.
    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.mounted_id = Some(handle.id());
        self.anchor.publish(handle.id());
    }

    /// The retraction. A published id must never outlive the mounted node, or a
    /// caller could resolve a stale subtree and measure a disposed route.
    fn detach(&mut self) {
        if let Some(id) = self.mounted_id.take() {
            self.anchor.clear(id);
        }
    }

    flui_rendering::forward_single_child_box_queries!();
}

/// [`RenderSubtreeAnchor`] for a sliver subtree: a layout/paint/hit-test
/// transparent sliver proxy that publishes its own `RenderId` into a
/// [`SubtreeAnchor`] while mounted, so a focus node around a sliver can read
/// the sliver's committed constraints and geometry
/// (`PipelineOwner::sliver_layout`) and its place on screen.
#[derive(Debug, Default)]
pub struct RenderSliverSubtreeAnchor {
    anchor: SubtreeAnchor,
    mounted_id: Option<RenderId>,
}

impl Clone for RenderSliverSubtreeAnchor {
    fn clone(&self) -> Self {
        // Mount identity belongs to the inserted object, not its copies.
        Self::new(self.anchor.clone())
    }
}

impl RenderSliverSubtreeAnchor {
    /// A sliver proxy that publishes into `anchor` while mounted.
    #[must_use]
    pub fn new(anchor: SubtreeAnchor) -> Self {
        Self {
            anchor,
            mounted_id: None,
        }
    }

    /// Changes the publication slot without replacing the mounted render node.
    pub fn set_anchor(&mut self, anchor: SubtreeAnchor) {
        if Rc::ptr_eq(&self.anchor.published, &anchor.published) {
            return;
        }
        if let Some(id) = self.mounted_id {
            self.anchor.clear(id);
            anchor.publish(id);
        }
        self.anchor = anchor;
    }

    /// The anchor this object publishes into.
    #[must_use]
    pub fn anchor(&self) -> &SubtreeAnchor {
        &self.anchor
    }
}

impl flui_foundation::inspect::Inspect for RenderSliverSubtreeAnchor {
    fn kind(&self) -> &'static str {
        "RenderSliverSubtreeAnchor"
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        // Absent while unmounted.
        out.field("render_id", &self.anchor.get());
    }
}

impl RenderSliver for RenderSliverSubtreeAnchor {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    /// Pass-through: the child is laid out under this object's constraints
    /// and its geometry adopted whole.
    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> flui_rendering::RenderResult<SliverGeometry> {
        let constraints = *ctx.constraints();
        pass_through::lay_out_child(ctx, constraints)
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        pass_through::hit_test_child(ctx)
    }

    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        self.mounted_id = Some(handle.id());
        self.anchor.publish(handle.id());
    }

    fn detach(&mut self) {
        if let Some(id) = self.mounted_id.take() {
            self.anchor.clear(id);
        }
    }
}
