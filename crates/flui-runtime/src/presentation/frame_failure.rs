//! Failed-frame accounting of a presentation: the failure streak and retry
//! backoff, device recovery and the frames in flight.

use std::num::NonZeroUsize;

use flui_foundation::FrameEpoch;
use web_time::Instant;

use super::{FailureRetry, PresentationState};

/// How many of the last shown frames a fault the GPU reports late may still correct.
pub(crate) const RECENT_SHOWN_CAP: usize = 16;

#[derive(Debug, Clone, Copy, Default)]
struct ShownRecord {
    epoch: FrameEpoch,
    /// The number it was counted as; `None` for one that changed nothing.
    number: Option<u64>,
    serial: u64,
    faulted: bool,
}

/// Sliding window of the presentation's most recently shown frames, so a late
/// GPU fault answer (browser WebGPU error scopes, ADR-0460 §1) can correct an
/// already-settled frame once and carry consecutive fault runs across the
/// optimistic commit that reset [`PresentationState::frame_failure_streak`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct RecentShownFrames {
    next_serial: u64,
    head: usize,
    entries: [ShownRecord; RECENT_SHOWN_CAP],
    last_fault: Option<(u64, u32)>,
}

impl Default for RecentShownFrames {
    fn default() -> Self {
        Self {
            next_serial: 0,
            head: 0,
            entries: [ShownRecord::default(); RECENT_SHOWN_CAP],
            last_fault: None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct LateFaultContext {
    /// The number the frame was counted as; `None` for one that changed nothing.
    pub(crate) number: Option<u64>,
    pub(crate) serial: u64,
    pub(crate) prior_streak: u32,
    pub(crate) later_clean_shown: bool,
}

impl PresentationState {
    /// Record one more consecutive dropped frame and return the new streak
    /// length. See [`Self::frame_failure_streak`]'s field doc.
    pub(crate) fn note_frame_failure(&self) -> u32 {
        let streak = self.frame_failure_streak.get().saturating_add(1);
        self.frame_failure_streak.set(streak);
        streak
    }

    /// Set the consecutive frame-drop count directly when restoring a streak
    /// before applying a late GPU fault correction.
    pub(crate) fn set_frame_failure_streak(&self, streak: u32) {
        self.frame_failure_streak.set(streak);
    }

    /// Record that `epoch` settled as shown when the presentation's streak
    /// stood at `streak_before`, before the optimistic commit resets the
    /// streak: `Presented`, to be counted as frame `number`, or `NoPresent`,
    /// which is not counted.
    pub(crate) fn record_shown_frame(
        &self,
        epoch: FrameEpoch,
        number: Option<u64>,
        streak_before: u32,
    ) {
        let mut recent = self.recent_shown_frames.get();
        recent.next_serial = recent.next_serial.saturating_add(1);
        let serial = recent.next_serial;
        if streak_before > 0 {
            let prev = serial - 1;
            if recent.last_fault.is_none_or(|(s, _)| s != prev) {
                recent.last_fault = Some((prev, streak_before));
            }
        }
        recent.entries[recent.head] = ShownRecord {
            epoch,
            number,
            serial,
            faulted: false,
        };
        recent.head = (recent.head + 1) % RECENT_SHOWN_CAP;
        self.recent_shown_frames.set(recent);
    }

    /// The number the frame handed over under `epoch` was counted as, while its record is kept;
    /// none for one that was not shown or that changed nothing.
    pub(crate) fn shown_frame_number(&self, epoch: FrameEpoch) -> Option<u64> {
        if epoch == FrameEpoch::ZERO {
            return None;
        }
        let recent = self.recent_shown_frames.get();
        recent
            .entries
            .iter()
            .find(|entry| entry.serial != 0 && entry.epoch == epoch && !entry.faulted)?
            .number
    }

    /// Claim the settled shown record of `epoch` for a late GPU fault,
    /// returning `None` if `epoch` never settled as shown in the retained
    /// window or was already corrected.
    pub(crate) fn begin_late_fault(&self, epoch: FrameEpoch) -> Option<LateFaultContext> {
        if epoch == FrameEpoch::ZERO {
            return None;
        }
        let mut recent = self.recent_shown_frames.get();
        let index = recent
            .entries
            .iter()
            .position(|entry| entry.serial != 0 && entry.epoch == epoch && !entry.faulted)?;
        recent.entries[index].faulted = true;
        let ShownRecord { serial, number, .. } = recent.entries[index];
        let prior_streak = match recent.last_fault {
            Some((prev_serial, streak)) if prev_serial.saturating_add(1) == serial => streak,
            _ => 0,
        };
        let later_clean_shown = recent
            .entries
            .iter()
            .any(|entry| entry.serial > serial && !entry.faulted);
        self.recent_shown_frames.set(recent);
        Some(LateFaultContext {
            number,
            serial,
            prior_streak,
            later_clean_shown,
        })
    }

    /// Record the streak reached after correcting `serial` with a late GPU
    /// fault, restoring `live_streak` if a newer frame already settled cleanly
    /// after `serial` and preserving at least `live_streak` otherwise so a
    /// synchronous failure run after `serial` is never erased.
    pub(crate) fn finish_late_fault(
        &self,
        serial: u64,
        streak: u32,
        later_clean_shown: bool,
        live_streak: u32,
    ) {
        let mut recent = self.recent_shown_frames.get();
        if recent
            .last_fault
            .is_none_or(|(prev_serial, _)| serial >= prev_serial)
        {
            recent.last_fault = Some((serial, streak));
        }
        self.recent_shown_frames.set(recent);
        if later_clean_shown || self.frame_failure_streak.get() < live_streak {
            self.frame_failure_streak.set(live_streak);
        }
    }

    /// Current consecutive frame-drop count without changing it.
    pub(crate) fn frame_failure_streak(&self) -> u32 {
        self.frame_failure_streak.get()
    }

    /// A frame showed the current tree, or a segment painted nothing or a scene no sink took;
    /// the next dropped frame starts a fresh streak. See [`Self::frame_failure_streak`]'s field doc.
    pub(crate) fn reset_frame_failure_streak(&self) {
        self.frame_failure_streak.set(0);
        self.failure_retry.set(FailureRetry::default());
    }

    /// Wait until `at` before trying a dropped frame again. An early try
    /// already spent in this interval stays spent.
    pub(crate) fn arm_failure_retry(&self, at: Instant) {
        let retry = self.failure_retry.get();
        self.failure_retry.set(FailureRetry {
            at: Some(at),
            ..retry
        });
    }

    /// Stop waiting out a dropped frame's retry, keeping the streak: the
    /// presentation's frames are held by something else now.
    pub(crate) fn disarm_failure_retry(&self) {
        self.failure_retry.set(FailureRetry::default());
    }

    /// Where the rebuild of this presentation's lost device stands; `None`
    /// while the device is healthy.
    pub(crate) fn device_recovery(&self) -> Option<crate::frame_failure::DeviceRecovery> {
        self.device_recovery.get()
    }

    /// Record where the rebuild of this presentation's lost device stands
    /// (`None`: healthy again) and return what it was.
    pub(crate) fn replace_device_recovery(
        &self,
        recovery: Option<crate::frame_failure::DeviceRecovery>,
    ) -> Option<crate::frame_failure::DeviceRecovery> {
        self.device_recovery.replace(recovery)
    }

    /// Note that the user acted (a press, a key, an action of assistive technology) while the
    /// device rebuild was given up, which the renderer's owner takes as the moment to try for
    /// another device (ADR-0602 §1). Answers whether it was, so a frame is wanted.
    pub(crate) fn note_user_act(&self) -> bool {
        let frozen = self.picture_is_frozen();
        if frozen {
            self.acted_without_device.set(true);
        }
        frozen
    }

    /// Whether the user acted without a device since this was last asked.
    pub(crate) fn take_user_act(&self) -> bool {
        self.acted_without_device.take()
    }

    /// Follow `recovery` for [`Self::picture_is_frozen`].
    pub(crate) fn follow_frozen_picture(
        &self,
        recovery: Option<crate::frame_failure::DeviceRecovery>,
    ) {
        use crate::frame_failure::DeviceRecovery;
        match recovery {
            Some(DeviceRecovery::Abandoned { .. }) => self.picture_frozen.set(true),
            None | Some(DeviceRecovery::Dead) => self.picture_frozen.set(false),
            Some(_) => {}
        }
    }

    /// Whether the screen shows a picture that stopped following the application when its device
    /// rebuild was given up: until the device returns, also while one the application asked for
    /// is awaited. Pointer input, which aims at the picture, is dropped meanwhile (ADR-0602 §4).
    pub(crate) fn picture_is_frozen(&self) -> bool {
        self.picture_frozen.get()
    }

    /// Whether this presentation's device rebuild was given up, which holds
    /// its frames until a new rebuild is asked for.
    pub(crate) fn device_abandoned(&self) -> bool {
        self.device_recovery
            .get()
            .is_some_and(crate::frame_failure::DeviceRecovery::is_abandoned)
    }

    /// The frames this presentation's sink holds unsettled, against the limit the sink its last
    /// frame reached may hold: the in-flight gate its clock is polled with (ADR-0305 §5).
    pub(crate) fn frames_in_flight(&self) -> flui_scheduler::FramesInFlight {
        flui_scheduler::FramesInFlight::new(
            self.pending_frames.borrow().len(),
            self.in_flight_limit.get(),
        )
    }

    /// Record the limit of the sink this presentation's frame is handed to. Nothing clamps it: a
    /// sink that names more than the presentation keeps pending breaks its bound, and the newest
    /// records fold past the ring's bound.
    pub(crate) fn set_in_flight_limit(&self, limit: NonZeroUsize) {
        self.in_flight_limit.set(limit);
    }

    /// Whether this presentation has work a frame would do: demand its clock keeps, a redraw it
    /// was asked for, a build or a dirty node, completion callbacks that wait, or a version a
    /// frame that paints nothing publishes ([`Self::owes_publication`]). What a
    /// settlement that frees an in-flight place wakes the loop for, unless a dropped frame's
    /// backoff or an abandoned device holds the presentation (ADR-0305 §5).
    pub(crate) fn has_frame_work(&self) -> bool {
        !self.clock().demand_mask().is_empty()
            || self.redraw_pending.get()
            || self.has_pending_work_snapshot()
            || self.has_eligible_completion()
            || self.owes_publication()
    }

    /// Whether the runtime's next frame serves this presentation's [frame work](Self::has_frame_work):
    /// it has some, it can be seen, its sink holds fewer frames than it may, and its device
    /// rebuild was not given up. Otherwise its work waits for something no frame of another
    /// window does: an unseen presentation's for its window to be seen or for the frame that
    /// window is asked for (ADR-0389, the host's half of ADR-0400 §3), a full sink's for the
    /// settlement that frees a place (ADR-0305 §5), an abandoned device's for a new rebuild.
    pub(crate) fn has_frame_work_for_next_frame(&self) -> bool {
        !self.closing_requested.get()
            && !self.clock().is_hidden()
            && !self.frames_in_flight().is_saturated()
            && !self.device_abandoned()
            && self.has_frame_work()
    }

    /// The instant a turn retries this presentation's dropped frame, if one waits and a turn
    /// at it serves it: none while its sink holds as many frames as it may (the settlement that
    /// frees a place wakes it, and the in-flight floor bounds the sleep until then, ADR-0305 §5)
    /// or while it cannot be seen (it retries once seen, which wakes it). The deadline the
    /// runtime wakes for, and the instant its own next-turn causes, and its host's for its
    /// window, are served at while it is ahead (`UiRuntime::list_for_next_turn`).
    pub(crate) fn retry_served_at(&self) -> Option<Instant> {
        self.failure_retry_at()
            .filter(|_| !self.frames_in_flight().is_saturated() && !self.clock().is_hidden())
    }

    /// While this presentation has frames pending, the latest the owner sleeps until: the next
    /// multiple of [`IN_FLIGHT_FLOOR`](crate::ui_runtime::IN_FLIGHT_FLOOR) since the oldest
    /// pending frame was handed to its sink, so a lost settlement wake costs at most that interval, and a
    /// frame that never settles wakes the owner once per interval, not on every read
    /// (ADR-0305 §5). A host whose raster thread has settled every pending frame of this
    /// presentation, and so already woke it, leaves the floor out (the rule
    /// `RuntimeHostServices::with_floor_owed` installs, which `UiRuntime::next_wake` reads).
    pub(crate) fn in_flight_floor(&self) -> Option<Instant> {
        let queued = self.pending_frames.borrow().front()?.submitted_at();
        let floor = crate::ui_runtime::IN_FLIGHT_FLOOR;
        let now = self.clock().now();
        let elapsed = now.saturating_duration_since(queued);
        let intervals = elapsed.as_nanos() / floor.as_nanos() + 1;
        let next = u32::try_from(intervals)
            .ok()
            .and_then(|intervals| floor.checked_mul(intervals))
            .and_then(|since| queued.checked_add(since));
        Some(next.unwrap_or_else(|| now.checked_add(floor).unwrap_or(now)))
    }

    /// The instant a dropped frame's wait ends, if one waits.
    pub(crate) fn failure_retry_at(&self) -> Option<Instant> {
        self.failure_retry.get().at
    }

    /// Whether a dropped frame's wait still runs at `now`. A wait whose end has passed holds
    /// nothing, even before a frame attempt ends it ([`Self::admit_failure_retry`]).
    pub(crate) fn failure_backoff_holds(&self, now: Instant) -> bool {
        self.failure_retry_at().is_some_and(|at| now < at)
    }

    /// End the wait now for a key or button press, unless one already did
    /// since the wait last ran out. Returns whether it ended.
    pub(crate) fn retry_failure_early(&self) -> bool {
        let retry = self.failure_retry.get();
        let ends = retry.at.is_some() && !retry.early_spent;
        if ends {
            self.failure_retry.set(FailureRetry {
                at: None,
                early_spent: true,
            });
        }
        ends
    }

    /// End the wait: what the frame was dropped by is gone. The streak stays, so the next failure
    /// waits as long as it would have.
    pub(crate) fn end_failure_wait(&self) {
        self.failure_retry.set(FailureRetry::default());
    }

    /// Whether a frame may be attempted at `now`: no wait, or its end has
    /// come, which ends it.
    pub(crate) fn admit_failure_retry(&self, now: Instant) -> bool {
        match self.failure_retry.get().at {
            Some(at) if now < at => false,
            Some(_) => {
                self.failure_retry.set(FailureRetry::default());
                true
            }
            None => true,
        }
    }
}
