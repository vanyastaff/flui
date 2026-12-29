//! RenderingBinding - the glue between the render trees and the FLUI engine.
//!
//! It holds a presentation's root pipeline owner and its first-frame gate.
//!
//! # Architecture
//!
//! ```text
//! RenderingBinding
//!   ├── root_pipeline_owner   - Root of PipelineOwner tree
//!   └── first-frame gate      - defer_first_frame / allow_first_frame
//! ```
//!
//! # Usage
//!
//! For most applications, use `UiRuntime` instead ([`crate::ui_runtime`]),
//! which owns this binding plus widgets support per window. Use
//! `RenderingBinding` directly only when working with the rendering
//! layer without widgets.

use flui_foundation::generation::SealRefused;
use flui_foundation::panic::catch;
use std::cell::Cell;

use flui_foundation::geometry::Offset;
use flui_interaction::pointer::{HitMetadata, HitTestResult};

/// The marked render ancestors of an embedded surface's root, nearest first.
pub(crate) type EnclosingMarks = smallvec::SmallVec<[(flui_foundation::RenderId, HitMetadata); 2]>;
use flui_rendering::pipeline::{PipelineCell, PipelineOwner, TextContextHandle};

/// The hit metadata render object `id` marks its hit entries with: what a hit path would carry
/// for it (ADR-0424 §2). `None` for an object that publishes none, or one no longer in the
/// tree. Runs the render object's `targets`, which may panic.
pub(crate) fn render_metadata(
    owner: &PipelineOwner,
    id: flui_foundation::RenderId,
) -> Option<HitMetadata> {
    owner
        .render_tree()
        .get(id)
        .and_then(|node| match node.as_box() {
            Some(entry) => entry.render_object().targets().metadata,
            None => node
                .as_sliver()
                .and_then(|entry| entry.render_object().targets().metadata),
        })
}

/// Shared body for [`RenderingBinding::redirty_root_for_represent`]:
/// operates on the bare [`PipelineCell`] (rather than requiring a full
/// `RenderingBinding` reference) so a caller that only holds that
/// handle can reuse the identical logic instead of re-deriving it.
pub(crate) fn redirty_pipeline_root(pipeline_owner: &PipelineCell) {
    let render_invalidation_handle = pipeline_owner.with(|root_owner| {
        root_owner
            .root_id()
            .and_then(|root_id| root_owner.local_render_invalidation_handle(root_id))
    });
    if let Some(handle) = render_invalidation_handle
        && let Err(e) = handle.mark_needs_layout()
    {
        tracing::warn!(
            error = ?e,
            "redirty_root_for_represent: failed to re-mark the root dirty; \
             the withheld/re-enabled content may not present until \
             something else dirties the tree",
        );
    }
}

/// How the render tree answered [`RenderingBinding::hit_test`].
#[derive(Debug)]
#[must_use = "a busy tree or a contained panic is lost if the answer is dropped"]
#[expect(
    clippy::exhaustive_enums,
    reason = "a caller acts on each answer, and a `_` arm would lose a busy tree or a contained panic"
)]
pub enum ViewHitTest {
    /// The walk ran; the result holds its path.
    ///
    /// A render object whose hit test panicked counted as a miss, and the
    /// first such payload is here for the caller to resume once the event
    /// has been delivered to the path.
    Answered {
        /// The first contained render-object panic, if any.
        panic: Option<flui_foundation::panic::CaughtPanic>,
    },
    /// The tree cannot answer now — its layout is withdrawn (before the
    /// first complete frame, or after a failed one) or a frame phase has it
    /// checked out. The result is untouched: an empty path here would claim
    /// that nothing is under the position.
    TreeBusy,
}

// ============================================================================
// RenderingBinding
// ============================================================================
/// Concrete binding for applications using the Rendering framework directly.
///
/// This is the glue that binds the framework to the FLUI engine.
/// For widget-based applications, use `UiRuntime` instead.
///
/// # Responsibilities
///
/// - Holding the root [`PipelineOwner`] tree
/// - Hit testing that tree for input and the agent
/// - The first-frame deferral gate
///
/// Whether semantics are enabled belongs to each presentation's
/// `SemanticsHost` (`crate::semantics_host`), which the platform's
/// accessibility bridge sets; the pipeline owner's own switch is
/// `PipelineOwner::set_semantics_enabled`.
///
/// # Thread Safety
///
/// Owner-thread-confined (`!Send + !Sync`): its state is `Cell`s,
/// and a `PipelineOwner` belongs to exactly one presentation on exactly one
/// thread (ADR-0323 §1).
///
/// This is enforced at compile time, not by convention -- pinned by
/// `assert_not_impl_any!(PipelineCell: Send, Sync)` and
/// `assert_not_impl_any!(PipelineOwner: Send, Sync)` in
/// `flui_rendering::pipeline::owner::cell`'s own tests. A clone taken from
/// this binding cannot cross a thread boundary: `tests/ui/binding_pipeline_is_not_send.rs`
/// pins the diagnostic, beside a valid local caller (`tests/compiler_guards.rs`).
pub struct RenderingBinding {
    /// Root of the PipelineOwner tree (shared with the owning `UiRuntime`'s
    /// presentation).
    root_pipeline_owner: PipelineCell,

    /// Outstanding [`RenderingBinding::defer_first_frame`] calls.
    first_frame_deferred_count: Cell<u32>,

    /// Whether the first frame has been sent.
    first_frame_sent: Cell<bool>,
}

impl std::fmt::Debug for RenderingBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RenderingBinding")
            .field(
                "first_frame_deferred_count",
                &self.first_frame_deferred_count.get(),
            )
            .field("first_frame_sent", &self.first_frame_sent.get())
            .finish_non_exhaustive()
    }
}

impl RenderingBinding {
    /// Creates a rendering binding with its own [`PipelineOwner`], measuring
    /// text through `text`.
    ///
    /// # Errors
    ///
    /// [`SealRefused`] when the render id domain's table leases the owner no seal
    /// (ADR-0565 §3).
    pub fn new(text: TextContextHandle) -> Result<Self, SealRefused> {
        PipelineOwner::try_new(text).map(|owner| Self::new_with_pipeline(PipelineCell::new(owner)))
    }

    /// Creates a rendering binding over `pipeline_owner`, the same
    /// [`PipelineCell`] the owning presentation's elements use, so one
    /// `PipelineOwner` serves both.
    pub fn new_with_pipeline(pipeline_owner: PipelineCell) -> Self {
        Self {
            root_pipeline_owner: pipeline_owner,
            first_frame_deferred_count: Cell::new(0),
            first_frame_sent: Cell::new(false),
        }
    }

    // ========================================================================
    // First Frame Deferral
    //
    // This is the ONE canonical implementation of the first-frame deferral
    // gate. Every consumer (`send_frames_to_engine` below and
    // `UiRuntime::defer_first_frame` / `allow_first_frame` /
    // `send_frames_to_engine` in `crates/flui-runtime/src/ui_runtime/`, which
    // the production `render_frame` path actually calls) forwards to this struct.
    //
    // # First-frame gate
    //
    // `send_frames_to_engine` is `first_frame_sent || deferred_count == 0`.
    // Layout and paint always run; only the composite-to-engine
    // step is gated. The production split lives in `UiRuntime::
    // render_frame` (`crates/flui-runtime/src/ui_runtime/`): the
    // build/layout/paint pipeline always runs in `draw_frame_entered`, and
    // only the GPU `render_scene` (present) call is gated on
    // `send_frames_to_engine`. `run_frame` does not yet gate its own
    // semantics phase behind this flag — a documented, narrower scope for
    // this unit, not a silent gap.
    // ========================================================================

    /// Tell the framework to not send the first frames to the engine until
    /// there is a corresponding call to
    /// [`allow_first_frame`](Self::allow_first_frame).
    ///
    /// Call this to perform asynchronous initialization work before the first
    /// frame is rendered (which takes down the splash screen). The framework
    /// will still do all the work to produce frames, but those frames are never
    /// sent to the engine and will not appear on screen.
    ///
    /// Calling this has no effect after the first frame has been sent.
    ///
    /// # Panics
    ///
    /// Panics when the deferral count is exhausted, preserving all existing deferrals.
    pub fn defer_first_frame(&self) {
        let count = self
            .first_frame_deferred_count
            .get()
            .checked_add(1)
            .expect("first-frame deferral count exhausted");
        self.first_frame_deferred_count.set(count);
    }

    /// Called after [`defer_first_frame`](Self::defer_first_frame) to tell
    /// the framework that it is ok to send the first frame to the engine now.
    ///
    /// For best performance, this method should only be called while the
    /// scheduler phase is idle.
    ///
    /// This method may only be called once for each corresponding call
    /// to [`defer_first_frame`](Self::defer_first_frame).
    ///
    /// # Panics
    ///
    /// Panics if called without a matching prior
    /// [`defer_first_frame`](Self::defer_first_frame) call (i.e. the deferred
    /// count is already zero) — a caller-contract violation.
    pub fn allow_first_frame(&self) {
        let count = self
            .first_frame_deferred_count
            .get()
            .checked_sub(1)
            .expect("allow_first_frame called without matching defer_first_frame");
        self.first_frame_deferred_count.set(count);

        // Schedule a warm-up frame even if the count is not down to zero
        // yet: removing one deferral may uncover a NEW one further down the
        // widget tree (a subtree that only registers its own
        // `defer_first_frame` once an outer one clears), so every
        // `allow_first_frame` call gets a pass, not just the last.
        //
        // The withheld frame(s) already ran build/layout/paint while
        // deferred (the pipeline work happens unconditionally — see the
        // module note above `defer_first_frame`); their dirty flags are
        // already clear by the time the deferral lifts. There is no
        // retained-scene re-present, so without re-marking the root dirty
        // the warm-up frame would find nothing to do and the withheld
        // content would sit blank until some UNRELATED input dirtied the
        // tree. See
        // [`redirty_root_for_represent`](Self::redirty_root_for_represent).
        if !self.first_frame_sent.get() {
            self.redirty_root_for_represent();
        }
    }

    /// Re-dirty the root so the next frame actually produces content,
    /// without depending on some UNRELATED input dirtying the tree first.
    ///
    /// A frame with nothing dirty (see the first-frame-deferral module note
    /// above)
    /// produces `FramePaintOutcome::Idle`, not a repeat of the last
    /// `Scene`. [`allow_first_frame`] (a deferred frame becoming presentable)
    /// hits this: the withheld frames were never shown, so nothing on screen
    /// holds their content. A presentation restored after a suspension does
    /// not: the window system still shows its last frame (ADR-0449).
    ///
    /// Routed through [`PipelineOwner::local_render_invalidation_handle`].
    /// This binding belongs to the UI owner. The root's attachment retains
    /// the layout mark before waking, so external channel pressure cannot
    /// discard the request to present again.
    ///
    /// [`allow_first_frame`]: Self::allow_first_frame
    pub fn redirty_root_for_represent(&self) {
        redirty_pipeline_root(self.root_pipeline_owner());
    }

    /// Call this to pretend that no frames have been sent to the engine yet.
    ///
    /// This is useful for tests that want to call [`Self::defer_first_frame`] and
    /// [`Self::allow_first_frame`] since those methods only have an effect if no
    /// frames have been sent to the engine yet.
    pub fn reset_first_frame_sent(&self) {
        self.first_frame_sent.set(false);
    }

    /// Latch that the first frame has been sent to the engine.
    ///
    /// Set unconditionally
    /// once `send_frames_to_engine()` is found `true` during a frame —
    /// regardless of whether that particular frame painted anything.
    /// Idempotent: once latched, [`Self::send_frames_to_engine`] stays
    /// `true` forever (barring [`Self::reset_first_frame_sent`], a test-only
    /// escape hatch), so calling this again is a harmless no-op.
    pub fn mark_first_frame_sent(&self) {
        self.first_frame_sent.set(true);
    }
}

// ============================================================================
// Hit testing and the frame gate
// ============================================================================

impl RenderingBinding {
    /// Hit tests at `position` in this binding's render tree.
    ///
    /// `query` names the pointer asking, whose minimum target expanded hit
    /// areas follow, and the time every track on the path is read at; a
    /// [`PointerKind`](flui_interaction::events::PointerKind) alone reads them
    /// at rest (ADR-0439 §4). The answer says whether the tree could be asked
    /// at all; see [`ViewHitTest`].
    pub fn hit_test(
        &self,
        result: &mut HitTestResult,
        position: Offset,
        query: impl Into<flui_rendering::pipeline::HitQuery>,
    ) -> ViewHitTest {
        let query = query.into();
        self.contained_walk(|owner| owner.hit_test(position, query, result))
    }

    /// Whether something in the tree takes a pointer at `position` for itself: an answer to the
    /// one that shows the tree over content of its own. A region that lets the pointer through
    /// ([`HitTestBehavior::Translucent`](flui_interaction::pointer::HitTestBehavior::Translucent))
    /// takes nothing. `None` when the tree cannot answer now ([`ViewHitTest::TreeBusy`]).
    ///
    /// Of a render object that panics the event's own hit test tells. Here what was hit before it, a
    /// translucent region too, answers for it.
    pub(crate) fn takes_pointer_at(
        &self,
        position: Offset,
        query: flui_rendering::pipeline::HitQuery,
    ) -> Option<bool> {
        let mut result = HitTestResult::new();
        let mut taken = false;
        let shown = self.contained_walk(|owner| {
            taken = owner.hit_test(position, query, &mut result);
            taken
        });
        match shown {
            ViewHitTest::Answered { panic: None } => Some(taken),
            // The walk unwound with its answer.
            ViewHitTest::Answered {
                panic: Some(caught),
            } => {
                flui_foundation::panic::discard_payload(caught.into_payload());
                Some(!result.is_empty())
            }
            ViewHitTest::TreeBusy => None,
        }
    }

    /// Hit tests what the window shows at `position` of its content, the pages of its popups over
    /// its tree and past its edge ([`PipelineOwner::hit_test_with_popups`]): where a drag is told of.
    pub(crate) fn hit_test_with_popups(
        &self,
        result: &mut HitTestResult,
        position: Offset,
        query: flui_rendering::pipeline::HitQuery,
    ) -> ViewHitTest {
        self.contained_walk(|owner| owner.hit_test_with_popups(position, query, result))
    }

    /// [`hit_test`](Self::hit_test) of the subtree under `root`, at
    /// `position` in `root`'s own local coordinates
    /// ([`PipelineOwner::hit_test_from`]): the tree an embedded surface shows
    /// (ADR-0207 §5). A `root` the window does not show (removed, a sliver,
    /// not placed by an ancestor's last layout, left out by an ancestor's last
    /// paint as an `Offstage` child is, under a hidden follower) answers with
    /// an empty path. An ancestor that declines the window's hit test
    /// (`IgnorePointer`, `AbsorbPointer`, a clip) does not govern the subtree.
    pub fn hit_test_from(
        &self,
        result: &mut HitTestResult,
        root: flui_foundation::RenderId,
        position: Offset,
        query: impl Into<flui_rendering::pipeline::HitQuery>,
    ) -> ViewHitTest {
        let query = query.into();
        self.contained_walk(|owner| owner.hit_test_from(root, position, query, result))
    }

    /// The render ancestors of `root` that carry hit metadata, nearest first, with their
    /// marks: what the window's tree holds around the subtree an embedded surface shows, which
    /// that surface's hit path does not (ADR-0424 §3). Reading a mark runs the render
    /// object's `metadata`, whose panic is the answer's payload.
    pub(crate) fn enclosing_marks(
        &self,
        root: flui_foundation::RenderId,
        marks: &mut EnclosingMarks,
    ) -> ViewHitTest {
        self.contained_walk(|owner| {
            let tree = owner.render_tree();
            let mut next = tree.parent(root);
            while let Some(id) = next {
                if let Some(mark) = render_metadata(owner, id) {
                    marks.push((id, mark));
                }
                next = tree.parent(id);
            }
            true
        })
    }

    /// Runs `walk` over the laid-out tree, holding a render object's panic as
    /// the answer's payload.
    fn contained_walk(&self, walk: impl FnOnce(&PipelineOwner) -> bool) -> ViewHitTest {
        // Hits route through the REAL render tree (the pipeline
        // owner's), not the per-view registry — the registry views
        // are bare metric holders with no children, so testing them
        // produced no targets. Leaf-first entries come back from the
        // owner's hit-test walk (RenderState.offset-aware).
        //
        // The position arrives in LOGICAL pixels already: every
        // platform converter normalizes at event build (Win32 divides raw
        // physical coordinates by the scale factor;
        // macOS NSPoint is logical natively). The render tree lives in
        // logical pixels too, so the position passes through unscaled
        // — dividing by the DPR here would shrink every hit a second
        // time on scaled displays.
        //
        // A render object's panic surfaces only after the walk completed the
        // path without it (`PipelineOwner::hit_test`); it is caught here so
        // the caller can deliver to that path first.
        let walk = catch(|| self.root_pipeline_owner.try_with_layout(walk));
        match walk {
            Ok(Some(_hit)) => ViewHitTest::Answered { panic: None },
            Ok(None) => ViewHitTest::TreeBusy,
            Err(payload) => ViewHitTest::Answered {
                panic: Some(payload),
            },
        }
    }

    /// The root pipeline owner of this binding's render tree.
    pub fn root_pipeline_owner(&self) -> &PipelineCell {
        &self.root_pipeline_owner
    }

    /// Whether frames should be sent to the engine.
    ///
    /// If false, the framework does all frame work but doesn't render; the
    /// first frame is deferred this way. Answers `true` once the first frame
    /// has been sent, or while no first-frame deferral is outstanding.
    pub fn send_frames_to_engine(&self) -> bool {
        self.first_frame_sent.get() || self.first_frame_deferred_count.get() == 0
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    // `RenderingBinding` is no longer singleton-backed — each test
    // below constructs its own, independent instance instead of sharing a
    // process-wide one, so there is nothing left for a test lock to
    // serialize.

    /// The gate withholds frames while any deferral is held, lifts when the
    /// last is released, and once a frame has been sent stays open: a later
    /// deferral has no effect. The production frame path consults it through
    /// `UiRuntime::render_frame`
    /// (`deferred_painted_frame_waits_for_the_later_present_to_commit`).
    fn the_gate_follows_its_deferrals_until_a_frame_is_sent() {
        let binding =
            RenderingBinding::new(TextContextHandle::standalone()).expect("a seal is free");
        assert!(binding.send_frames_to_engine(), "nothing is deferred");

        binding.defer_first_frame();
        binding.defer_first_frame();
        assert!(!binding.send_frames_to_engine());
        binding.allow_first_frame();
        assert!(!binding.send_frames_to_engine(), "one deferral remains");
        binding.allow_first_frame();
        assert!(binding.send_frames_to_engine(), "every deferral released");

        binding.mark_first_frame_sent();
        binding.defer_first_frame();
        assert!(
            binding.send_frames_to_engine(),
            "a deferral after the first frame was sent has no effect"
        );
    }

    fn an_exhausted_deferral_count_preserves_all_existing_deferrals() {
        let binding =
            RenderingBinding::new(TextContextHandle::standalone()).expect("a seal is free");
        // Exhausting the public counter would require billions of calls. Seed
        // this failure boundary, then exercise only the public gate operations.
        binding.first_frame_deferred_count.set(u32::MAX);
        for _ in 0..2 {
            assert!(
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    binding.defer_first_frame();
                }))
                .is_err()
            );
            assert!(!binding.send_frames_to_engine());
        }
        binding.allow_first_frame();
        assert!(
            !binding.send_frames_to_engine(),
            "other deferrals remain live"
        );
        binding.defer_first_frame();
        assert!(!binding.send_frames_to_engine());
    }

    #[test]
    fn the_first_frame_gate_counts_deferrals() {
        crate::table_test::run_table(
            "the_first_frame_gate_counts_deferrals",
            &[
                (
                    "the_gate_follows_its_deferrals_until_a_frame_is_sent",
                    the_gate_follows_its_deferrals_until_a_frame_is_sent,
                ),
                (
                    "an_exhausted_deferral_count_preserves_all_existing_deferrals",
                    an_exhausted_deferral_count_preserves_all_existing_deferrals,
                ),
            ],
        );
    }
}
