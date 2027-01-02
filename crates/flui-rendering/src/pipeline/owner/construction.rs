//! Constructors and the frame orchestration of `PipelineOwner`.

use flui_layer::SceneWriter;
use rustc_hash::{FxHashMap, FxHashSet};

use flui_foundation::generation::SealRefused;
#[cfg(any(test, feature = "testing"))]
use flui_foundation::{SealedDomain, generation::SealPool, markers};

use crate::storage::RenderTree;

use crate::pipeline::{
    TextContextHandle, handle::DirtySender, notifier::SharedNotifier, scheduler::DirtyTracker,
};

use super::{DEFAULT_DIRTY_CHANNEL_CAPACITY, PipelineOwner, drafts};

impl PipelineOwner {
    /// Creates a new pipeline owner with the
    /// default dirty-channel capacity (`DEFAULT_DIRTY_CHANNEL_CAPACITY`,
    /// 256), measuring text through `text`, on a seal of the render id
    /// domain's table: an id it mints resolves in no other owner (ADR-0565).
    ///
    /// `text` is lent to every measurement this pipeline makes: layout,
    /// intrinsics, dry layout and dry baselines (ADR-0416 §3). A
    /// UI runtime passes the context it built over the app's font collection; a
    /// pipeline with no UI runtime behind it passes
    /// [`TextContextHandle::standalone`]. There is no constructor without a
    /// context, so no pipeline measures on one it made up for itself
    /// (`tests/compile_fail/context_free_pipeline.rs`), and no `Default` picks one
    /// (`default_pipeline.rs`): `tests/compile_fail.rs` pins both diagnostics beside a
    /// passing context-backed pipeline caller.
    ///
    /// # Errors
    ///
    /// [`SealRefused`] when the table has no seal to lease: 4 095 owners
    /// live, or every seal is spent. Nothing is built then.
    pub fn try_new(text: TextContextHandle) -> Result<Self, SealRefused> {
        Self::try_new_with_capacity(DEFAULT_DIRTY_CHANNEL_CAPACITY, text)
    }

    /// Writes each layout and each paint of this owner's tree into `track` while a strong handle
    /// of it lives (ADR-0603 §2). A window has one time line: a later track takes the place of an
    /// earlier one.
    pub fn track_work(&mut self, track: &std::rc::Rc<flui_foundation::work_track::WorkTrack>) {
        self.work_track = std::rc::Rc::downgrade(track);
    }

    /// Creates a new pipeline owner with a custom
    /// dirty-channel capacity, measuring text through `text` (see
    /// [`Self::try_new`]). Use this when the default 256 doesn't match the
    /// producer profile.
    ///
    /// # Errors
    ///
    /// As [`Self::try_new`].
    pub fn try_new_with_capacity(
        dirty_channel_capacity: usize,
        text: TextContextHandle,
    ) -> Result<Self, SealRefused> {
        RenderTree::try_new().map(|tree| Self::on_tree(dirty_channel_capacity, text, tree))
    }

    /// An owner whose tree leases from `seals`, a test's own table.
    ///
    /// # Errors
    ///
    /// As [`Self::try_new`], for `seals`.
    #[cfg(any(test, feature = "testing"))]
    pub fn try_new_in(
        text: TextContextHandle,
        seals: &'static SealPool<markers::Render>,
    ) -> Result<Self, SealRefused> {
        RenderTree::try_new_in(seals)
            .map(|tree| Self::on_tree(DEFAULT_DIRTY_CHANNEL_CAPACITY, text, tree))
    }

    /// [`Self::try_new`] for a test or a bench, where a panic is the report.
    ///
    /// # Panics
    ///
    /// When the render id domain's table has no seal: more than 4 095 owners
    /// live at once, usually a batch of bench inputs that each hold one.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    #[track_caller]
    pub fn new(text: TextContextHandle) -> Self {
        Self::new_in(text, <markers::Render as SealedDomain>::seals())
    }

    /// [`Self::try_new_with_capacity`] for a test or a bench.
    ///
    /// # Panics
    ///
    /// As [`Self::new`].
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    #[track_caller]
    pub fn new_with_capacity(dirty_channel_capacity: usize, text: TextContextHandle) -> Self {
        let tree = RenderTree::try_new()
            .unwrap_or_else(|refusal| crate::pipeline::owner_bound_refused(refusal));
        Self::on_tree(dirty_channel_capacity, text, tree)
    }

    /// [`Self::try_new_in`] for a test, panicking with the message [`Self::new`] gives.
    ///
    /// # Panics
    ///
    /// As [`Self::new`], for `seals`.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    #[track_caller]
    pub fn new_in(text: TextContextHandle, seals: &'static SealPool<markers::Render>) -> Self {
        Self::try_new_in(text, seals)
            .unwrap_or_else(|refusal| crate::pipeline::owner_bound_refused(refusal))
    }

    /// An owner over `tree`, which leased its seal before anything else was built.
    fn on_tree(dirty_channel_capacity: usize, text: TextContextHandle, tree: RenderTree) -> Self {
        let notifier = SharedNotifier::default();
        let (dirty_sender, dirty_rx) =
            DirtySender::new_pair(dirty_channel_capacity, notifier.clone());
        let local_dirty = super::super::local_invalidation::LocalDirtyInbox::new(notifier.clone());
        let scheduler = DirtyTracker::new(notifier.clone());
        Self {
            // A context lent while a pipeline is built is a measurement
            // building one: seed zero, and the first drain after the loan
            // applies whatever changed, with nothing recorded to lay out.
            fonts_seen: text.fonts_generation().unwrap_or(0),
            text_measurers: crate::pipeline::NodeRecord::default(),
            ratio_readers: crate::pipeline::NodeRecord::default(),
            text_sizing: flui_painting::TextSizing::default(),
            text: crate::pipeline::text_context::PipelineText::new(text),
            relocation_owner_seal: std::rc::Rc::new(super::relocation::RelocationOwnerSeal),
            render_tree: tree,
            transform_paths: super::buffer_pool::BufferPool::default(),
            child_edit_marks: super::tree_edit::ChildEditMarks::default(),
            root_id: None,
            notifier,
            scheduler,
            layout_poison: super::poison::LayoutPoison::default(),
            work_track: std::rc::Weak::new(),
            paint_poison: super::paint_poison::PaintPoison::default(),
            paint_panics: super::paint_panic::PaintPanicQueue::default(),
            baseline_reads: super::baseline_reads::BaselineReads::default(),
            layout_buffers: super::subtree_arena::LayoutBuffers::default(),
            root_constraints: None,
            semantics_root_vacated: false,
            #[cfg(any(test, feature = "testing"))]
            last_semantics_assembly: None,
            semantics_enabled: false,
            semantics_owner: None,
            semantics_regions: super::semantics::RegionIdentities::default(),
            frame_arena: flui_foundation::arena::FrameArena::new(),
            built_arena: flui_foundation::arena::FrameArena::new(),
            semantics_diagnostics: std::collections::VecDeque::new(),
            assistive_focus: flui_semantics::AssistiveFocus::default(),
            #[cfg(any(test, feature = "testing"))]
            unchecked_semantics_diagnostics: Vec::new(),
            semantics_update_callback: None,
            semantics_route_change_sink: None,
            follower_places: super::follower_places::FollowerPlaces::default(),
            input_region_scratch: std::cell::RefCell::default(),
            last_child_paint_orders: FxHashMap::default(),
            leader_watches: std::rc::Rc::default(),
            popups: Vec::new(),
            boundary_records: FxHashMap::default(),
            follower_boundaries: FxHashSet::default(),
            scene_frame: None,
            staged_scene: None,
            paint_scratch: None,
            paint_serials: super::paint::PaintSerials::default(),
            orphans: Vec::new(),
            subtree_buffers: crate::storage::SubtreeBuffers::default(),
            removed_nodes: Vec::new(),
            removal_batch: super::tree_edit::RemovalBatch::default(),
            teardown: super::teardown::Teardown::default(),
            abandoned_nodes: Vec::new(),
            retained_pixel_ratio: flui_foundation::geometry::DevicePixelRatio::ONE,
            unrecorded_paint: false,
            hit_records_revision: 0,
            tracks_settle_at: None,
            settled_tracks: super::paint::SettledTracks::default(),
            device_pixel_ratio: std::rc::Rc::new(std::cell::Cell::new(
                flui_foundation::geometry::DevicePixelRatio::ONE,
            )),
            dirty_sender,
            dirty_rx,
            local_dirty,
            local_drained: Vec::new(),
            #[cfg(any(test, feature = "testing"))]
            semantics_error_once_for_test: None,
            pending_lazy_hosts: std::cell::RefCell::default(),
            counters: super::PipelineCounters::default(),
            #[cfg(any(test, feature = "testing"))]
            probes: crate::testing::ProbeTotals::default(),
        }
    }

    /// Fail the next frame's semantics stage after paint has committed.
    ///
    /// This one-shot integration-test seam is absent from production builds.
    /// It exists so upper-layer frame drivers can verify how they consume a
    /// painted tree and its leader/follower registry when semantics fails.
    #[doc(hidden)]
    #[cfg(any(test, feature = "testing"))]
    pub fn fail_next_semantics_after_paint_for_test(&mut self, error: crate::error::RenderError) {
        self.semantics_error_once_for_test = Some(error);
    }

    // ========================================================================
    // Full-frame orchestrator
    // ========================================================================

    /// Runs a full frame on the owner in place: layout,
    /// paint and semantics, each through its [`FramePass`](super::FramePass).
    /// Returns whether the frame painted: buffered a patch in `writer`, which
    /// the caller applies and reports with
    /// [`scene_applied`](Self::scene_applied).
    ///
    /// The passes hold the order: each phase's `run_*` is a method of its own
    /// pass only. The owner never leaves `self` (ADR-0399), so a panic that
    /// unwinds out of a phase (a `tracing` subscriber, a visual-update
    /// callback) leaves it here with the work that phase kept queued, and the
    /// frame that retries finds it.
    ///
    /// # Errors
    ///
    /// The frame's first [`RenderError`](crate::error::RenderError), with the
    /// path to the node it names when it names one. A patch paint buffered
    /// before a semantics error stays staged: applying it and reporting it
    /// with `scene_applied` presents the paint, and a patch never reported
    /// makes the next paint repaint from the root.
    pub fn run_frame(
        &mut self,
        writer: &mut SceneWriter<'_>,
    ) -> Result<bool, flui_foundation::TreeError<crate::error::RenderError>> {
        self.lay_out_frame()?;
        drafts::hand_over(self);
        self.present_frame(writer)
    }

    /// The first part of [`run_frame`](Self::run_frame): the drain and the layout, after which the
    /// drafts are handed over.
    pub(super) fn lay_out_frame(
        &mut self,
    ) -> Result<(), flui_foundation::TreeError<crate::error::RenderError>> {
        // Observe node-bound cross-thread invalidation before any phase runs —
        // an async decode that finished while the app idled lands in this
        // frame, not never. The drain keeps every request it accepted.
        self.drain_pending_dirty();

        let mut layout = self.layout_pass();
        let laid_out = layout.run_layout().map_err(|error| layout.in_tree(error));
        // The page this frame shows has taken its texts by now, and one it took away gave its back.
        layout.text.trim();
        laid_out
    }

    /// The last part of [`run_frame`](Self::run_frame): paint and semantics.
    pub(super) fn present_frame(
        &mut self,
        writer: &mut SceneWriter<'_>,
    ) -> Result<bool, flui_foundation::TreeError<crate::error::RenderError>> {
        let mut paint = self.layout_pass().into_paint();
        paint
            .run_paint(writer)
            .map_err(|error| paint.in_tree(error))?;

        // On an error the patch paint buffered stays in `writer` and staged:
        // the caller may still apply it and report it with `scene_applied`;
        // this failed call answers no frame.
        let mut semantics = paint.into_semantics();
        #[cfg(any(test, feature = "testing"))]
        let assembled = match semantics.take_semantics_error_for_test() {
            Some(error) => Err(error),
            None => semantics.run_semantics(),
        };
        #[cfg(not(any(test, feature = "testing")))]
        let assembled = semantics.run_semantics();
        assembled.map_err(|error| semantics.in_tree(error))?;

        let painted = self.staged_scene.is_some();
        if painted {
            self.counters.frames_produced += 1;
        }
        Ok(painted)
    }

    /// Drains the dirty channel and runs the layout phase alone: the layout
    /// pass of the build-during-layout fixpoint (ADR-0017). As with
    /// [`run_frame`](Self::run_frame), the owner stays in `self` on every
    /// exit, an unwind included.
    pub(crate) fn run_layout_alone(
        &mut self,
    ) -> Result<(), flui_foundation::TreeError<crate::error::RenderError>> {
        self.drain_pending_dirty();
        let mut layout = self.layout_pass();
        let laid_out = layout.run_layout().map_err(|error| layout.in_tree(error));
        // A frame ends with a layout that fails, before the pass that lets go of the texts nothing holds.
        if laid_out.is_err() {
            layout.text.trim();
        }
        laid_out
    }

    /// Has the text context let go of the texts nothing holds, unless it is lent: the next
    /// frame does it then.
    pub(super) fn trim_text(&self) {
        self.text.trim();
    }

    /// The text context this pipeline was built with.
    pub(crate) fn text_handle(&self) -> TextContextHandle {
        self.text.clone()
    }

    /// The text context this pipeline was built with, so a test can tell
    /// whose context its layout measures with.
    #[cfg(any(test, feature = "testing"))]
    #[must_use]
    pub fn text_context_for_test(&self) -> &TextContextHandle {
        &self.text
    }
}
