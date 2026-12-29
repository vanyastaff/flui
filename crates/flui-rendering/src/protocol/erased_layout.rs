//! What a layout walk answers a layout context with, without the arity and the parent data of
//! the node it lays out.

use flui_foundation::geometry::Offset;
use flui_foundation::{RenderId, SlotSet};

use super::protocol::Protocol;
use crate::{error::RenderResult, parent_data::ParentData, pipeline::TextSource};

/// The part of a layout walk both protocols have: the constraints, the children, their
/// positions and their parent data, and the marks a pass leaves for its ancestors.
///
/// The walk reaches a node as `dyn RenderObject<P>`, so it knows neither the node's arity nor the
/// type of its parent data. [`LayoutContext`](crate::context::LayoutContext) holds this trait's
/// object and gives both back.
///
/// It has no `Send` or `Sync` supertrait: the tree a walk reads is owned by one `PipelineOwner`
/// on one thread.
pub trait ErasedLayoutContext<P: Protocol> {
    /// The constraints the parent handed down.
    fn constraints(&self) -> P::Constraints;

    /// How many children the node has.
    fn child_count(&self) -> usize;

    /// Lays out child `index` and answers its geometry.
    fn layout_child(
        &mut self,
        index: usize,
        constraints: P::Constraints,
    ) -> RenderResult<P::Geometry>;

    /// The geometry [`Self::layout_child`] gave child `index` in this pass: `None` for an index
    /// out of range and for a child this pass has not laid out yet.
    fn child_geometry(&self, index: usize) -> Option<&P::Geometry>;

    /// Records the paint offset of child `index`.
    fn position_child(&mut self, index: usize, offset: Offset);

    /// The parent data of child `index`: `None` for an index out of range and for a child whose
    /// parent data was never written.
    fn child_parent_data_dyn(&self, index: usize) -> Option<&dyn ParentData>;

    /// The parent data of child `index`, made by `create` when the child has none: only the typed
    /// context can name its type. `None` for an index out of range.
    fn child_parent_data_dyn_or_insert(
        &mut self,
        index: usize,
        create: &dyn Fn() -> Box<dyn ParentData>,
    ) -> Option<&mut dyn ParentData>;

    /// The type of the parent data the children hold, when one of them holds any. The typed
    /// context asserts in a debug build that it is its own.
    fn parent_data_type_id(&self) -> Option<std::any::TypeId>;

    /// Whether a descendant's layout was degraded during this node's pass, at any depth: a
    /// failure turned into a stand-in, or a poisoned node that served its stand-in.
    fn descendant_layout_degraded(&self) -> bool;

    /// Marks this node's pass as provisional: a layout builder whose child is built later in this
    /// frame. An enclosing viewport publishes no scroll dimensions from such a pass.
    fn note_provisional_layout(&mut self);

    /// Whether this node or a descendant marked its layout provisional during this node's pass.
    fn descendant_layout_provisional(&self) -> bool;

    /// Whether the node is laid out by a pipeline, whose hosts serve what a lazy object asks for.
    fn serves_lazy_children(&self) -> bool;

    /// Records the node among the hosts with a committed demand
    /// ([`LazyDemand`](crate::lazy::LazyDemand)).
    fn note_lazy_demand(&mut self);
}

/// The walk's answers to a node without children.
///
/// Laying a child out answers the protocol's default geometry, and everything else about a child
/// answers that there is none.
pub struct LeafLayoutContext<'ctx, P: Protocol> {
    constraints: P::Constraints,
    pub(super) text: TextSource<'ctx>,
    pub(super) dry_cache_invalidated: bool,
    /// Where the leaf records a demand; `None` outside a walk, where no host serves one.
    lazy_host: Option<LazyHostRecord<'ctx>>,
    provisional: bool,
}

impl<P: Protocol> std::fmt::Debug for LeafLayoutContext<'_, P> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LeafLayoutContext")
            .field("constraints", &self.constraints)
            .field("dry_cache_invalidated", &self.dry_cache_invalidated)
            .field("provisional", &self.provisional)
            .finish_non_exhaustive()
    }
}

impl<'ctx, P: Protocol> LeafLayoutContext<'ctx, P> {
    /// The answers to a leaf laid out under `constraints` that measures its text through `text`.
    /// `lazy_host` is what a walk gives a node that may ask for children, and `None` outside one.
    pub(crate) fn new(
        constraints: P::Constraints,
        text: TextSource<'ctx>,
        lazy_host: Option<LazyHostRecord<'ctx>>,
    ) -> Self {
        Self {
            constraints,
            text,
            dry_cache_invalidated: false,
            lazy_host,
            provisional: false,
        }
    }

    /// Whether the leaf's layout wrote state its dry queries read.
    pub(crate) fn dry_cache_invalidated(&self) -> bool {
        self.dry_cache_invalidated
    }

    /// Whether the leaf marked its layout provisional.
    pub(crate) fn provisional(&self) -> bool {
        self.provisional
    }
}

impl<P: Protocol> ErasedLayoutContext<P> for LeafLayoutContext<'_, P> {
    fn constraints(&self) -> P::Constraints {
        self.constraints.clone()
    }

    fn child_count(&self) -> usize {
        0
    }

    fn layout_child(
        &mut self,
        _index: usize,
        _constraints: P::Constraints,
    ) -> RenderResult<P::Geometry> {
        Ok(P::default_geometry())
    }

    fn child_geometry(&self, _index: usize) -> Option<&P::Geometry> {
        None
    }

    fn position_child(&mut self, _index: usize, _offset: Offset) {}

    fn child_parent_data_dyn(&self, _index: usize) -> Option<&dyn ParentData> {
        None
    }

    fn child_parent_data_dyn_or_insert(
        &mut self,
        _index: usize,
        _create: &dyn Fn() -> Box<dyn ParentData>,
    ) -> Option<&mut dyn ParentData> {
        None
    }

    fn parent_data_type_id(&self) -> Option<std::any::TypeId> {
        None
    }

    fn descendant_layout_degraded(&self) -> bool {
        false
    }

    fn note_provisional_layout(&mut self) {
        self.provisional = true;
    }

    fn descendant_layout_provisional(&self) -> bool {
        self.provisional
    }

    fn serves_lazy_children(&self) -> bool {
        self.lazy_host.is_some()
    }

    fn note_lazy_demand(&mut self) {
        if let Some(host) = self.lazy_host {
            host.note();
        }
    }
}

/// How a layout context learns that a descendant's layout was degraded
/// during its node's pass.
///
/// The arena counts every degradation event of the walk, a child failure
/// turned into a stand-in size or geometry or a poisoned node served its
/// stand-in, and a context captures the count when it is built. The walk
/// is depth-first and synchronous, so any event counted between a node's
/// context creation and its query happened inside that node's subtree, at
/// any depth. A parent that must not act on a stand-in (a viewport
/// publishing scroll dimensions) asks before it commits.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DegradationProbe<'ctx> {
    events: &'ctx std::cell::Cell<u64>,
    baseline: u64,
}

impl<'ctx> DegradationProbe<'ctx> {
    /// A probe over the walk's counter, remembering its current value.
    #[must_use]
    pub(crate) fn new(events: &'ctx std::cell::Cell<u64>) -> Self {
        Self {
            events,
            baseline: events.get(),
        }
    }

    /// Whether the counter moved since the probe was taken.
    #[must_use]
    pub(crate) fn degraded(&self) -> bool {
        self.events.get() > self.baseline
    }
}

/// How a layout context records and observes a provisional descendant layout
/// (for example, a layout builder whose child build is still pending in this
/// frame's fixpoint).
#[derive(Debug, Clone, Copy)]
pub(crate) struct ProvisionalProbe<'ctx> {
    events: &'ctx std::cell::Cell<u64>,
    baseline: u64,
}

impl<'ctx> ProvisionalProbe<'ctx> {
    /// A probe over the walk's provisional-layout counter, remembering its
    /// current value.
    #[must_use]
    pub(crate) fn new(events: &'ctx std::cell::Cell<u64>) -> Self {
        Self {
            events,
            baseline: events.get(),
        }
    }

    /// Records a provisional layout event in this walk.
    pub(crate) fn note(&self) {
        self.events.set(self.events.get().saturating_add(1));
    }

    /// Whether a provisional layout event was recorded since the probe was taken.
    #[must_use]
    pub(crate) fn provisional(&self) -> bool {
        self.events.get() > self.baseline
    }

    /// Records on `state`, whose layout was just committed, whether that layout holds a builder
    /// that was not built, by the events since the probe was taken.
    ///
    /// A relayout boundary is as large before the build as after it, and the mark of the build
    /// stops there, so a node above that reads its size alone would not be laid out again to
    /// publish what it held back. The events of its pass go no further, and it is marked for a
    /// parent that reads its baseline (`RenderFlags::HOLDS_UNBUILT`).
    pub(crate) fn settle<P: Protocol>(self, state: &crate::storage::RenderState<P>) {
        let holds_unbuilt = self.provisional();
        let ends_here = holds_unbuilt && state.is_relayout_boundary();
        if ends_here {
            self.events.set(self.baseline);
        }
        state.record_provisional_layout(holds_unbuilt && !ends_here);
        state.record_holds_unbuilt(ends_here);
    }
}

/// Where a node laid out by a walk records that it committed a demand: the pipeline's set of
/// hosts, and the node's id in it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LazyHostRecord<'ctx> {
    hosts: &'ctx std::cell::RefCell<SlotSet<RenderId>>,
    node: RenderId,
}

impl<'ctx> LazyHostRecord<'ctx> {
    /// The record of `node` in `hosts`.
    #[must_use]
    pub(crate) fn new(hosts: &'ctx std::cell::RefCell<SlotSet<RenderId>>, node: RenderId) -> Self {
        Self { hosts, node }
    }

    /// Records the node, which is in the set once however many passes it commits.
    pub(crate) fn note(self) {
        self.hosts.borrow_mut().insert(self.node);
    }
}
