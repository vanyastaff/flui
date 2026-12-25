//! PipelineOwner manages the rendering pipeline.
//!
//! The four pipeline phases own their work as `run_*` methods on the
//! phase-specific impls. Calling `run_paint` on `<Idle>` is a compile error:
//! `tests/compile_fail/paint_from_idle.rs` pins the diagnostic.

mod baseline_reads;
mod subtree_arena;

mod actions;
mod buffer_pool;
mod cell;
mod construction;
mod counters;
mod dirty_marks;
mod eviction;
mod geometry;
mod hit_query;
mod hit_slop;
mod hit_test;
mod input_regions;
mod insertion;
mod invalidation;
mod layout;
mod layout_inputs;
mod leader_watch;
mod paint;
mod paint_panic;
mod paint_poison;
mod pass;
mod placement;
mod poison;
mod popups;
mod presented;
mod query;
#[cfg(any(test, feature = "testing"))]
mod queues_for_testing;
mod reassemble;
mod reclaim;
mod relocation;
mod removed_nodes;
mod semantics;
mod semantics_enablement;
mod teardown;
mod tree_edit;

pub use cell::{PipelineCell, WeakPipelineCell};
pub use counters::PipelineCounters;
pub use hit_query::HitQuery;
pub use insertion::InsertedRenderObject;
pub(crate) use leader_watch::LeaderWatches;
pub use leader_watch::{AppliedScene, LeaderGeometry, LeaderWatch};
pub use paint_panic::{PAINT_PANIC_REPORT_BOUND, PaintPanic, PaintPanicSite, TakenPaintPanics};
pub use pass::FramePass;
pub use placement::PresentedPlacement;
pub use popups::PopupRoot;
pub use presented::{PresentedKind, PresentedNode};
pub use relocation::{
    AttachRenderSubtreesError, AttachRenderSubtreesFailure, DetachRenderSubtreesError,
    DetachedRenderSubtrees, ReleaseDetachedRenderSubtreesError,
    ReleaseDetachedRenderSubtreesFailure,
};
#[cfg(any(test, feature = "testing"))]
pub use semantics::SemanticsAssembly;
pub use tree_edit::{ParentDataSlot, RenderChildrenEdit};

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::Matrix4;
use flui_foundation::{RenderId, SlotSet};

use flui_semantics::SemanticsOwner;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{constraints::BoxConstraints, storage::RenderTree};

use super::{
    handle::{DirtyRequest, DirtySender},
    notifier::SharedNotifier,
    scheduler::{DirtyTracker, LayoutStamp},
};

/// Opaque layout-input premise retained by a suspended presentation segment.
/// Queue transport does not change it. Exhausted stamps never match, even
/// themselves, so this token intentionally provides no equality operation.
#[derive(Clone, Debug)]
#[must_use]
pub struct LayoutPremise {
    owner: Rc<relocation::RelocationOwnerSeal>,
    stamp: LayoutStamp,
}

/// Default bounded capacity of the dirty-request channel between
/// node-bound [`crate::pipeline::RenderInvalidationHandle`] producers and the owner receiver.
/// 256 is a heuristic: more than peak burst from a typical async asset
/// loader completion storm, low enough that producers feel backpressure
/// rather than silently growing the queue. Tunable at owner construction
/// via [`PipelineOwner::new_with_capacity`].
const DEFAULT_DIRTY_CHANNEL_CAPACITY: usize = 256;

// ============================================================================
// PipelineOwner
// ============================================================================

/// Manages the rendering pipeline for a tree of render objects.
///
/// The pipeline owner:
/// - Stores the root render object
/// - Tracks dirty nodes needing layout/paint/semantics
/// - Coordinates phase work through the passes it lends ([`FramePass`])
/// - Writes repaint-boundary patches into the retained scene through a [`SceneWriter`](flui_layer::SceneWriter)
///
/// # Phase ordering
///
/// Phase ordering is enforced by the type system rather than runtime
/// asserts: a frame lends this owner to one phase at a time, and each
/// phase's `run_*` is a method of its own [`FramePass`] only (ADR-0399).
///
/// # Pipeline Phases
///
/// [`run_frame`](Self::run_frame) runs every pass in order:
///
/// ```text
/// layout_pass() ─▶ Layout ─run_layout()─▶ into_paint()
///                                           │
///                                           ▼
///                  Paint ─run_paint()─▶ into_semantics()
///                                         │
///                                         ▼
///                  Semantics ─run_semantics()─▶ dropped: the owner is free
/// ```
///
/// # Multi-window
///
/// Each PipelineOwner manages one render tree. Multi-window applications
/// own multiple PipelineOwner instances side-by-side; the previous
/// hierarchical-pipelines API (`adopt_child` / `drop_child`) was removed
/// -- it used `Arc<RwLock<PipelineOwner>>` for tree nodes, an
/// anti-pattern this crate refuses.
pub struct PipelineOwner {
    /// First to retire: every attachment loses admission before user-owned
    /// resources in the remaining fields run their destructors.
    local_dirty: std::rc::Rc<super::local_invalidation::LocalDirtyInbox>,
    /// The drain buffer of `local_dirty`, kept with its capacity between
    /// frames.
    local_drained: Vec<super::local_invalidation::DrainedMarks>,

    /// The nodes that measured through `text` since the font collection
    /// last changed: the ones [`Self::apply_font_change`] lays out again.
    text_measurers: crate::pipeline::NodeRecord,

    /// The nodes whose layout, dry layout or intrinsics read the device pixel
    /// ratio (ADR-0425 §5): the ones [`Self::set_device_pixel_ratio`] marks for
    /// layout when the ratio changes. A node stays recorded while it lives.
    ratio_readers: crate::pipeline::NodeRecord,
    text_sizing: flui_painting::TextSizing,

    /// The font collection's generation this pipeline last applied; a
    /// different one means a face was registered since.
    fonts_seen: u64,

    /// Allocation identity binding linear relocation tokens to this owner.
    /// Pointer identity is sufficient; unlike a numeric id it cannot collide
    /// or require process-global token bookkeeping.
    relocation_owner_seal: Rc<relocation::RelocationOwnerSeal>,

    /// The render tree storing all RenderObjects (Slab-based).
    render_tree: RenderTree,
    /// Ancestry buffers checked out by read-only transform queries. A pool
    /// allows reentrant queries without borrowing across authored transforms.
    transform_paths: buffer_pool::BufferPool<RenderId>,
    /// The parents a batch of child-list edits changed, kept with their room
    /// between batches.
    child_edit_marks: tree_edit::ChildEditMarks,

    /// The root render object ID of this pipeline.
    root_id: Option<RenderId>,

    /// The visual-update callback
    /// ([`VisualUpdateNotifier`](crate::pipeline::notifier::VisualUpdateNotifier)), shared through
    /// [`SharedNotifier`]: callers take owned snapshots and deliver them with
    /// no guard held.
    ///
    /// The owner keeps its own clone for the `set_on_*` callback setters;
    /// `scheduler`, the local inbox and the dirty channel's sender hold
    /// clones of the same notifier for the wake-on-mark paths.
    notifier: SharedNotifier,

    /// Dirty-work scheduling subsystem: dirty sets, mid-phase side queue,
    /// phase-guard flags, and the wake-on-mark notifier clone.
    ///
    /// Disjoint from `render_tree`, so `scheduler.commit_needs_layout(
    /// &mut self.render_tree, id)` compiles as a split borrow.
    scheduler: DirtyTracker,

    /// Bounded-retry poison state for layout failures: consecutive-failure
    /// counters and poison flags per node, owned here (not per-node) so a
    /// healthy tree carries zero overhead. See [`poison::LayoutPoison`].
    layout_poison: poison::LayoutPoison,

    /// The render objects whose paint panicked and has not succeeded since: the paint walk
    /// fills their boxes and leaves their subtrees out until their own state changes
    /// (ADR-0478 §3). See [`paint_poison::PaintPoison`].
    paint_poison: paint_poison::PaintPoison,

    /// The paint panics committed and not yet taken
    /// ([`take_paint_panics`](Self::take_paint_panics)).
    paint_panics: paint_panic::PaintPanicQueue,

    /// The baselines parents' layouts read across a relayout boundary, which
    /// a relayout root's walk compares to mark the reader of a moved line
    /// (ADR-0433 §2). See [`baseline_reads::BaselineReads`].
    baseline_reads: baseline_reads::BaselineReads,

    /// Child-list buffers every layout walk checks out per node and gives
    /// back, so a settled frame lays out without allocating them.
    layout_buffers: subtree_arena::LayoutBuffers,

    /// Constraints to pass to [`Self::layout_dirty_root`] when the
    /// dirty entry is the tree root (`root_id`) and the root has no
    /// cached `state.constraints()` yet (first frame).
    ///
    /// The binding layer (`flui-view` /
    /// `flui-app` / `flui-hot-reload`) sets this once per
    /// configuration via [`Self::set_root_constraints`] before the
    /// first `run_frame` invocation. On subsequent frames the root's
    /// cached constraints (post-layout) supersede this field; the
    /// fallback only fires on the very first layout pass.
    root_constraints: Option<BoxConstraints>,

    /// Set when a root leaves the root slot (`replace_root_id`), so the next semantics pass
    /// assembles the tree afresh and empties it: the removed subtree leaves no mark behind.
    /// The pass clears it.
    semantics_root_vacated: bool,

    /// What the last semantics pass assembled and committed, for a test that holds its cost.
    #[cfg(any(test, feature = "testing"))]
    last_semantics_assembly: Option<semantics::SemanticsAssembly>,

    /// Whether semantics are enabled.
    semantics_enabled: bool,

    /// The semantics tree owner (flui-semantics ARCHITECTURE.md, semantics assembly). `None` until semantics is enabled via
    /// [`Self::set_semantics_enabled`]`(true)`, which
    /// lazily creates it; disposed on the next `false` transition.
    /// `Semantics::run_semantics` (`pipeline/owner/semantics.rs`) is the
    /// sole writer of its tree contents.
    semantics_owner: Option<SemanticsOwner>,

    /// Region identity authority survives semantics owner disposal/replacement.
    semantics_regions: semantics::RegionIdentities,

    /// Scratch memory a walk lists into while it runs, reset as the next walk that uses it
    /// begins (ADR-0328). The semantics assembly takes its fragment lists from it.
    frame_arena: flui_foundation::arena::FrameArena,
    /// What a walk builds that outlives the level that built it, until the walk hands it on:
    /// the semantics assembly's built nodes. Kept apart from [`Self::frame_arena`] so each frees
    /// in the reverse order it allocates and reuses its memory within the walk (ADR-0328 §1).
    built_arena: flui_foundation::arena::FrameArena,

    /// Semantics diagnostics the frame driver has not yet reported, moved
    /// here from the semantics owner after each flush so a disposed or
    /// replaced owner cannot take them with it.
    semantics_diagnostics: std::collections::VecDeque<flui_semantics::SemanticsDiagnostic>,

    /// Where the assistive technology's cursor is, kept across the semantics
    /// owners this pipeline makes so every subtree told it was entered hears
    /// it was left.
    assistive_focus: flui_semantics::AssistiveFocus,

    /// Every semantics diagnostic queued since a test harness last checked,
    /// kept apart from the report queue so a reporting subscriber cannot
    /// hide a finding from the harness.
    #[cfg(any(test, feature = "testing"))]
    unchecked_semantics_diagnostics: Vec<flui_semantics::SemanticsDiagnostic>,

    /// The platform-publish callback for semantics owners this pipeline
    /// creates.
    ///
    /// Set by the composition root once it holds a platform accessibility
    /// bridge ([`Self::set_semantics_update_callback`]); consumed at every
    /// lazy [`SemanticsOwner`] creation in [`Self::set_semantics_enabled`],
    /// and swapped onto a live owner immediately. `None` keeps the
    /// documented placeholder behaviour: an owner that assembles a tree and
    /// publishes nowhere (the state before a bridge is installed).
    semantics_update_callback: Option<flui_semantics::SemanticsUpdateCallback>,

    /// The route-change sink for semantics owners this pipeline creates, set
    /// where the platform bridge conveys route changes natively
    /// ([`Self::set_semantics_route_change_sink`]); without one an owner
    /// announces each named route.
    semantics_route_change_sink: Option<flui_semantics::platform::RouteChangeSink>,

    /// Composite-resolved transforms for `Layer::Follower` render nodes,
    /// keyed by `RenderId` (flui-rendering ARCHITECTURE.md, follower hit-testing), resolved
    /// against each applied scene version (`scene_applied`) through
    /// `SceneVersion::follower_transform`, the resolution the engine's walk
    /// draws by. Present ⟹ the follower is visible this frame under the
    /// resolved transform; absent ⟹ either not a follower, or a hidden one
    /// (see `last_hidden_follower_ids`). Consulted generically by the
    /// hit-test walk (`hit_test.rs`) so a visually-displaced
    /// `RenderFollowerLayer` hit-tests at its RESOLVED on-screen position,
    /// not its plain tree-relative position — cached from the last
    /// composite, one frame stale by design.
    last_follower_transforms: FxHashMap<RenderId, Matrix4>,

    /// The children each parent painted, in the order it painted them, for a parent that
    /// does not paint every child first to last, as of the last paint that reached it: a
    /// viewport whose first sliver is on top, a group whose pinned header covers its content,
    /// an overlay that leaves the entries below an opaque one out. The input-region and
    /// presented walks visit children in this order, so a region painted over another is
    /// reported after it and a child left out is not reported.
    last_child_paint_orders: FxHashMap<RenderId, paint::ChildPaintOrder>,

    /// How many times what the hit-test walk reads beside the tree changed: the root slot,
    /// the child paint orders a paint pass committed, and the follower tables an applied
    /// scene refilled. Joined with the tree's own revision in [`Self::hit_revision`].
    hit_records_revision: u64,

    /// When the last track of the scene last applied comes to rest, `None` when it states
    /// none (ADR-0439 §4): until then a hit test's answer depends on the time it asks about.
    tracks_settle_at: Option<flui_layer::TrackTime>,

    /// The live [`LeaderWatch`]es of this pipeline, read in each applied
    /// scene that changes what stands over their leaders. Shared with the [`PipelineCell`], which
    /// registers them without checking the owner out.
    pub(crate) leader_watches: Rc<LeaderWatches>,

    /// The nodes inserted that show their subtree on a popup's surface, in the order of insertion, a
    /// removed one until the next is inserted ([`Self::popup_roots`]).
    pub(crate) popups: Vec<RenderId>,

    /// What this owner keeps of each repaint boundary it published in the
    /// scene (ADR-0304 §8): its node, its content and where its parent placed
    /// it. A boundary absent from the paint queue emits nothing.
    ///
    /// Entries are replaced on repaint, dropped when their node is retired,
    /// and evicted when their node leaves the tree. A stale entry cannot be
    /// served to a different node: `RenderId` is generational, so a recycled
    /// slab slot carries a new generation and misses the map.
    boundary_records: FxHashMap<RenderId, paint::BoundaryRecord>,

    /// The boundaries whose records hold followers, placed for hit-testing
    /// on every applied version.
    follower_boundaries: FxHashSet<RenderId>,

    /// The frame node this owner publishes its root under.
    scene_frame: Option<paint::FrameRecord>,

    /// The last paint's patch, until the caller reports the version it was
    /// applied as.
    staged_scene: Option<paint::StagedScene>,

    /// The collections a paint pass works in, kept between passes.
    paint_scratch: Option<Box<paint::PaintScratch>>,

    /// Nodes of a scene the owner dropped its records of while keeping the
    /// lineage (a new pixel ratio, a staged patch never applied, a pass with
    /// no root to walk): the next patch that publishes a frame, or the pass
    /// with no root that retires the scene, retires each one still in the
    /// version it patches, and its report clears the list.
    abandoned_nodes: Vec<flui_layer::SceneNodeId>,
    /// Boundaries that left the tree, their nodes retired by the paint that republishes
    /// the parent that named them: a removal after a paint pass, and the
    /// report of that pass for a boundary it painted, append to the list the
    /// pass read.
    orphans: Vec<paint::Orphan>,
    /// The buffers a subtree removal walks and empties, kept between removals
    /// so a scrolled-off item allocates no id lists once they have grown.
    subtree_buffers: crate::storage::SubtreeBuffers,
    /// What the nodes a removal took out left to destroy, empty between removals:
    /// kept for its capacity, and drained when their destructors run.
    removed_nodes: Vec<crate::storage::RemovedNode>,
    /// The removal batch open on this owner (`PipelineCell::with_batched_removals`).
    removal_batch: tree_edit::RemovalBatch,
    /// The teardown open on this owner (`PipelineCell::with_teardown`).
    teardown: teardown::Teardown,

    /// The device pixel ratio the recorded output above was recorded under.
    /// A paint pass under another ratio drops it first, without waking anyone:
    /// a ratio change is observed where it is applied, but acted on at paint.
    retained_pixel_ratio: flui_foundation::geometry::DevicePixelRatio,

    /// Set while a paint pass that began has not committed: it cleared the
    /// paint flags of the nodes it painted while the records still hold
    /// their output from before, so the next pass keeps no chunk's recording
    /// on the strength of a flag (ADR-0304 §2).
    unrecorded_paint: bool,

    /// `RenderId`s of `Layer::Follower` nodes correlated during the last
    /// paint phase that resolved to `None` (unlinked with
    /// `show_when_unlinked == false`, a leader clipped out under
    /// `LeaderClip::Hide`, or a degenerate chain) — the follower hit-test side table's companion to
    /// `last_follower_transforms`. The hit-test walk must distinguish "not a
    /// follower" (fall through to normal traversal) from "a follower that
    /// is currently hidden" (skip the subtree entirely, mirroring
    /// `SceneVersion::follower_transform -> None -> don't descend` on the render
    /// path); `last_follower_transforms`'s absence alone conflates both
    /// cases, so this set carries follower identity independent of
    /// resolution outcome.
    last_hidden_follower_ids: FxHashSet<RenderId>,

    /// Device pixel ratio threaded into every paint pass (text shaping
    /// and hairline snapping are DPR-dependent); 1.0 until set. The
    /// presentation's one store of its ratio (ADR-0415 §3): the
    /// [`PipelineCell`] that holds this owner and the presentation's vsync
    /// driver share it and read it without borrowing the owner. The runtime
    /// writes it through [`Self::set_device_pixel_ratio`], which also
    /// republishes semantics at the new scale.
    device_pixel_ratio: Rc<Cell<flui_foundation::geometry::DevicePixelRatio>>,

    /// Private sender cloned only into node-bound invalidation capabilities.
    dirty_sender: DirtySender,

    /// Receiver end of the bounded dirty-request channel. Drained into
    /// `dirty` by `drain_pending_dirty` at phase boundaries.
    dirty_rx: crossbeam_channel::Receiver<DirtyRequest>,

    /// One-shot semantics failure injected after paint by cross-crate frame
    /// integration tests. Absent from production builds.
    #[cfg(any(test, feature = "testing"))]
    semantics_error_once_for_test: Option<crate::error::RenderError>,

    /// Child-build requests accumulated during the most recent layout pass
    /// by request-strategy slivers.  Each entry is `(sliver_id,
    /// logical_index)`.  The binding layer drains this via
    /// [`Self::take_pending_child_requests`] after the frame to service the
    /// requests through the element tree.  Empty between frames.
    pending_child_requests: Vec<(RenderId, usize)>,
    /// Retain-band signals from element-owned slivers (the removal half).
    ///
    /// Each entry is `(sliver_id, cache_first, cache_last)`: the retained
    /// logical index band `[first, last)` emitted by
    /// `RenderSliverList::perform_layout` after each walk.  The binding layer
    /// consumes this via [`Self::take_pending_retain_bands`] after every frame
    /// to drive `SparseChildren::retain_band` through the element tree,
    /// evicting out-of-band lazy children. The render side never disposes a
    /// child itself, which is what avoids double-removing element-owned
    /// nodes.
    pending_retain_bands: Vec<(RenderId, usize, usize)>,

    /// The lazy render objects with a committed demand their host has not served in full.
    ///
    /// A layout walk records a node here as its pass commits
    /// ([`LayoutContext::retain`](crate::context::LayoutContext::retain)). The host copies the
    /// ids, serves each, and takes an id out once nothing it asked for is left unbuilt
    /// ([`Self::settle_lazy_host`]). The removal of a node takes its id out too, so the set is
    /// bounded by the lazy render objects alive, whether or not a host serves them.
    pending_lazy_hosts: RefCell<SlotSet<RenderId>>,

    /// Monotonic work totals since construction, read through
    /// [`Self::counters`]. `layout_roots` is not stored here: the scheduler
    /// already counts it and the accessor fills it in.
    counters: PipelineCounters,

    /// The totals only a test reads ([`crate::testing::PipelineProbes`]), absent without
    /// `testing`.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) probes: crate::testing::ProbeTotals,

    /// The UI runtime's text context, lent to every measurement in this
    /// pipeline's layout, paint, intrinsic and dry queries (ADR-0416 §3).
    /// A constructor argument: no pipeline exists without one. Last to go: it trims the
    /// context, to which the render objects above give their texts back first.
    text: super::text_context::PipelineText,
}

impl std::fmt::Debug for PipelineOwner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PipelineOwner")
            .field("root_id", &self.root_id)
            .field("render_tree_len", &self.render_tree.len())
            .field("nodes_needing_layout", &self.scheduler.layout_queue_len())
            .field("nodes_needing_paint", &self.scheduler.paint_queue_len())
            .field("is_laying_out", &self.scheduler.is_laying_out())
            .field("is_painting", &self.scheduler.is_painting())
            .field(
                "is_assembling_semantics",
                &self.scheduler.is_assembling_semantics(),
            )
            .field("boundary_records", &self.boundary_records.len())
            .field("scene_staged", &self.staged_scene.is_some())
            .field(
                "follower_transform_count",
                &self.last_follower_transforms.len(),
            )
            .field(
                "hidden_follower_count",
                &self.last_hidden_follower_ids.len(),
            )
            .field("has_semantics_owner", &self.semantics_owner.is_some())
            .finish_non_exhaustive()
    }
}

// ============================================================================
// Cross-phase accessors
// ============================================================================

impl PipelineOwner {
    /// Copies the lazy render objects with a committed demand into `hosts`, in the order they
    /// committed. The ids stay recorded until [`Self::settle_lazy_host`].
    pub fn copy_pending_lazy_hosts(&self, hosts: &mut Vec<RenderId>) {
        hosts.clear();
        hosts.extend_from_slice(self.pending_lazy_hosts.borrow().as_slice());
    }

    /// Whether `id` is a live lazy render object with a committed demand.
    #[must_use]
    pub fn is_pending_lazy_host(&self, id: RenderId) -> bool {
        self.pending_lazy_hosts.borrow().contains(id)
    }

    /// Takes `id` out of the lazy render objects with a committed demand: its host read the
    /// demand and left no key of it unbuilt.
    pub fn settle_lazy_host(&mut self, id: RenderId) {
        self.pending_lazy_hosts.get_mut().remove(id);
    }

    /// Takes all child-build requests accumulated during the most recent
    /// layout pass, leaving the buffer empty.
    ///
    /// Each entry is `(sliver_id, logical_index)`: the sliver whose
    /// `request_child_build` fired, and the logical item index it could not
    /// materialize synchronously.  The binding layer consumes this
    /// after every frame to drive the element-tree child manager.
    ///
    /// `pub` (not `pub(super)`) because the only caller is external — no
    /// in-module consumer exists.
    #[must_use]
    pub fn take_pending_child_requests(&mut self) -> Vec<(RenderId, usize)> {
        std::mem::take(&mut self.pending_child_requests)
    }

    /// Takes all retain-band signals accumulated during the most recent layout
    /// pass (the removal half), leaving the buffer empty.
    ///
    /// Each entry is `(sliver_id, cache_first, cache_last)`.  The binding
    /// layer calls this to drive `SparseChildren::retain_band` through the
    /// element tree, evicting out-of-band lazy children. The render side
    /// never disposes a child itself, which is what avoids an ABA
    /// double-remove of element-owned render nodes.
    #[must_use]
    pub fn take_pending_retain_bands(&mut self) -> Vec<(RenderId, usize, usize)> {
        std::mem::take(&mut self.pending_retain_bands)
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {

    use flui_foundation::geometry::{Offset, Size};
    use flui_foundation::{Leaf, Variable};

    use super::*;
    use crate::{context::BoxLayoutContext, parent_data::BoxParentData, traits::RenderBox};

    /// Minimal box that contributes semantics and lays out its children without depending on
    /// `flui-objects`.
    #[derive(Debug)]
    struct SemanticBox {
        label: Option<&'static str>,
        boundary: bool,
        merge_descendants: bool,
        exclude_descendants: bool,
        size: Size,
    }

    impl SemanticBox {
        fn labeled(label: &'static str) -> Self {
            Self {
                label: Some(label),
                boundary: false,
                merge_descendants: false,
                exclude_descendants: false,
                size: Size::new(10.0, 10.0),
            }
        }

        fn boundary_labeled(label: &'static str) -> Self {
            Self {
                label: Some(label),
                boundary: true,
                merge_descendants: false,
                exclude_descendants: false,
                size: Size::new(10.0, 10.0),
            }
        }

        fn empty() -> Self {
            Self {
                label: None,
                boundary: false,
                merge_descendants: false,
                exclude_descendants: false,
                size: Size::new(10.0, 10.0),
            }
        }
    }

    impl flui_foundation::inspect::Inspect for SemanticBox {
        fn kind(&self) -> &'static str {
            "SemanticBox"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    /// A leaf whose label can change between passes — what a live widget
    /// does. `SemanticBox`'s `&'static str` label is frozen at insertion,
    /// so it can prove structure but never "the published content follows
    /// the render object's current state through a mark-scoped pass".
    #[derive(Debug)]
    struct MutableLeaf {
        label: std::rc::Rc<std::cell::RefCell<String>>,
        boundary: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl MutableLeaf {
        fn labeled(text: &str) -> (Self, std::rc::Rc<std::cell::RefCell<String>>) {
            let label = std::rc::Rc::new(std::cell::RefCell::new(text.to_owned()));
            (
                Self {
                    label: std::rc::Rc::clone(&label),
                    boundary: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                },
                label,
            )
        }
    }

    impl flui_foundation::inspect::Inspect for MutableLeaf {
        fn kind(&self) -> &'static str {
            "MutableLeaf"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl RenderBox for MutableLeaf {
        type Arity = Leaf;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> crate::RenderResult<Size> {
            Ok(ctx.constraints().constrain(Size::new(10.0, 10.0)))
        }

        fn describe_semantics_configuration(
            &self,
            config: &mut flui_semantics::SemanticsConfiguration,
        ) {
            config.set_semantics_boundary(self.boundary.load(std::sync::atomic::Ordering::Relaxed));
            config.set_label(self.label.borrow().as_str());
        }
    }

    impl RenderBox for SemanticBox {
        type Arity = Variable;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
        ) -> crate::RenderResult<Size> {
            let constraints = *ctx.constraints();
            for index in 0..ctx.child_count() {
                ctx.layout_child(index, constraints.loosen())?;
                ctx.position_child(index, Offset::ZERO);
            }
            Ok(ctx.constraints().constrain(self.size))
        }

        fn describe_semantics_configuration(
            &self,
            config: &mut flui_semantics::SemanticsConfiguration,
        ) {
            config.set_semantics_boundary(self.boundary);
            if self.merge_descendants {
                config.set_merging_semantics_of_descendants(true);
            }
            if let Some(label) = self.label {
                config.set_label(label);
            }
        }

        fn excludes_semantics_subtree(&self) -> bool {
            self.exclude_descendants
        }
    }

    /// A fixed-size leaf that is its own repaint boundary.
    #[derive(Debug)]
    struct BoundaryLeaf;

    impl flui_foundation::inspect::Inspect for BoundaryLeaf {
        fn kind(&self) -> &'static str {
            "BoundaryLeaf"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl RenderBox for BoundaryLeaf {
        type Arity = Leaf;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
        ) -> crate::RenderResult<Size> {
            Ok(ctx.constraints().constrain(Size::new(10.0, 10.0)))
        }

        fn is_repaint_boundary(&self) -> bool {
            true
        }
    }

    /// A layout walk records the repaint boundaries it laid out into the list
    /// the owner keeps, and the owner gives the list back empty once it has
    /// marked them for paint, so a steady relayout allocates none.
    #[test]
    fn a_relayout_records_its_boundaries_into_the_list_the_owner_keeps() {
        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(SemanticBox::empty()));
        owner.set_root_constraints(Some(crate::constraints::BoxConstraints::tight(Size::new(
            100.0, 100.0,
        ))));
        let leaf = owner
            .insert_child_render_object(root, Box::new(BoundaryLeaf))
            .expect("BUG: the root is live");
        let mut scene = crate::testing::SceneHost::new();
        let mut frame = |owner: &mut PipelineOwner| {
            scene
                .run_frame(owner)
                .expect("BUG: the leaf lays out and paints");
        };
        frame(&mut owner);

        owner.mark_needs_layout(leaf);
        frame(&mut owner);
        let kept = owner.layout_buffers.laid_out_list();
        assert!(kept.1 > 0, "the walk handed back the list it recorded into");

        for _ in 0..3 {
            owner.mark_needs_layout(leaf);
            frame(&mut owner);
            assert_eq!(
                owner.layout_buffers.laid_out_list(),
                (kept.0, kept.1, 0),
                "a relayout records into the same list and leaves it empty"
            );
        }
    }

    // test_pipeline_owner_hierarchy removed along with the
    // adopt_child/drop_child/child_count/children API. Multi-PipelineOwner
    // scenarios (multi-window) are now owned by flui-app side-by-side.

    // Semantics publish matrix: identical passes publish nothing, local changes
    /// reassemble and republish only the affected subtree.
    #[test]
    fn semantics_publish_matrix() {
        let cases: &[(&str, fn())] = &[
            (
                "an_identical_second_semantics_pass_publishes_nothing",
                an_identical_second_semantics_pass_publishes_nothing,
            ),
            (
                "a_local_change_describes_only_the_changed_path",
                a_local_change_describes_only_the_changed_path,
            ),
            (
                "a_change_beside_a_nested_merger_keeps_the_merger",
                a_change_beside_a_nested_merger_keeps_the_merger,
            ),
        ];
        for &(name, case) in cases {
            if let Err(payload) = std::panic::catch_unwind(case) {
                eprintln!("matrix case `{name}` failed");
                std::panic::resume_unwind(payload);
            }
        }
    }

    /// The pipeline-level idle contract: a mark has the marked node described again, but a pass whose
    /// assembly reproduces the same tree must deliver NOTHING to the
    /// platform — the owner's flush diffs per-node payloads against the
    /// last delivered update. Before that diff, every marked-but-unchanged
    /// pass republished the entire tree.
    fn an_identical_second_semantics_pass_publishes_nothing() {
        let captured = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = std::rc::Rc::clone(&captured);

        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        owner.set_semantics_update_callback(std::rc::Rc::new(
            move |update: &flui_semantics::TreeUpdate| {
                sink.borrow_mut().push(update.clone());
            },
        ));
        let root_id = owner.set_root_render_object(Box::new(SemanticBox::labeled("Submit")));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(10.0, 10.0))));
        owner.set_semantics_enabled(true);

        owner.layout_pass().run_layout().expect("initial layout");
        owner
            .layout_pass()
            .into_paint()
            .into_semantics()
            .run_semantics()
            .expect("first semantics pass");
        assert_eq!(
            captured.borrow().len(),
            1,
            "the first pass publishes the initializing full tree"
        );

        // Mark the root again without changing anything observable — the
        // shape of "a repaint touched this subtree, semantics did not move".
        owner.mark_needs_semantics(root_id);
        owner
            .layout_pass()
            .into_paint()
            .into_semantics()
            .run_semantics()
            .expect("second semantics pass");

        assert_eq!(
            captured.borrow().len(),
            1,
            "a pass that reassembles an identical tree must publish nothing"
        );
    }

    /// A change under one boundary describes that path from the root again, counted in
    /// render nodes, and republishes only the node whose payload changed. The sibling
    /// branch is neither described nor republished.
    fn a_local_change_describes_only_the_changed_path() {
        let captured = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let sink = std::rc::Rc::clone(&captured);
        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        owner.set_semantics_update_callback(std::rc::Rc::new(
            move |update: &flui_semantics::TreeUpdate| {
                sink.borrow_mut().push(update.clone());
            },
        ));
        let root = owner.set_root_render_object(Box::new(SemanticBox::empty()));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(10.0, 10.0))));
        let branch_a = owner
            .insert_child_render_object(root, Box::new(SemanticBox::boundary_labeled("A")))
            .expect("branch A inserted");
        let (leaf, label) = MutableLeaf::labeled("original");
        let a_leaf = owner
            .insert_child_render_object(branch_a, Box::new(leaf))
            .expect("A's leaf inserted");
        let branch_b = owner
            .insert_child_render_object(root, Box::new(SemanticBox::boundary_labeled("B")))
            .expect("branch B inserted");
        for _ in 0..8 {
            owner
                .insert_child_render_object(branch_b, Box::new(SemanticBox::labeled("filler")))
                .expect("B filler inserted");
        }
        owner.set_semantics_enabled(true);

        owner.layout_pass().run_layout().expect("initial layout");
        owner
            .layout_pass()
            .into_paint()
            .into_semantics()
            .run_semantics()
            .expect("first semantics pass");
        let described = |owner: &PipelineOwner| {
            owner
                .last_semantics_assembly()
                .map(|assembly| assembly.described)
        };
        assert_eq!(
            described(&owner),
            Some(12),
            "the initializing pass describes all 12 nodes"
        );

        *label.borrow_mut() = "changed".to_owned();
        owner.mark_needs_semantics(a_leaf);

        owner
            .layout_pass()
            .into_paint()
            .into_semantics()
            .run_semantics()
            .expect("mark-scoped semantics pass");

        assert_eq!(
            described(&owner),
            Some(3),
            "only the root, the branch A and the changed leaf are described again, \
             never the 9-node B branch"
        );

        let updates = captured.borrow();
        assert_eq!(updates.len(), 2, "the change itself is delivered");
        let diff = &updates[1];
        assert_eq!(
            diff.nodes.len(),
            1,
            "exactly the changed boundary is republished"
        );
        let published = diff.nodes[0].1.label().expect("the boundary has a label");
        assert!(
            published.contains("changed") && !published.contains("original"),
            "and it carries the render object's current content: {published:?}"
        );
        assert!(
            !diff.nodes.iter().any(|(_, node)| node.label() == Some("B")),
            "the untouched sibling branch must not ride along"
        );
    }

    /// A nested merger forms its own node inside an outer merge, so a change of what the outer
    /// one absorbs keeps it, with all it absorbed itself.
    fn a_change_beside_a_nested_merger_keeps_the_merger() {
        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        owner.set_semantics_update_callback(std::rc::Rc::new(|_: &flui_semantics::TreeUpdate| {}));
        let root = owner.set_root_render_object(Box::new(SemanticBox::empty()));
        owner.set_root_constraints(Some(BoxConstraints::tight(Size::new(10.0, 10.0))));
        let (filler, label) = MutableLeaf::labeled("original");
        let card = owner
            .insert_child_render_object(
                root,
                Box::new(SemanticBox {
                    merge_descendants: true,
                    ..SemanticBox::labeled("Card")
                }),
            )
            .expect("card inserted");
        let changed = owner
            .insert_child_render_object(card, Box::new(filler))
            .expect("changing filler inserted");
        for _ in 0..5 {
            owner
                .insert_child_render_object(card, Box::new(SemanticBox::labeled("filler")))
                .expect("card filler inserted");
        }
        let tile = owner
            .insert_child_render_object(
                card,
                Box::new(SemanticBox {
                    merge_descendants: true,
                    ..SemanticBox::labeled("Tile")
                }),
            )
            .expect("tile inserted");
        owner
            .insert_child_render_object(tile, Box::new(SemanticBox::labeled("In the tile")))
            .expect("tile leaf inserted");
        owner.set_semantics_enabled(true);

        owner.layout_pass().run_layout().expect("initial layout");
        owner
            .layout_pass()
            .into_paint()
            .into_semantics()
            .run_semantics()
            .expect("first semantics pass");

        *label.borrow_mut() = "changed".to_owned();
        owner.mark_needs_semantics(changed);

        owner
            .layout_pass()
            .into_paint()
            .into_semantics()
            .run_semantics()
            .expect("mark-scoped semantics pass");

        assert_eq!(
            owner
                .last_semantics_assembly()
                .map(|assembly| (assembly.described, assembly.kept)),
            Some((8, 1)),
            "the root, the card and the six fillers it absorbs are described again, and the \
             tile is kept with its leaf"
        );
    }

    // ========================================================================
    // catch_unwind plumbing
    // ========================================================================
    //
    // Verifies that a render object panicking inside a third-party trait
    // call does not abort the process: a `perform_layout_raw` panic surfaces
    // as RenderError::Poisoned, a paint panic fills the node's box and is
    // reported (ADR-0478), and the owner remains usable for a subsequent
    // frame.

    /// Direct (non-RenderBox) RenderObject<BoxProtocol> impl whose
    /// `paint` method panics on demand. Used by the catch_unwind tests
    /// below.
    ///
    /// We bypass the RenderBox blanket impl (whose paint is a no-op)
    /// because we want to exercise the actual third-party paint call
    /// site the pipeline owner catches.
    #[derive(Debug)]
    struct PanickingPaintBox {
        size: flui_foundation::geometry::Size,
    }

    impl PanickingPaintBox {
        fn new() -> Self {
            Self {
                size: flui_foundation::geometry::Size::ZERO,
            }
        }
    }

    impl flui_foundation::inspect::Inspect for PanickingPaintBox {
        fn kind(&self) -> &'static str {
            "PanickingPaintBox"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl crate::protocol::RenderObject<crate::protocol::BoxProtocol> for PanickingPaintBox {
        fn perform_layout_raw(
            &mut self,
            _ctx: &mut <crate::protocol::BoxProtocol as crate::protocol::Protocol>::ErasedLayoutContext<
                '_,
            >,
        ) -> crate::error::RenderResult<flui_foundation::geometry::Size> {
            Ok(self.size)
        }

        fn paint_raw(
            &self,
            _recorder: &mut crate::context::FragmentRecorder,
            _text: crate::pipeline::TextSource<'_>,
            _child_count: usize,
            _size: flui_foundation::geometry::Size,
        ) {
            panic!("PanickingPaintBox::paint_raw -- intentional test panic");
        }

        fn hit_test_raw(
            &self,
            _position: flui_foundation::geometry::Offset,
            _child_count: usize,
            _size: flui_foundation::geometry::Size,
            _hit_child: &mut dyn FnMut(
                usize,
                Option<flui_foundation::geometry::Offset>,
                Option<flui_foundation::geometry::Matrix4>,
            ) -> bool,
        ) -> crate::traits::HitTestOutcome {
            crate::traits::HitTestOutcome::miss()
        }
    }

    /// Direct (non-RenderBox) RenderObject<BoxProtocol> impl whose
    /// `perform_layout_raw` panics. Used to test catch_unwind on the
    /// layout phase through `RenderEntry::layout`.
    #[derive(Debug)]
    struct PanickingLayoutBox {
        owned_payload: bool,
    }

    impl PanickingLayoutBox {
        fn new() -> Self {
            Self {
                owned_payload: false,
            }
        }
    }

    impl flui_foundation::inspect::Inspect for PanickingLayoutBox {
        fn kind(&self) -> &'static str {
            "PanickingLayoutBox"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl crate::protocol::RenderObject<crate::protocol::BoxProtocol> for PanickingLayoutBox {
        fn perform_layout_raw(
            &mut self,
            _ctx: &mut <crate::protocol::BoxProtocol as crate::protocol::Protocol>::ErasedLayoutContext<
                '_,
            >,
        ) -> crate::error::RenderResult<flui_foundation::geometry::Size> {
            // Intentional unstructured panic — exercises the catch_unwind →
            // Poisoned path in `RenderEntry::layout_leaf_only`. This test
            // fixture is one explicit way to produce
            // `RenderError::Poisoned`; in production any third-party
            // panic in user widget code (`panic!`, `unwrap()`, assertion
            // failure inside `RenderBox::perform_layout`) reaches the
            // same path. Bridge-detected contract violations go through
            // the typed `Result` chain instead and surface as
            // `RenderError::ContractViolation`.
            if self.owned_payload {
                std::panic::panic_any(String::from("owned layout panic"));
            }
            panic!("PanickingLayoutBox::perform_layout_raw -- intentional test panic");
        }

        fn paint_raw(
            &self,
            _recorder: &mut crate::context::FragmentRecorder,
            _text: crate::pipeline::TextSource<'_>,
            _child_count: usize,
            _size: flui_foundation::geometry::Size,
        ) {
        }

        fn hit_test_raw(
            &self,
            _position: flui_foundation::geometry::Offset,
            _child_count: usize,
            _size: flui_foundation::geometry::Size,
            _hit_child: &mut dyn FnMut(
                usize,
                Option<flui_foundation::geometry::Offset>,
                Option<flui_foundation::geometry::Matrix4>,
            ) -> bool,
        ) -> crate::traits::HitTestOutcome {
            crate::traits::HitTestOutcome::miss()
        }
    }

    /// Panic containment matrix: a paint panic is contained in its frame and reported, and a
    /// render-entry layout panic becomes a poisoned error; each leaves the owner usable.
    #[test]
    fn frame_panic_containment_matrix() {
        let cases: &[(&str, fn())] = &[
            (
                "test_run_frame_contains_a_paint_panic",
                test_run_frame_contains_a_paint_panic,
            ),
            (
                "test_render_entry_layout_catches_panic",
                test_render_entry_layout_catches_panic,
            ),
            (
                "render_entry_layout_catches_owned_string_panic",
                render_entry_layout_catches_owned_string_panic,
            ),
            (
                "recursive_box_layout_retires_static_string_and_recovers",
                recursive_box_layout_retires_static_string_and_recovers,
            ),
            (
                "recursive_box_layout_retires_owned_string_and_recovers",
                recursive_box_layout_retires_owned_string_and_recovers,
            ),
            (
                "recursive_sliver_layout_retires_static_string_and_recovers",
                recursive_sliver_layout_retires_static_string_and_recovers,
            ),
            (
                "recursive_sliver_layout_retires_owned_string_and_recovers",
                recursive_sliver_layout_retires_owned_string_and_recovers,
            ),
        ];
        let mut failures = Vec::new();
        for &(name, case) in cases {
            if std::panic::catch_unwind(case).is_err() {
                failures.push(name);
            }
        }
        assert!(failures.is_empty(), "matrix cases failed: {failures:?}");
    }

    #[derive(Debug, Clone, Copy)]
    enum RecursiveLayoutPayload {
        Healthy,
        Static,
        Owned,
    }

    impl RecursiveLayoutPayload {
        fn fail(self) {
            match self {
                Self::Healthy => {}
                Self::Static => panic!("recursive layout static string panic"),
                Self::Owned => {
                    std::panic::panic_any(String::from("recursive layout owned string panic"));
                }
            }
        }
    }

    #[derive(Debug)]
    struct RecursiveTextBox(RecursiveLayoutPayload);

    impl flui_foundation::inspect::Inspect for RecursiveTextBox {
        fn kind(&self) -> &'static str {
            "RecursiveTextBox"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl RenderBox for RecursiveTextBox {
        type Arity = flui_foundation::Single;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
        ) -> crate::RenderResult<Size> {
            Ok({
                self.0.fail();
                ctx.layout_child(0, *ctx.constraints())?
            })
        }
    }

    #[derive(Debug)]
    struct RecursiveTextSliver(RecursiveLayoutPayload);

    impl flui_foundation::inspect::Inspect for RecursiveTextSliver {
        fn kind(&self) -> &'static str {
            "RecursiveTextSliver"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl crate::traits::RenderSliver for RecursiveTextSliver {
        type Arity = flui_foundation::Single;
        type ParentData = crate::parent_data::SliverParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut crate::context::SliverLayoutContext<'_, Self::Arity, Self::ParentData>,
        ) -> crate::RenderResult<crate::constraints::SliverGeometry> {
            Ok({
                self.0.fail();
                let size = ctx.layout_box_child(0, BoxConstraints::tight(Size::new(10.0, 20.0)))?;
                crate::constraints::SliverGeometry::new(size.height, size.height, 0.0)
            })
        }
    }

    #[derive(Debug)]
    struct TextSliverHost(Rc<std::cell::Cell<crate::constraints::SliverGeometry>>);

    impl flui_foundation::inspect::Inspect for TextSliverHost {
        fn kind(&self) -> &'static str {
            "TextSliverHost"
        }

        fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
    }

    impl RenderBox for TextSliverHost {
        type Arity = flui_foundation::Single;
        type ParentData = BoxParentData;

        fn perform_layout(
            &mut self,
            ctx: &mut BoxLayoutContext<'_, Self::Arity, Self::ParentData>,
        ) -> crate::RenderResult<Size> {
            Ok({
                self.0.set(
                    ctx.layout_sliver_child(
                        0,
                        crate::testing::sliver::vertical()
                            .remaining_paint_extent(100.0)
                            .cross_axis_extent(300.0)
                            .viewport_main_axis_extent(100.0)
                            .remaining_cache_extent(120.0)
                            .cache_origin(-20.0)
                            .build(),
                    )?,
                );
                ctx.constraints().biggest()
            })
        }
    }

    fn recursive_box_layout_retires_static_string_and_recovers() {
        recursive_layout_retires_text_and_recovers(false, RecursiveLayoutPayload::Static);
    }

    fn recursive_box_layout_retires_owned_string_and_recovers() {
        recursive_layout_retires_text_and_recovers(false, RecursiveLayoutPayload::Owned);
    }

    fn recursive_sliver_layout_retires_static_string_and_recovers() {
        recursive_layout_retires_text_and_recovers(true, RecursiveLayoutPayload::Static);
    }

    fn recursive_sliver_layout_retires_owned_string_and_recovers() {
        recursive_layout_retires_text_and_recovers(true, RecursiveLayoutPayload::Owned);
    }

    fn recursive_layout_retires_text_and_recovers(sliver: bool, payload: RecursiveLayoutPayload) {
        use crate::constraints::SliverGeometry;
        use crate::error::RenderError;

        let captured = Rc::new(std::cell::Cell::new(SliverGeometry::ZERO));
        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        let constraints = BoxConstraints::tight(Size::new(10.0, 20.0));
        let install = |owner: &mut PipelineOwner, payload| {
            let root = if sliver {
                owner
                    .render_tree_mut()
                    .insert_box(Box::new(TextSliverHost(Rc::clone(&captured))))
            } else {
                owner
                    .render_tree_mut()
                    .insert_box(Box::new(RecursiveTextBox(payload)))
            };
            let parent = if sliver {
                owner
                    .render_tree_mut()
                    .insert_sliver_child(root, Box::new(RecursiveTextSliver(payload)))
                    .expect("sliver parent attaches to host")
            } else {
                root
            };
            owner
                .render_tree_mut()
                .insert_box_child(parent, Box::new(SemanticBox::empty()))
                .expect("attached child exercises recursive non-leaf layout");
            root
        };
        let root = install(&mut owner, payload);
        let result = owner.layout_dirty_root(root, constraints);
        if sliver {
            result.expect("host completes with failed sliver's stand-in");
            assert_eq!(captured.get(), SliverGeometry::ZERO);
            assert!(
                owner
                    .render_tree()
                    .get(root)
                    .expect("host remains installed")
                    .geometry_degraded(),
                "host reports its failed descendant geometry"
            );
        } else {
            assert!(matches!(result, Err(RenderError::Poisoned { .. })));
        }
        owner.render_tree_mut().remove_recursive(root);
        let replacement = install(&mut owner, RecursiveLayoutPayload::Healthy);
        assert_eq!(
            owner
                .layout_dirty_root(replacement, constraints)
                .expect("healthy replacement layouts after containment"),
            Size::new(10.0, 20.0)
        );
        if sliver {
            assert_eq!(captured.get().paint_extent, 20.0);
            assert!(
                !owner
                    .render_tree()
                    .get(replacement)
                    .expect("replacement host remains installed")
                    .geometry_degraded(),
                "healthy descendant geometry clears degradation"
            );
        }
    }

    /// A panicking `paint` call is contained in its frame: the frame commits,
    /// and the owner hands over one report naming the node. The owner stays
    /// usable: a paint mark of the node paints it once more, and the panic of
    /// the same failure streak queues no second report.
    fn test_run_frame_contains_a_paint_panic() {
        use crate::constraints::BoxConstraints;
        use crate::pipeline::PaintPanicSite;

        // Silence the default panic hook for the duration of this test
        // so cargo test output isn't polluted by the intentional panic.
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));

        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        let root_id = owner.insert(Box::new(PanickingPaintBox::new())
            as Box<dyn crate::traits::RenderObject<crate::protocol::BoxProtocol>>);
        owner.set_root_id(Some(root_id));
        // Root layout needs binding constraints on the first frame; without
        // them run_layout skips the dirty entry, NEEDS_LAYOUT stays set, and
        // the paint guard correctly skips paint —
        // which would make this test miss the intentional paint panic.
        owner.set_root_constraints(Some(BoxConstraints::new(0.0, 200.0, 0.0, 200.0)));

        let mut scene = crate::testing::SceneHost::new();
        let result = scene.run_frame(&mut owner);

        std::panic::set_hook(prev);

        result.expect("a paint panic is contained in its frame");
        let taken = owner.take_paint_panics();
        assert_eq!(taken.panics.len(), 1, "one report: {taken:?}");
        assert_eq!(taken.panics[0].render_id, root_id);
        assert_eq!(taken.panics[0].render_object, "PanickingPaintBox");
        assert_eq!(taken.panics[0].site, PaintPanicSite::Paint);
        assert_eq!(
            taken.panics[0].payload_text.as_deref(),
            Some("PanickingPaintBox::paint_raw -- intentional test panic")
        );
        assert_eq!(taken.unreported, 0);

        // A paint mark of the node is an invalidation of its own: the next
        // frame paints it again, which panics again in the same streak.
        owner.mark_needs_paint(root_id);

        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));
        let second_result = scene.run_frame(&mut owner);
        std::panic::set_hook(prev);

        second_result.expect("the repeated panic is contained too");
        assert!(
            owner.take_paint_panics().panics.is_empty(),
            "a streak is reported once"
        );

        // The owner is back at Idle after the second frame and can be
        // dropped cleanly.
        drop(owner);
    }

    /// A panicking `perform_layout_raw` surfaces as
    /// `RenderError::Poisoned { .. }` through
    /// `RenderEntry::layout`. This verifies the catch_unwind wrapper on
    /// the layout call site.
    ///
    /// This row isolates direct leaf layout through `layout_leaf_only`.
    /// The recursive rows in the same matrix drive `layout_dirty_root`
    /// with registered children to cover non-leaf Box and Sliver layout.
    fn test_render_entry_layout_catches_panic() {
        render_entry_layout_catches_text_panic(PanickingLayoutBox::new());
    }

    fn render_entry_layout_catches_owned_string_panic() {
        render_entry_layout_catches_text_panic(PanickingLayoutBox {
            owned_payload: true,
        });
    }

    fn render_entry_layout_catches_text_panic(render_object: PanickingLayoutBox) {
        use crate::error::RenderError;
        use crate::storage::RenderEntry;
        use flui_foundation::geometry::Size;

        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(|_| {}));

        let mut entry = RenderEntry::<crate::protocol::BoxProtocol>::new(Box::new(render_object)
            as Box<dyn crate::traits::RenderObject<crate::protocol::BoxProtocol>>);

        let result = {
            let text = crate::pipeline::TextContextHandle::standalone();
            entry.layout_leaf_only(
                crate::constraints::BoxConstraints::tight(Size::ZERO),
                text.source(),
                false,
            )
        };

        std::panic::set_hook(prev);

        let err = result.expect_err("perform_layout_raw should panic, surface as Err");
        match err {
            RenderError::Poisoned { render_object } => {
                assert_eq!(render_object, "PanickingLayoutBox");
            }
            other => panic!("expected RenderError::Poisoned, got {other:?}"),
        }

        // After a poisoned layout, the entry's NEEDS_LAYOUT flag is
        // still set (geometry was never updated).
        assert!(
            entry.needs_layout(),
            "needs_layout should remain true on the panic path"
        );
    }

    // ========================================================================
    // PipelineOwner::mark_needs_layout walk tests
    // ========================================================================
    //
    // Verifies the `mark_needs_layout` walk shape:
    //   - propagation walks the ancestor chain
    //   - flag is set on every visited node (NEEDS_LAYOUT)
    //   - propagation stops at the first relayout boundary or root
    //   - dirty.needs_layout receives exactly the boundary id
    //   - re-marking an already-dirty node is a no-op
    //   - stale RenderIds (post-removal) terminate the walk silently

    /// An error that names a node leaves the owner with the path from that node up through its
    /// ancestors and where the node's view was created; one that names no node, or a node that is
    /// gone, carries no path.
    ///
    /// Fails when the owner wraps without a context: the path is empty, the site is unknown.
    #[test]
    fn an_error_naming_a_node_carries_its_path_and_creation_site() {
        let mut owner = PipelineOwner::new(crate::pipeline::TextContextHandle::standalone());
        let root = owner.set_root_render_object(Box::new(SemanticBox::labeled("root")));
        let middle = owner
            .render_tree_mut()
            .insert_box_child(root, Box::new(SemanticBox::labeled("middle")))
            .expect("middle inserts");
        let leaf = owner
            .render_tree_mut()
            .insert_box_child(middle, Box::new(SemanticBox::labeled("leaf")))
            .expect("leaf inserts");
        let site = flui_foundation::CreationSite::here();
        owner
            .render_tree_mut()
            .get_mut(leaf)
            .expect("leaf is in the tree")
            .set_creation_site(site);

        let named = owner.in_tree(crate::error::RenderError::layout_cycle(leaf));
        let path: Vec<_> = named
            .context()
            .path()
            .iter()
            .map(flui_foundation::PathEntry::id)
            .collect();
        assert_eq!(
            path,
            [leaf, middle, root].map(flui_foundation::inspect::InspectId::from),
            "the node first, then its ancestors"
        );
        assert_eq!(named.context().site().line(), site.line());
        assert!(
            named.to_string().contains(" < "),
            "the message names the ancestors: {named}"
        );

        let anonymous = owner.in_tree(crate::error::RenderError::ViewportOffsetChanged);
        assert!(
            anonymous.context().path().is_empty(),
            "an error that names no node has no path"
        );
        let gone = owner.in_tree(crate::error::RenderError::NodeNotFound(
            flui_foundation::RenderId::new_gen(999, flui_foundation::generation::Generation::FIRST),
        ));
        assert!(
            gone.context().is_empty(),
            "a node that is not in the tree has no path"
        );
    }
}
