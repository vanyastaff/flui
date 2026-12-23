//! A slot's tracked scene: the frame the executor draws again at each tick of its cadence while
//! one of its tracks still moves, with no frame from the owner (ADR-0439 §3).
//!
//! A track is a function of time the owner stated in the scene, so a tick reads nothing the
//! owner writes: it takes the slot's record only to write the settle report or a failure.
//! Dropping a tracked scene is always sound, since the owner's next frame draws the same
//! tracks at its own time; a tick that cannot draw drops it, and one the backend refused or that
//! panicked tells the owner.

use flui_foundation::{MonotonicClock, panic::FirstPanic};
use flui_layer::{DamageRegion, FullReason, SceneSnapshot, TrackCadence, TrackSettled, TrackTime};

use super::{
    ExecutorSlot, PresentOutcome, RESET, RasterBackend, RasterExecutor, SlotFailure,
    draw::{DrawState, Drawn, draw},
    hold, hold_panic, retire, surface_lost,
};

/// A frame whose tracks still move, with the tick the slot last drew it at.
pub(super) struct TrackedScene {
    pub(super) frame: SceneSnapshot,
    pub(super) cadence: TrackCadence,
    /// When the scene's last track settles.
    pub(super) settles: TrackTime,
    /// The last tick the slot drew, or left to the window's next frame.
    pub(super) passed: TrackTime,
}

impl TrackedScene {
    /// The first tick after the one passed.
    pub(super) const fn next_tick(&self) -> TrackTime {
        self.cadence.tick_after(self.passed)
    }

    /// The tick to draw when the clock reads `now`, if it is later than the one passed.
    fn due(&self, now: TrackTime) -> Option<TrackTime> {
        let tick = self.cadence.tick_at_or_before(now);
        (tick > self.passed).then_some(tick)
    }
}

/// Where a frame's tracks are sampled.
#[derive(Clone, Copy)]
pub(super) struct Sampling {
    /// The tick the frame is drawn at; [`TrackTime::REST`] for a frame with no cadence or no
    /// track.
    pub(super) at: TrackTime,
    /// The cadence and the settle time of a frame one of whose tracks still moves at `at`.
    pub(super) moving: Option<(TrackCadence, TrackTime)>,
    /// Whether the frame is sampled on a cadence at all.
    pub(super) on_cadence: bool,
}

impl Sampling {
    /// Every track at rest: a frame with no cadence or no track.
    const AT_REST: Self = Self {
        at: TrackTime::REST,
        moving: None,
        on_cadence: false,
    };

    /// Where `frame` is sampled now. The clock is read only for a frame that holds a track and
    /// a cadence; a read that panics draws the frame at rest and is held in `first`.
    pub(super) fn of(
        frame: &SceneSnapshot,
        clock: &dyn MonotonicClock,
        first: &mut FirstPanic,
    ) -> Self {
        let (Some(cadence), Some(settles)) =
            (frame.cadence, frame.scene.version().tracks_settle_at())
        else {
            return Self::AT_REST;
        };
        let Some(now) = track_now(clock, first) else {
            return Self::AT_REST;
        };
        let at = cadence.tick_at_or_before(now);
        Self {
            at,
            moving: (at < settles).then_some((cadence, settles)),
            on_cadence: true,
        }
    }
}

/// The clock's reading on the track timeline, read under containment: the clock is the owner's
/// code.
fn track_now(clock: &dyn MonotonicClock, first: &mut FirstPanic) -> Option<TrackTime> {
    first.contain(|| TrackTime::now(clock))
}

/// What a tick of one slot did.
#[derive(Clone, Copy, Default)]
pub(super) struct Ticked {
    /// Whether the slot drew its scene at a new tick.
    pub(super) drawn: bool,
    /// Whether the tick's draw reached the painter ([`Drawn::painted`]).
    pub(super) rendered: bool,
    /// Whether the slot's record holds something new for the owner: the settle report, or a
    /// failure of the tick's.
    pub(super) told: bool,
}

impl ExecutorSlot {
    /// Stop drawing the tracked scene, and hand its frame back for `retire`.
    pub(super) fn forget_tracks(&mut self) -> Option<SceneSnapshot> {
        self.tracked.take().map(|tracked| tracked.frame)
    }
}

impl<B: RasterBackend> RasterExecutor<B> {
    /// The earliest tick a slot's tracked scene is next drawn at; `None` while no track moves.
    pub(super) fn next_track_tick(&self) -> Option<TrackTime> {
        self.slots
            .iter()
            .flatten()
            .filter_map(|slot| slot.tracked.as_ref().map(TrackedScene::next_tick))
            .min()
    }

    /// Draw slot `index`'s tracked scene at the cadence's newest tick, when the slot has not
    /// shown that tick yet. The draw repaints the whole target: what a track moved since the
    /// last tick is not in any damage the owner sent.
    pub(super) fn tick(&mut self, index: usize, first: &mut FirstPanic) -> Ticked {
        let Self {
            backend,
            slots,
            shared,
            clock,
            fault_rebuilds,
            ..
        } = self;
        if !shared.work_goes_on() {
            return Ticked::default();
        }
        let Some(slot) = slots.get_mut(index).and_then(Option::as_mut) else {
            return Ticked::default();
        };
        // The scene is the tick's while it draws, and goes back to the slot when no tick is due
        // or a track still moves in what the tick drew.
        let Some(mut tracked) = slot.tracked.take() else {
            return Ticked::default();
        };
        // A slot hidden or configured again since the frame no longer shows it: the owner's
        // next frame, which a hidden or resized slot owes in full, takes the tracks up.
        if !slot.visibility.is_shown() || tracked.frame.stamp.surface_generation != slot.applied {
            slot.owe_full(RESET);
            retire(Some(tracked.frame), None, first);
            return Ticked::default();
        }
        let Some(at) = track_now(&**clock, first).and_then(|now| tracked.due(now)) else {
            slot.tracked = Some(tracked);
            return Ticked::default();
        };
        // A tick takes room in the window's swap chain that its next frame may need. The one the
        // tracks settle at is drawn whatever the answer: the owner is told of it. An executor on
        // the owner's thread draws a tick in a frame of the window's.
        let asks = shared.is_threaded() && at < tracked.settles;
        if asks {
            let interval = tracked.cadence.interval();
            let mut caught = FirstPanic::new();
            let Some(room) = caught.contain(|| backend.tick_has_room(slot.id, interval)) else {
                hold_panic(&slot.inbox, caught, first);
                slot.owe_full(RESET);
                retire(Some(tracked.frame), None, first);
                return Ticked {
                    told: true,
                    ..Ticked::default()
                };
            };
            if !room {
                tracked.passed = at;
                slot.tracked = Some(tracked);
                return Ticked::default();
            }
        }
        let damage = DamageRegion::Full(slot.full_redraw.unwrap_or(FullReason::TrackSampled));
        let state = DrawState {
            shared,
            rebuilds: fault_rebuilds,
        };
        let (drawn, after) = draw(backend, slot, state, |backend, id| {
            let outcome =
                backend.render(id, tracked.frame.stamp, &tracked.frame.scene, damage, at)?;
            // A tick settles nothing, so no record takes its counters.
            Ok((outcome, None))
        });
        let rendered = drawn.painted();
        let unshown = !matches!(
            drawn,
            Drawn::Shown {
                outcome: PresentOutcome::Presented,
                ..
            }
        );
        let mut caught = FirstPanic::new();
        if asks && unshown {
            caught.contain(|| backend.tick_not_presented(slot.id));
        }
        // The draw's own failure is held first, a later backend call's after it.
        let mut ticked = Self::settle_tick(slot, tracked, drawn, at, rendered, first);
        ticked.told |= after.is_some() || caught.is_held();
        if let Some(payload) = after {
            hold(&slot.inbox, SlotFailure::Panicked(payload), first);
        }
        hold_panic(&slot.inbox, caught, first);
        ticked
    }

    /// What a tick's draw did to its slot and its tracked scene.
    fn settle_tick(
        slot: &mut ExecutorSlot,
        tracked: TrackedScene,
        drawn: Drawn,
        at: TrackTime,
        rendered: bool,
        first: &mut FirstPanic,
    ) -> Ticked {
        match drawn {
            Drawn::Shown { outcome, .. } => {
                if outcome == PresentOutcome::Presented {
                    slot.full_redraw = None;
                }
                if at < tracked.settles {
                    slot.tracked = Some(TrackedScene {
                        passed: at,
                        ..tracked
                    });
                    return Ticked {
                        drawn: true,
                        rendered,
                        told: false,
                    };
                }
                // The last track rests in what the slot shows now: the ticks end, and the
                // record says so.
                slot.inbox.lock().track_settled = Some(TrackSettled {
                    frame: tracked.frame.stamp,
                    at,
                });
                retire(Some(tracked.frame), None, first);
                Ticked {
                    drawn: true,
                    rendered,
                    told: true,
                }
            }
            Drawn::NotShown => {
                retire(Some(tracked.frame), None, first);
                Ticked {
                    drawn: false,
                    rendered,
                    told: false,
                }
            }
            // The failure that ended the ticks waits in the slot's record for the owner.
            Drawn::Refused { error, loss, .. } => {
                let extra = {
                    let mut state = slot.inbox.lock();
                    surface_lost(&mut state, &mut slot.applied, loss);
                    state.hold_failure(SlotFailure::Refused(error))
                };
                retire(Some(tracked.frame), extra, first);
                Ticked {
                    drawn: false,
                    rendered,
                    told: true,
                }
            }
            Drawn::Panicked { payload, .. } => {
                hold(&slot.inbox, SlotFailure::Panicked(payload), first);
                retire(Some(tracked.frame), None, first);
                Ticked {
                    drawn: false,
                    rendered,
                    told: true,
                }
            }
        }
    }
}
