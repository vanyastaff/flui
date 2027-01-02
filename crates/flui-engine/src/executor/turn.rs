//! One slot's turn: what its owner sent since the last one is applied, and its pending frame is
//! drawn and settled (ADR-0305 §4 to §9).
//!
//! The steps follow each other as the owner's changes depend on each other: the settings, the
//! size, the frame's textures, the draw, what the backend is asked once it drew, the settlement.
//! Every call into the backend is contained, and none is made under the inbox's lock. The panic
//! or refusal of a setting is held in the slot's record at once. Those of the later steps join
//! into one failure ([`Failures`]), which the record takes in the same hold of the lock as the
//! settlement, since a settlement carries the mark of every panic held before it. The scenes a
//! turn lets go of, those failures the record had no place for and the `tracing` events, each of
//! which can run user code of its own, come after the settlement.

use std::sync::Arc;

use flui_foundation::{
    DebugOverlays, FrameLatency, FrameStamp, FrameTiming, GpuFault, PresentGrant,
    SurfaceGeneration, SwapMode, geometry::DeviceSize, panic::FirstPanic,
};
use flui_layer::{DamageRegion, FullReason, SceneSnapshot, TextureUpdates, TrackTime};
use flui_platform::{DisplayColor, SettledFrames, SubpixelOrder};
use smallvec::SmallVec;

use super::{
    ExecutorSlot, FrameStatus, GpuFrameTime, PresentOutcome, RESET, RasterBackend, RasterCounters,
    RasterExecutor, RedrawOwed, Report, SlotFailure, SlotId, SlotSize, SlotVisibility, SurfaceLoss,
    draw::{DrawResult, DrawState, draw},
    hold, hold_panic,
    inbox::{InboxState, SlotInbox, UNDRAINED_GPU_TIMES, UNDRAINED_TIMINGS},
    over_limit, report, retire,
    shared::SharedState,
    surface::SurfaceEvent,
    surface_lost,
    tracks::{Sampling, Ticks, TrackedScene},
    verdict::FaultRebuilds,
};
use crate::error::Error;

/// How many GPU times a turn takes from its backend after one frame: a timer publishes at most
/// its ring per frame, so a backend past this bound is answering without end.
const GPU_TIMES_PER_FRAME: usize = 4 * UNDRAINED_GPU_TIMES;

/// What a turn came to.
#[derive(Clone, Copy, Default)]
pub(super) struct TurnOutcome {
    /// Settlements written.
    pub(super) settled: usize,
    /// Whether the frame's draw reached the painter ([`DrawResult::painted`]), whose
    /// pools an idle executor gives back.
    pub(super) rendered: bool,
}

impl<B: RasterBackend> RasterExecutor<B> {
    /// Apply slot `index`'s pending changes and render its pending frame;
    /// answers what it settled and whether the backend drew the frame.
    pub(super) fn service(
        &mut self,
        index: usize,
        ticks: Ticks,
        first: &mut FirstPanic,
    ) -> TurnOutcome {
        let Self {
            backend,
            slots,
            shared,
            clock,
            fault_rebuilds,
            ..
        } = self;
        let lender = lender_of(slots, index);
        let Some(slot) = slots.get_mut(index).and_then(Option::as_mut) else {
            return TurnOutcome::default();
        };
        let InboxBatch {
            settings,
            size,
            generation,
            frame,
        } = InboxBatch::from(&slot.inbox);
        let mut turn = Turn {
            backend,
            slot,
            shared,
            first,
            failures: Failures::default(),
            reports: SmallVec::new(),
        };
        turn.apply_settings(settings);
        let size = size.and_then(|size| turn.resize(size, generation));
        let Some((mut frame, inbox_wait_us)) = frame else {
            turn.end_without_frame(size);
            return TurnOutcome::default();
        };
        if let Some((lender, inbox)) = lender {
            turn.apply_lent_textures(lender, &inbox);
        }
        turn.apply_textures(&mut frame);
        let sampling = Sampling::of(&frame, turn.slot.shows_tick(), ticks, &**clock, turn.first);
        let previous = turn.slot.forget_tracks();
        let ending = turn.draw(&frame, inbox_wait_us, sampling.at, fault_rebuilds);
        let gpu_times = turn.take_gpu_times();
        let timings = turn.take_timings();
        if let Some(settled) = ending.told {
            let _told = turn.ask(|backend, id| backend.frame_not_presented(id, settled));
        }
        // What a presented frame was presented with (ADR-0462 §3).
        let granted = if ending.status == FrameStatus::Presented {
            turn.ask(|backend, id| backend.present_grant(id)).flatten()
        } else {
            None
        };
        let settlement = Settlement {
            size,
            gpu_times,
            timings,
            granted,
            passed_over: turn.passed_over(&frame, ending.status, &sampling),
        };
        let extra = turn.settle(&frame, &ending, &sampling, settlement);
        let spent = turn.show_tracks(frame, ending.status, &sampling);
        retire(spent, extra, turn.first);
        retire(previous, None, turn.first);
        turn.finish();
        TurnOutcome {
            settled: 1,
            rendered: ending.painted,
        }
    }
}

/// The slot whose textures slot `index` draws in place of its own, and its inbox.
fn lender_of(slots: &[Option<ExecutorSlot>], index: usize) -> Option<(SlotId, Arc<SlotInbox>)> {
    let id = slots.get(index)?.as_ref()?.textures_of?;
    let lender = slots.get(id.index() as usize)?.as_ref()?;
    (lender.id == id).then(|| (id, Arc::clone(&lender.inbox)))
}

/// What a turn takes out of its slot's inbox, in one hold of the lock.
struct InboxBatch {
    settings: Settings,
    /// The size to configure the slot's surface at.
    size: Option<DeviceSize>,
    /// The generation the owner stamps the frames laid out for that size with.
    generation: SurfaceGeneration,
    /// The frame to draw, and the microseconds it waited in the inbox.
    frame: Option<(SceneSnapshot, u64)>,
}

/// The newest value of each setting sent since the slot's last turn.
#[derive(Clone, Copy)]
struct Settings {
    visibility: Option<SlotVisibility>,
    latency: Option<FrameLatency>,
    swap_mode: Option<SwapMode>,
    debug_overlays: Option<DebugOverlays>,
    times_frames: Option<bool>,
    #[expect(
        clippy::option_option,
        reason = "nothing told and no stripes told are two answers, as in the inbox"
    )]
    subpixels: Option<Option<SubpixelOrder>>,
    color: Option<DisplayColor>,
}

impl InboxBatch {
    fn from(inbox: &SlotInbox) -> Self {
        let mut state = inbox.lock();
        // While a `Lifecycle::Restore` is queued that this turn has not drained, the size and the
        // frame are for the surface it brings: they stay in the inbox, so that a turn neither
        // resizes the old surface nor moves the applied generation past the restore.
        let restoring = state.pending_restores > 0;
        // A full ring holds the next frame where it is.
        let has_room = state.settlements.len() < inbox.depth;
        let frame = if !restoring && has_room {
            state.frame.take()
        } else {
            None
        };
        let size = match state.surface.size {
            SlotSize::Pending(size) if !restoring => Some(size),
            _ => None,
        };
        let settings = Settings {
            visibility: state.visibility.take(),
            latency: state.latency.take(),
            swap_mode: state.swap_mode.take(),
            debug_overlays: state.debug_overlays.take(),
            times_frames: state.times_frames.take(),
            subpixels: state.subpixels.take(),
            color: state.color.take(),
        };
        let generation = state.generation;
        drop(state);
        Self {
            settings,
            size,
            generation,
            frame: frame.map(|(frame, placed_at)| (frame, micros_since(placed_at))),
        }
    }
}

/// The whole microseconds since `start`.
fn micros_since(start: web_time::Instant) -> u64 {
    u64::try_from(start.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// The failures of a turn's steps, of which the slot's record takes one: a panic takes the place
/// of a refusal, since its payload is what the owner reports, and otherwise the first stands.
#[derive(Default)]
struct Failures {
    held: Option<SlotFailure>,
    /// The others, in the order they were passed over, to drop once the turn settled.
    spare: Vec<SlotFailure>,
}

impl Failures {
    fn join(&mut self, next: SlotFailure) {
        let spare = match (&self.held, &next) {
            (None, _) | (Some(SlotFailure::Refused(_)), SlotFailure::Panicked(_)) => {
                self.held.replace(next)
            }
            (Some(_), _) => Some(next),
        };
        self.spare.extend(spare);
    }
}

/// The answer to a size a turn applied.
struct SizeAnswer {
    event: SurfaceEvent,
    /// The slot's generation when the size was taken from its inbox.
    generation: SurfaceGeneration,
}

impl SizeAnswer {
    /// Commit the answer, unless a newer size was sent since the one answered: that one stays
    /// pending for the next turn.
    fn commit(self, state: &mut InboxState) {
        if state.generation == self.generation {
            state.surface = state.surface.on(self.event);
        }
    }
}

/// What a frame came to, drawn or not.
struct Ending {
    /// The status it settles with.
    status: FrameStatus,
    counters: Option<RasterCounters>,
    /// The GPU fault its draw raised.
    fault: Option<GpuFault>,
    /// What its draw did to the slot's surface.
    loss: SurfaceLoss,
    /// What it left out that the slot's next draw may have.
    owes_redraw: Option<RedrawOwed>,
    /// Whether its draw reached the painter ([`DrawResult::painted`]).
    painted: bool,
    /// What a host that waits for the frame under way is told, before the settlement wakes the
    /// window: that this one holds nothing back. `None` for a presented frame.
    told: Option<SettledFrames>,
}

impl Ending {
    /// A frame that settles with `status` and showed nothing.
    fn undrawn(status: FrameStatus, frame: FrameStamp) -> Self {
        Self {
            status,
            counters: None,
            fault: None,
            loss: SurfaceLoss::Kept,
            owes_redraw: None,
            painted: false,
            told: Some(SettledFrames::Undrawn(frame)),
        }
    }
}

/// What a frame's settlement writes beside its [`Ending`].
struct Settlement {
    size: Option<SizeAnswer>,
    /// The GPU times read back for earlier frames, the oldest first.
    gpu_times: [Option<GpuFrameTime>; UNDRAINED_GPU_TIMES],
    /// The parts of time lines the backend had, the oldest first.
    timings: SmallVec<[FrameTiming; 2]>,
    granted: Option<PresentGrant>,
    /// The ticks of the slot's tracks nobody saw.
    passed_over: u64,
}

/// A turn under way.
struct Turn<'a, B> {
    backend: &'a mut B,
    slot: &'a mut ExecutorSlot,
    shared: &'a SharedState,
    /// The executor's first panic of code that is not the backend's.
    first: &'a mut FirstPanic,
    failures: Failures,
    /// The `tracing` events of the turn, emitted once it settled.
    reports: SmallVec<[Report; 3]>,
}

impl<B: RasterBackend> Turn<'_, B> {
    /// Whether the executor died: a call of this turn wedged past the owner's deadline, then
    /// returned, and the owner gave its windows up (ADR-0305 §9). No call reaches the backend after
    /// that ([`SharedState::ask_backend`]); this says it where the turn has more to do about it.
    fn died(&self) -> bool {
        !self.shared.work_goes_on()
    }

    /// Ask the backend ([`SharedState::ask_backend`]); `None` for a call that panicked, whose panic
    /// joins the turn's failure, and for one a dead executor does not make.
    fn ask<T>(&mut self, call: impl FnOnce(&mut B, SlotId) -> T) -> Option<T> {
        let mut caught = FirstPanic::new();
        let answer = self
            .shared
            .ask_backend(&mut caught, || call(self.backend, self.slot.id));
        if let Some(payload) = caught.into_caught() {
            self.failures.join(SlotFailure::Panicked(payload));
        }
        answer
    }

    /// Hand the backend a setting of the slot's, unless the executor died. Answers whether it took
    /// it; its panic or refusal is held in the slot's record.
    fn set(&mut self, call: impl FnOnce(&mut B, SlotId) -> Result<(), Error>) -> bool {
        let mut caught = FirstPanic::new();
        match self
            .shared
            .ask_backend(&mut caught, || call(self.backend, self.slot.id))
        {
            Some(Ok(())) => return true,
            Some(Err(error)) => hold(&self.slot.inbox, SlotFailure::Refused(error), self.first),
            None => hold_panic(&self.slot.inbox, caught, self.first),
        }
        false
    }

    /// Apply the settings sent since the last turn.
    fn apply_settings(&mut self, settings: Settings) {
        let Settings {
            visibility,
            latency,
            swap_mode,
            debug_overlays,
            times_frames,
            subpixels,
            color,
        } = settings;
        if let Some(visibility) = visibility {
            if !self.slot.visibility.is_shown() && visibility.is_shown() {
                self.slot.owe_full(RESET);
            }
            if !visibility.is_shown() {
                self.slot.tracks_seen = None;
            }
            self.slot.visibility = visibility;
            self.set(|backend, id| {
                backend.set_visibility(id, visibility);
                Ok(())
            });
        }
        if let Some(latency) = latency {
            self.set(|backend, id| {
                backend.set_frame_latency(id, latency);
                Ok(())
            });
        }
        if let Some(mode) = swap_mode {
            self.set(|backend, id| {
                backend.set_swap_mode(id, mode);
                Ok(())
            });
        }
        if let Some(overlays) = debug_overlays {
            self.set(|backend, id| backend.set_debug_overlays(id, overlays));
        }
        if let Some(asked) = times_frames {
            self.set(|backend, id| {
                backend.time_frames(id, asked);
                Ok(())
            });
        }
        if let Some(order) = subpixels {
            self.set(|backend, id| {
                backend.set_subpixels(id, order);
                Ok(())
            });
        }
        if let Some(color) = color
            && self.set(|backend, id| backend.set_display_color(id, color))
        {
            self.slot.owe_full(FullReason::SurfaceChanged);
        }
    }

    /// Configure the slot's surface at `size`, whose frames the owner stamps with `generation`.
    ///
    /// `None` leaves the size pending, and the next turn tries it again: the call panicked, or
    /// failed for a reason of the surface's or the moment's. A size past the device's limit is not
    /// tried again: the slot keeps its configuration until the owner sends another size or the
    /// device is rebuilt.
    fn resize(&mut self, size: DeviceSize, generation: SurfaceGeneration) -> Option<SizeAnswer> {
        let event = match self.ask(|backend, id| backend.resize(id, size))? {
            Ok(()) => {
                self.slot.applied = generation;
                self.slot.warned_size = None;
                self.slot.owe_full(FullReason::SurfaceChanged);
                SurfaceEvent::Resized(size)
            }
            Err(error) => {
                let past_the_limit = over_limit(&error) == Some(size);
                // One warning a size, however often it is refused.
                if self.slot.warned_size.replace(size) != Some(size) {
                    self.reports.push(Report::ResizeRefused {
                        slot: self.slot.id,
                        retried: !past_the_limit,
                    });
                }
                self.failures.join(SlotFailure::Refused(error));
                if !past_the_limit {
                    return None;
                }
                SurfaceEvent::SizeRefused(size)
            }
        };
        Some(SizeAnswer { event, generation })
    }

    /// Settle a turn that had no frame to draw.
    fn end_without_frame(mut self, size: Option<SizeAnswer>) {
        let extra = {
            let mut state = self.slot.inbox.lock();
            if let Some(size) = size {
                size.commit(&mut state);
            }
            self.failures
                .held
                .take()
                .and_then(|failure| state.hold_failure(failure))
        };
        retire(None, extra, self.first);
        self.finish();
    }

    /// Apply `frame`'s texture updates, whether or not it is shown: a retirement releases memory,
    /// and a hidden slot's next frame draws the newest image.
    fn apply_textures(&mut self, frame: &mut SceneSnapshot) {
        let updates = std::mem::take(&mut frame.textures);
        if updates.is_empty() {
            return;
        }
        if let Some(Err(error)) = self.ask(|backend, id| backend.apply_textures(id, updates)) {
            self.reports.push(Report::TexturesRefused {
                slot: self.slot.id,
                error,
            });
        }
    }

    /// Apply the images that wait in `inbox`, of the slot `lender` whose textures this one draws, with
    /// a frame of that slot. The owner sent that frame before the one drawn now, and it may still wait:
    /// it came after the lender's place in this turn, or the lender's surface is being restored. The
    /// frame keeps the damage its images made.
    fn apply_lent_textures(&mut self, lender: SlotId, inbox: &SlotInbox) {
        let updates = (inbox.lock().frame.as_mut())
            .map_or_else(TextureUpdates::default, |(waiting, _)| {
                std::mem::take(&mut waiting.textures)
            });
        if updates.is_empty() {
            return;
        }
        if let Some(Err(error)) = self.ask(|backend, _| backend.apply_textures(lender, updates)) {
            self.reports.push(Report::TexturesRefused {
                slot: lender,
                error,
            });
        }
    }

    /// Draw `frame`, which waited `inbox_wait_us`, with its tracks sampled at `at`. A frame the
    /// backend is not asked for, because the slot is hidden or the frame was laid out for another
    /// surface, owes the slot a full repaint all the same.
    fn draw(
        &mut self,
        frame: &SceneSnapshot,
        inbox_wait_us: u64,
        at: TrackTime,
        rebuilds: &mut FaultRebuilds,
    ) -> Ending {
        // A call before this one that the executor died during (a resize or a texture upload that
        // wedged) leaves the frame to settle failed, in its slot's order.
        if self.died() {
            return Ending::undrawn(FrameStatus::Failed, frame.stamp);
        }
        let slot = &mut *self.slot;
        if !slot.visibility.is_shown() {
            slot.owe_full(RESET);
            return Ending::undrawn(FrameStatus::NotShown, frame.stamp);
        }
        let stamped = frame.stamp.surface_generation;
        if stamped == SurfaceGeneration::ZERO || stamped != slot.applied {
            slot.owe_full(FullReason::SurfaceChanged);
            self.reports.push(Report::Stale {
                slot: slot.id,
                stamped,
                applied: slot.applied,
            });
            return Ending::undrawn(FrameStatus::SurfaceStale, frame.stamp);
        }
        let damage = slot.full_redraw.map_or(frame.damage, DamageRegion::Full);
        let shared = self.shared;
        let state = DrawState { shared, rebuilds };
        let (draw_result, after) = draw(self.backend, slot, state, |backend, id| {
            let render_start = web_time::Instant::now();
            if frame.keep_image {
                backend.keep_next_image(id);
                if !shared.work_goes_on() {
                    return Ok((PresentOutcome::NotShown, None));
                }
            }
            let outcome = backend.render(id, frame.stamp, &frame.scene, damage, at)?;
            let raster_cpu_us = micros_since(render_start);
            // A dead executor's frame has its settlement and no counters.
            let counters = (outcome.delivers_counters() && shared.work_goes_on())
                .then(|| backend.take_last_counters(id))
                .flatten()
                .map(|mut counters| {
                    counters.inbox_wait_us = inbox_wait_us;
                    counters.raster_cpu_us = raster_cpu_us;
                    counters
                });
            Ok((outcome, counters))
        });
        let ending = self.end_draw(draw_result, frame.stamp);
        // A backend call after the render that panicked follows the render's own failure.
        if let Some(payload) = after {
            self.failures.join(SlotFailure::Panicked(payload));
        }
        ending
    }

    /// What the draw of the frame stamped `frame` means for the frame.
    fn end_draw(&mut self, draw_result: DrawResult, frame: FrameStamp) -> Ending {
        let undrawn = Ending {
            fault: draw_result.fault(),
            painted: draw_result.painted(),
            ..Ending::undrawn(FrameStatus::NotShown, frame)
        };
        match draw_result {
            DrawResult::Shown {
                outcome: PresentOutcome::Presented,
                counters,
                owes_redraw,
            } => {
                self.slot.full_redraw = None;
                Ending {
                    status: FrameStatus::Presented,
                    counters,
                    owes_redraw,
                    told: None,
                    ..undrawn
                }
            }
            DrawResult::Shown {
                counters,
                owes_redraw,
                ..
            } => Ending {
                status: FrameStatus::NoPresent,
                counters,
                owes_redraw,
                told: Some(SettledFrames::Unchanged(frame)),
                ..undrawn
            },
            DrawResult::NotShown => undrawn,
            DrawResult::Refused {
                error,
                verdict,
                loss,
            } => {
                self.reports.push(Report::FrameFailed {
                    slot: self.slot.id,
                    error,
                    verdict,
                });
                Ending {
                    status: verdict,
                    loss,
                    ..undrawn
                }
            }
            DrawResult::Panicked {
                payload, verdict, ..
            } => {
                self.failures.join(SlotFailure::Panicked(payload));
                Ending {
                    status: verdict,
                    ..undrawn
                }
            }
        }
    }

    /// The GPU times this frame's render read back for earlier frames, the oldest first: the
    /// newest the slot's record can hold. A backend answers a few per frame, and one that keeps
    /// answering is cut off at [`GPU_TIMES_PER_FRAME`].
    fn take_gpu_times(&mut self) -> [Option<GpuFrameTime>; UNDRAINED_GPU_TIMES] {
        let mut times = [None; UNDRAINED_GPU_TIMES];
        for _ in 0..GPU_TIMES_PER_FRAME {
            let Some(time) = self.ask(B::take_gpu_time).flatten() else {
                break;
            };
            times.rotate_left(1);
            times[UNDRAINED_GPU_TIMES - 1] = Some(time);
        }
        times
    }

    /// The parts of its frames' time lines the backend has, the oldest first; none unless the owner asked
    /// for them.
    fn take_timings(&mut self) -> SmallVec<[FrameTiming; 2]> {
        let mut timings = SmallVec::new();
        while timings.len() < UNDRAINED_TIMINGS
            && let Some(timing) = self.ask(B::take_timing).flatten()
        {
            timings.push(timing);
        }
        timings
    }

    /// The window's picture stands for `frame`, which settles with `status`, or it does not.
    /// Answers the ticks nobody saw since the draw before it.
    fn passed_over(
        &mut self,
        frame: &SceneSnapshot,
        status: FrameStatus,
        sampling: &Sampling,
    ) -> u64 {
        match (status, frame.cadence, sampling.settles) {
            (FrameStatus::Presented, Some(cadence), Some(settles)) => {
                self.slot.shows_tracks(cadence, sampling.at, settles)
            }
            // The picture stands for this time too, so no tick up to it was missed.
            (FrameStatus::NoPresent, Some(cadence), Some(settles)) => {
                let _unseen = self.slot.shows_tracks(cadence, sampling.at, settles);
                0
            }
            // A scene with no track has no time on their timeline.
            (FrameStatus::Presented | FrameStatus::NoPresent, ..) => {
                self.slot.tracks_seen = None;
                0
            }
            _ => 0,
        }
    }

    /// Write the turn into the slot's record, in one hold of its lock. Answers the failure the
    /// record had no place for.
    fn settle(
        &mut self,
        frame: &SceneSnapshot,
        ending: &Ending,
        sampling: &Sampling,
        settlement: Settlement,
    ) -> Option<SlotFailure> {
        let Settlement {
            size,
            gpu_times,
            timings,
            granted,
            passed_over,
        } = settlement;
        let mut state = self.slot.inbox.lock();
        if let Some(size) = size {
            size.commit(&mut state);
        }
        surface_lost(&mut state, &mut self.slot.applied, ending.loss);
        for time in gpu_times.into_iter().flatten() {
            state.hold_gpu_time(time);
        }
        for timing in timings {
            state.hold_timing(timing);
        }
        // Held before the settlement, which carries the mark of every panic held since the slot's
        // last one.
        let extra = self
            .failures
            .held
            .take()
            .and_then(|failure| state.hold_failure(failure));
        state.count_ticks(0, passed_over);
        state.tracks_cut &= !stands_on_screen(ending.status);
        // A moving scene is drawn again at its next tick, which asks for nobody.
        if ending.status == FrameStatus::Presented {
            self.slot.asked_to_redraw.presented(
                frame.scene.version().id(),
                ending.owes_redraw.filter(|_| sampling.moving.is_none()),
                &mut state.redraw_owed,
            );
        }
        state.settle(
            frame,
            ending.status,
            ending.counters.as_ref(),
            ending.fault,
            granted,
        );
        extra
    }

    /// Keep a `frame` the window shows with a track still moving, which the slot draws again at
    /// each tick, and tell the owner of the tracks that rest in it. Hands back a frame the slot does
    /// not keep, to retire.
    fn show_tracks(
        &mut self,
        frame: SceneSnapshot,
        status: FrameStatus,
        sampling: &Sampling,
    ) -> Option<SceneSnapshot> {
        if !stands_on_screen(status) {
            return Some(frame);
        }
        let rests_at = (sampling.settles).and_then(|_| frame.scene.version().tracks_rest_at());
        self.slot.tracks_rest(frame.stamp, sampling.at, rests_at);
        if let Some((cadence, settles)) = sampling.moving {
            self.slot.tracked = Some(TrackedScene {
                frame,
                cadence,
                settles,
                rests_at,
                passed: sampling.at,
                asks_again: None,
            });
            return None;
        }
        Some(frame)
    }

    /// Drop the failures no record took, and emit the turn's reports.
    fn finish(self) {
        let Self {
            first,
            failures,
            reports,
            ..
        } = self;
        debug_assert!(
            failures.held.is_none(),
            "BUG: a turn finished before its record took its failure"
        );
        for spare in failures.spare {
            retire(None, Some(spare), first);
        }
        for each in reports {
            report(each, first);
        }
    }
}

/// Whether the window's picture stands for a frame that settled with `status`.
fn stands_on_screen(status: FrameStatus) -> bool {
    matches!(status, FrameStatus::Presented | FrameStatus::NoPresent)
}
