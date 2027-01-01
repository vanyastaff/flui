//! Presentation-local retained numeric preparation, serviced outside tree loans.

use std::num::NonZeroU64;
use std::rc::{Rc, Weak};

use flui_animation::FrameTick;
use flui_foundation::IdMint;
use flui_foundation::geometry::DevicePixelRatio;
use flui_foundation::{PresentationId, TextSizeRequest};
use flui_painting::{
    RetiredTextSizingCohort, TextPreparationPendingError, TextSizing, TextSizingCohort,
    TextSizingKind, TextSizingSource,
};
use flui_rendering::{LayoutPremise, constraints::BoxConstraints, pipeline::PipelineOwner};
use flui_view::__runtime::BuildPremise;
use web_time::{Duration, Instant};

use super::UiRuntime;
use crate::presentation::PresentationState;

const RECEIPT_RETRY: Duration = Duration::from_millis(100);

/// Names one admitted segment of a presentation: a sample or a detached work
/// item answers only the segment it was taken from, never a later one that
/// replaced it. Minted per presentation, never reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SegmentSeal(NonZeroU64);

/// Detached numeric work for one exact retained presentation segment.
/// Dropping a receipt does not erase its accepted frontier.
pub struct TextSizingWork {
    presentation: PresentationId,
    segment: SegmentSeal,
    receipt: Rc<()>,
    source: TextSizingSource,
    requests: Vec<TextSizeRequest>,
}

impl std::fmt::Debug for TextSizingWork {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TextSizingWork")
            .field("presentation", &self.presentation)
            .field("source", &self.source)
            .field("requests", &self.requests)
            .finish_non_exhaustive()
    }
}

impl TextSizingWork {
    /// The exact presentation that retains this segment.
    #[must_use]
    pub fn presentation(&self) -> PresentationId {
        self.presentation
    }
    /// The numeric source whose writer may satisfy these requests.
    #[must_use]
    pub fn source(&self) -> &TextSizingSource {
        &self.source
    }
    /// The owned missing frontier, in measurement discovery order.
    #[must_use]
    pub fn requests(&self) -> &[TextSizeRequest] {
        &self.requests
    }
}

/// Host disposition after servicing a detached frontier.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a host acts on each settlement, and a `_` arm would leave a source waiting"
)]
pub enum TextSizingSettlement {
    /// Numeric answers are already admitted into the exact source.
    Ready,
    /// An accepted native ticket awaits an explicit readiness cue.
    Waiting,
    /// No producer can currently answer this source.
    Unavailable,
    /// Bounded native service stalled; edits can repair unavailable geometry.
    Parked,
}

enum Wait {
    Running,
    Exportable,
    InFlight {
        receipt: Weak<()>,
        retry_at: Instant,
    },
    Waiting,
    Parked,
    Stalled {
        receipt: Weak<()>,
    },
    Resume,
}

pub(crate) struct SavedTextSegment {
    seal: SegmentSeal,
    pub(crate) tick: FrameTick,
    pub(crate) host_time: Instant,
    pub(crate) constraints: BoxConstraints,
    dpr: DevicePixelRatio,
    policy: TextSizing,
    cohort: TextSizingCohort,
    layout: LayoutPremise,
    build: BuildPremise,
    frontier: Option<TextPreparationPendingError>,
    wait: Wait,
    serviced: bool,
    service_attempts: u8,
}

/// The exact retained attempt that supplied a sampling operation's frozen tick.
pub(crate) struct RetainedSample {
    seal: SegmentSeal,
    tick: FrameTick,
}

impl RetainedSample {
    pub(crate) fn tick(&self) -> FrameTick {
        self.tick
    }

    fn matches(&self, current: Option<&SavedTextSegment>) -> bool {
        current.is_some_and(|saved| saved.seal == self.seal)
    }
}

pub(crate) fn retained_sample(presentation: &PresentationState) -> Option<RetainedSample> {
    presentation
        .text_preparation
        .borrow()
        .segment
        .as_ref()
        .map(|saved| RetainedSample {
            seal: saved.seal,
            tick: saved.tick,
        })
}

#[derive(Default)]
pub(crate) struct TextPreparation {
    installed: Option<TextSizingSource>,
    replacement_barrier: bool,
    /// How the text of the last layout a frame completed is sized; `None` before the first.
    laid_out: Option<TextSizingKind>,
    pub(crate) segment: Option<SavedTextSegment>,
    seals: IdMint<NonZeroU64>,
    /// The last finished segment's attempt allocation, which the next
    /// admitted segment reuses.
    retired_cohort: Option<RetiredTextSizingCohort>,
    /// The outcome generation: a new one each time a frame held by the saved
    /// segment may now get past it, `None` before the first. A covered
    /// window's owed frame held here is asked for again once it moved on, or
    /// once the segment's premises no longer accept it ([`outcome`],
    /// ADR-0389).
    outcome: Option<NonZeroU64>,
    /// Mints [`Self::outcome`]. Exhausted, 2^64 changes away, it mints no
    /// more and the generation stands: a frame held by a segment its premises
    /// still accept then waits for its window to be seen, as the AppKit tick
    /// mint's exhaustion arms no tick.
    outcomes: IdMint<NonZeroU64>,
}

impl TextPreparation {
    /// A frame held by the saved segment may now get past it: an answer made
    /// it resumable, or the segment left (withdrawn, replaced, finished).
    fn outcome_moved(&mut self) {
        if let Ok(next) = self.outcomes.next() {
            self.outcome = Some(next);
        }
    }

    pub(crate) fn holds_document_barrier(&self) -> bool {
        self.replacement_barrier
            || self
                .segment
                .as_ref()
                .is_some_and(|segment| !matches!(segment.wait, Wait::Parked | Wait::Stalled { .. }))
    }
    /// How the text of the last layout a frame completed is sized: a policy set since is laid out by
    /// the next frame, and a window that draws none keeps this one.
    pub(crate) fn laid_out(&self) -> Option<TextSizingKind> {
        self.laid_out
    }
    pub(crate) fn installed_policy(&self) -> Option<TextSizing> {
        self.installed.as_ref().map(TextSizingSource::policy)
    }
}

fn accepts(presentation: &PresentationState, saved: &SavedTextSegment) -> bool {
    !presentation.closing_requested.get()
        && presentation.pipeline().with(|owner| {
            owner.accepts_layout_premise(&saved.layout)
                && owner.text_sizing() == &saved.policy
                && owner.device_pixel_ratio().get().to_bits() == saved.dpr.get().to_bits()
        })
        && presentation
            .widgets()
            .with_build_owner(|owner| owner.accepts_build_premise(&saved.build))
}

/// When the saved segment is served next without an answer: its receipt is lost or late. A segment
/// its premises refuse has no such instant, since no export serves it
/// ([`UiRuntime::take_text_sizing_frontiers`]): the next frame withdraws it, and a host that woke
/// for it would wake again at once for as long as no frame runs.
pub(crate) fn next_wake(presentation: &PresentationState) -> Option<Instant> {
    let state = presentation.text_preparation.borrow();
    let saved = state.segment.as_ref()?;
    match &saved.wait {
        Wait::InFlight { retry_at, .. } if accepts(presentation, saved) => Some(*retry_at),
        _ => None,
    }
}

/// A late observer can admit new input after retained compatibility was checked.
/// Observe it without draining queues or invoking another observer in this turn.
pub(crate) fn retained_needs_reconciliation(
    presentation: &PresentationState,
    constraints: BoxConstraints,
    expected: Option<&RetainedSample>,
) -> bool {
    let state = presentation.text_preparation.borrow();
    expected.is_some_and(|sample| !sample.matches(state.segment.as_ref()))
        || state.segment.as_ref().is_some_and(|saved| {
            saved.constraints != constraints
                || !accepts(presentation, saved)
                || presentation
                    .pipeline()
                    .with(PipelineOwner::has_pending_invalidations)
        })
}

/// Withdraw an obsolete retained attempt and report that its sampled premises
/// can no longer be used. A caller after the pre-phase defers to a fresh sample.
pub(crate) fn reconcile_with_recovery(
    presentation: &PresentationState,
    constraints: BoxConstraints,
    expected: Option<&RetainedSample>,
    recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
) -> bool {
    presentation.pipeline().with_mut(|owner| {
        owner.drain_pending_dirty_with_recovery(recovery);
    });
    let compatible = {
        let state = presentation.text_preparation.borrow();
        expected.is_none_or(|sample| sample.matches(state.segment.as_ref()))
            && state.segment.as_ref().is_none_or(|saved| {
                saved.constraints == constraints && accepts(presentation, saved)
            })
    };
    if !compatible {
        withdraw_for_retry(presentation, recovery);
    }
    !compatible
}

/// What a frame of a presentation would meet in its text preparation, as a
/// held owed frame weighs it (ADR-0389): read by [`outcome`], with no side
/// effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PreparationOutcome {
    /// Moves on when an answer makes the saved segment resumable or the
    /// segment leaves (withdrawn, replaced, finished); 0 before the first.
    pub(crate) generation: u64,
    /// Whether the saved segment's premises still accept it, `true` with no
    /// segment saved. A segment they no longer accept (a build, the layout,
    /// the text-sizing policy or the scale moved since it was saved) holds no
    /// frame for long: no answer settles it and no export serves it, and the
    /// next frame's reconciliation withdraws it.
    pub(crate) premises_hold: bool,
}

impl PreparationOutcome {
    /// Whether a frame held at `generation` may now get past the
    /// preparation: the generation moved on, or the segment holding it is no
    /// longer accepted. A premise moved during the holding frame's own
    /// sampling moves the generation, through that frame's revalidation
    /// before drawing; one moved after it is found by the premises.
    pub(crate) fn releases(self, generation: u64) -> bool {
        self.generation != generation || !self.premises_hold
    }
}

/// What a frame of `presentation` would meet in its text preparation now: the
/// one reader of "may a held frame get past the preparation" (ADR-0389).
pub(crate) fn outcome(presentation: &PresentationState) -> PreparationOutcome {
    let state = presentation.text_preparation.borrow();
    PreparationOutcome {
        generation: state.outcome.map_or(0, NonZeroU64::get),
        premises_hold: state
            .segment
            .as_ref()
            .is_none_or(|saved| accepts(presentation, saved)),
    }
}

pub(crate) fn can_run(presentation: &PresentationState) -> bool {
    presentation
        .text_preparation
        .borrow()
        .segment
        .as_ref()
        .is_none_or(|saved| matches!(saved.wait, Wait::Resume))
}

/// Whether a layout waits here for text sizes, answered or not: no frame has drawn it yet.
pub(crate) fn holds_layout(presentation: &PresentationState) -> bool {
    presentation.text_preparation.borrow().segment.is_some()
}

/// Reject the old receipt and reopen layout without acknowledging its geometry.
/// Establish replacement custody before retiring the abandoned cohort.
pub(crate) fn withdraw_for_retry(
    presentation: &PresentationState,
    recovery: &mut flui_foundation::panic::RecoveryScope<'_>,
) {
    let retired = {
        let mut state = presentation.text_preparation.borrow_mut();
        state.replacement_barrier = true;
        state.outcome_moved();
        state.segment.take()
    };
    presentation.pipeline().withdraw_layout();
    presentation
        .pipeline()
        .with_mut(PipelineOwner::resume_retained_layout);
    presentation.text_input().set_transaction_open(true);
    // The saved segment owns closed framework values. Cancellation must release
    // its numeric answer pins even while preserving an earlier opaque failure.
    recovery.run_classified(flui_foundation::panic::FailureClass::Unknown, |_| {
        drop(retired);
    });
}

pub(crate) fn admit(
    presentation: &PresentationState,
    constraints: BoxConstraints,
    now: Instant,
) -> bool {
    if let Some(saved) = presentation.text_preparation.borrow_mut().segment.as_mut() {
        saved.wait = Wait::Running;
        presentation
            .pipeline()
            .with_mut(PipelineOwner::resume_retained_layout);
        return false;
    }
    let policy = presentation
        .pipeline()
        .with(|owner| owner.text_sizing().clone());
    let retired = presentation
        .text_preparation
        .borrow_mut()
        .retired_cohort
        .take();
    let cohort = match retired {
        Some(retired) => policy.begin_cohort_in(retired),
        None => policy.begin_cohort(),
    };
    let attempt_policy = cohort.policy();
    presentation.pipeline().with_mut(|owner| {
        let _ = owner.set_text_sizing(attempt_policy);
        owner.set_root_constraints(Some(constraints));
    });
    let seal = presentation
        .text_preparation
        .borrow()
        .seals
        .next()
        .map(SegmentSeal)
        .expect("BUG: a presentation admits fewer than 2^64 text segments");
    let saved = SavedTextSegment {
        seal,
        tick: presentation
            .sampled_motion_tick
            .get()
            .expect("BUG: admitted segment has a sampled tick"),
        host_time: now,
        constraints,
        dpr: presentation
            .pipeline()
            .with(PipelineOwner::device_pixel_ratio),
        policy,
        cohort,
        layout: presentation.pipeline().with(PipelineOwner::layout_premise),
        build: presentation
            .widgets()
            .with_build_owner(flui_view::__runtime::BuildOwner::build_premise),
        frontier: None,
        wait: Wait::Running,
        serviced: false,
        service_attempts: 0,
    };
    let mut state = presentation.text_preparation.borrow_mut();
    state.segment = Some(saved);
    state.replacement_barrier = false;
    true
}

pub(crate) fn pending(
    presentation: &PresentationState,
    frontier: TextPreparationPendingError,
) -> bool {
    let registered =
        presentation.text_preparation.borrow().installed.as_ref() == Some(&frontier.policy_source);
    let layout = presentation.pipeline().with(PipelineOwner::layout_premise);
    let build = presentation
        .widgets()
        .with_build_owner(flui_view::__runtime::BuildOwner::build_premise);
    if let Some(saved) = presentation.text_preparation.borrow_mut().segment.as_mut() {
        saved.layout = layout;
        saved.build = build;
        saved.frontier = Some(frontier);
        saved.wait = if registered {
            Wait::Exportable
        } else {
            Wait::Parked
        };
        saved.serviced = false;
    }
    presentation
        .pipeline()
        .with_mut(PipelineOwner::defer_layout_until_input);
    registered
}

/// `presentation`'s frame succeeded: its layout stands at the sizing it was made with, which is
/// kept for the reader of that layout, and its segment is finished.
pub(crate) fn finish_laid_out(presentation: &PresentationState) {
    {
        let mut state = presentation.text_preparation.borrow_mut();
        let laid_out = state.segment.as_ref().map(|segment| segment.policy.kind());
        if laid_out.is_some() {
            state.laid_out = laid_out;
        }
    }
    finish(presentation);
}

pub(crate) fn finish(presentation: &PresentationState) {
    let Some(finished) = ({
        let mut state = presentation.text_preparation.borrow_mut();
        let finished = state.segment.take();
        if finished.is_some() {
            state.outcome_moved();
        }
        finished
    }) else {
        return;
    };
    // Retiring releases the segment's numeric pins as dropping it would, with
    // no borrow of the preparation state held.
    let retired = finished.cohort.retire();
    presentation.text_preparation.borrow_mut().retired_cohort = Some(retired);
}

impl UiRuntime {
    /// Install one captured authority in both the render and inherited paths: the host's read of
    /// its user's setting, size by size. A scale emulated in the window stands over it.
    pub fn install_captured_text_sizing_for(
        &self,
        id: PresentationId,
        source: TextSizingSource,
    ) -> bool {
        let Some(presentation) = self
            .presentations
            .get(id)
            .filter(|p| !p.closing_requested.get())
        else {
            return false;
        };
        let retired = {
            let mut state = presentation.text_preparation.borrow_mut();
            if state.installed.as_ref() == Some(&source) {
                return true;
            }
            state.installed = Some(source);
            state.replacement_barrier = true;
            state.outcome_moved();
            state.segment.take()
        };
        presentation.pipeline().withdraw_layout();
        presentation.text_input().set_transaction_open(true);
        drop(retired);
        // A scale emulated in the window stands over the source, which waits under it.
        let policy = super::preferences::effective_sizing(presentation, None);
        let wake = presentation
            .pipeline()
            .with_mut(|owner| owner.set_text_sizing(policy.clone()));
        let rebuild = presentation
            .media_query
            .commit(|data| data.text_sizing = policy);
        flui_foundation::panic::FirstPanic::scope(|panic| {
            if let Some(wake) = wake {
                panic.contain(|| wake.notify());
            }
            if let Some(rebuild) = rebuild {
                panic.contain(|| rebuild.schedule(flui_view::RebuildReason::StateChange));
            }
            self.request_redraw_in(presentation, panic);
        });
        true
    }

    /// Remove an exact installed producer and restore the accepted scalar fallback, under a scale
    /// emulated in the window.
    pub fn withdraw_captured_text_sizing_for(
        &self,
        id: PresentationId,
        source: &TextSizingSource,
    ) -> bool {
        let Some(presentation) = self.presentations.get(id) else {
            return false;
        };
        let retired = {
            let mut state = presentation.text_preparation.borrow_mut();
            if state.installed.as_ref() != Some(source) {
                return false;
            }
            state.installed = None;
            state.replacement_barrier = true;
            state.outcome_moved();
            state.segment.take()
        };
        presentation.pipeline().withdraw_layout();
        presentation.text_input().set_transaction_open(true);
        drop(retired);
        let host = (self.preferences.borrow().as_ref())
            .map(|snapshot| std::sync::Arc::clone(&snapshot.values));
        let policy = super::preferences::effective_sizing(presentation, host.as_deref());
        let wake = presentation
            .pipeline()
            .with_mut(|owner| owner.set_text_sizing(policy.clone()));
        let rebuild = presentation
            .media_query
            .commit(|data| data.text_sizing = policy);
        flui_foundation::panic::FirstPanic::scope(|panic| {
            if let Some(wake) = wake {
                panic.contain(|| wake.notify());
            }
            if let Some(rebuild) = rebuild {
                panic.contain(|| rebuild.schedule(flui_view::RebuildReason::StateChange));
            }
            self.request_redraw_in(presentation, panic);
        });
        true
    }

    /// Make a waiting source exportable after actual host readiness or deadline.
    pub fn service_text_sizing_source_for(
        &self,
        id: PresentationId,
        source: &TextSizingSource,
    ) -> bool {
        let Some(presentation) = self.presentations.get(id) else {
            return false;
        };
        let changed = {
            let mut state = presentation.text_preparation.borrow_mut();
            if state.installed.as_ref() != Some(source) {
                return false;
            }
            if let Some(saved) = state.segment.as_mut()
                && saved
                    .frontier
                    .as_ref()
                    .is_some_and(|pending| &pending.policy_source == source)
            {
                saved.wait = Wait::Exportable;
                true
            } else {
                false
            }
        };
        if changed {
            presentation.text_input().set_transaction_open(true);
            self.request_redraw_for(presentation);
        }
        changed
    }

    /// Detach owned frontiers after the guarded measurement fixpoint returned.
    pub fn take_text_sizing_frontiers(&self) -> Vec<TextSizingWork> {
        let mut work = Vec::new();
        let mut reopened_transactions = false;
        for presentation in self.presentations.iter() {
            let now = presentation.clock().now();
            presentation.pipeline().with_mut(|owner| {
                owner.drain_pending_dirty();
            });
            let mut state = presentation.text_preparation.borrow_mut();
            let Some(saved) = state
                .segment
                .as_mut()
                .filter(|saved| accepts(presentation, saved))
            else {
                continue;
            };
            if let Wait::InFlight { receipt, retry_at } = &saved.wait
                && *retry_at <= now
                && (receipt.strong_count() != 0 || saved.service_attempts >= 8)
            {
                saved.wait = Wait::Stalled {
                    receipt: receipt.clone(),
                };
                drop(state);
                presentation.pipeline().withdraw_layout();
                presentation.text_input().set_transaction_open(false);
                self.anchor_owed.set(true);
                reopened_transactions = true;
                continue;
            }
            let export = matches!(saved.wait, Wait::Exportable)
                || matches!(&saved.wait, Wait::InFlight {receipt, retry_at} if receipt.strong_count() == 0 && *retry_at <= now);
            if !export {
                continue;
            }
            let Some(frontier) = &saved.frontier else {
                continue;
            };
            let receipt = Rc::new(());
            saved.service_attempts = saved.service_attempts.saturating_add(1);
            saved.wait = Wait::InFlight {
                receipt: Rc::downgrade(&receipt),
                retry_at: now + RECEIPT_RETRY,
            };
            work.push(TextSizingWork {
                presentation: presentation.id(),
                segment: saved.seal,
                receipt,
                source: frontier.policy_source.clone(),
                requests: frontier.requests.clone(),
            });
            let service = !saved.serviced;
            saved.serviced = true;
            drop(state);
            presentation.text_input().set_transaction_open(true);
            if service {
                presentation.service_completion_segment();
            }
        }
        // When checked out by `OwnerHost`, `RuntimeLease::return_to_owner` runs
        // `finish_checkout()` under `enter()` and `FirstPanic` right after this call.
        // Direct standalone callers have no checkout tail, so run the commit anchor here.
        if reopened_transactions && !self.owner_checkout_active.get() {
            self.enter(UiRuntime::run_commit_anchor);
        }
        work
    }

    /// Settle only the exact still-current segment, after host numeric admission.
    pub fn settle_text_sizing(&self, work: TextSizingWork, outcome: TextSizingSettlement) -> bool {
        let Some(presentation) = self.presentations.get(work.presentation) else {
            return false;
        };
        presentation.pipeline().with_mut(|owner| {
            owner.drain_pending_dirty();
        });
        let accepted = {
            let mut state = presentation.text_preparation.borrow_mut();
            let Some(saved) = state
                .segment
                .as_mut()
                .filter(|saved| saved.seal == work.segment && accepts(presentation, saved))
            else {
                return false;
            };
            if !matches!(&saved.wait, Wait::InFlight {receipt, ..} | Wait::Stalled {receipt} if Weak::ptr_eq(receipt, &Rc::downgrade(&work.receipt)))
            {
                return false;
            }
            saved.wait = match outcome {
                TextSizingSettlement::Ready => Wait::Resume,
                TextSizingSettlement::Waiting => Wait::Waiting,
                TextSizingSettlement::Unavailable | TextSizingSettlement::Parked => Wait::Parked,
            };
            if matches!(outcome, TextSizingSettlement::Ready) {
                state.outcome_moved();
            }
            true
        };
        if accepted {
            if matches!(
                outcome,
                TextSizingSettlement::Ready | TextSizingSettlement::Waiting
            ) {
                presentation.text_input().set_transaction_open(true);
            }
            if matches!(outcome, TextSizingSettlement::Ready) {
                self.request_redraw_for(presentation);
            } else if matches!(
                outcome,
                TextSizingSettlement::Unavailable | TextSizingSettlement::Parked
            ) {
                presentation.pipeline().withdraw_layout();
                presentation.text_input().set_transaction_open(false);
                self.anchor_owed.set(true);
                self.enter(UiRuntime::run_commit_anchor);
            }
        }
        accepted
    }
}
