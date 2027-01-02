//! A slot's tracked scene: the frame the executor draws again at each tick of its cadence while
//! one of its tracks still moves, with no frame from the owner (ADR-0439 §3). A raster thread
//! draws each tick as it comes; an owner that turns its executor itself draws one in each frame
//! of the window's that has no scene ([`Ticks`]).
//!
//! A track is a function of time the owner stated in the scene, so a tick reads nothing the
//! owner writes: it takes the slot's record only to count itself there and to write the settle
//! report or a failure.
//! Dropping a tracked scene is always sound, since the owner's next frame draws the same
//! tracks at its own time: the owner is told of it, unless that frame is why.

use flui_foundation::{FrameStamp, MonotonicClock, panic::FirstPanic};
use flui_layer::{DamageRegion, FullReason, SceneSnapshot, TrackCadence, TrackSettled, TrackTime};

use super::{
    ExecutorSlot, PresentOutcome, RESET, RasterBackend, RasterExecutor, SlotFailure, SlotId,
    draw::{DrawResult, DrawState, draw},
    hold, hold_panic, retire, surface_lost,
};

/// Who moves the tracks of the scenes the slots show, as a step is asked for
/// ([`RasterExecutor::step_with`]).
#[expect(
    clippy::exhaustive_enums,
    reason = "every way a step is asked for, matched whole by the executor"
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ticks {
    /// The executor, by its clock: it draws each tick that is due, and a frame at the tick due
    /// then. A raster thread, which no frame turns.
    Due,
    /// The owner, in its windows' frames: a frame is drawn at its own time and no tick is.
    None,
    /// The owner, in a frame of `slot`'s window that drew no scene of its own: the one the slot
    /// shows is drawn again as of `at`, the frame's time, unless it shows that time already.
    InFrame {
        /// The slot of the window whose frame it is.
        slot: SlotId,
        /// The frame's time, which its animations show.
        at: TrackTime,
    },
}

/// A frame whose tracks still move, with the tick the slot last drew it at.
pub(super) struct TrackedScene {
    pub(super) frame: SceneSnapshot,
    pub(super) cadence: TrackCadence,
    /// When the scene's last track settles.
    pub(super) settles: TrackTime,
    /// When the last of them does that moves with an end, which the owner is told of
    /// ([`SceneVersion::tracks_rest_at`](flui_layer::SceneVersion::tracks_rest_at)).
    pub(super) rests_at: Option<TrackTime>,
    /// The last tick the slot drew.
    pub(super) passed: TrackTime,
    /// When the window is asked again for the room it refused a tick.
    pub(super) asks_again: Option<TrackTime>,
}

impl TrackedScene {
    /// How often the window is asked between two ticks for the room it refused one. It
    /// refuses while its chain is full or shows a frame of its own yet to be seen, and
    /// for one about to come, which may turn out to have nothing to draw: the refresh
    /// would show nothing new.
    const ASKS_PER_TICK: u32 = 4;

    /// When a tick is next due.
    pub(super) const fn next_tick(&self) -> TrackTime {
        match self.asks_again {
            Some(at) => at,
            None => self.drawn_after(self.passed),
        }
    }

    /// From when on the tick after `tick` is drawn.
    const fn drawn_after(&self, tick: TrackTime) -> TrackTime {
        self.cadence.drawn_from(self.cadence.tick_after(tick))
    }

    /// The tick to draw when the clock reads `now`, if it is later than the one passed.
    fn due(&self, now: TrackTime) -> Option<TrackTime> {
        let tick = self.cadence.tick_drawn_at(now);
        (tick > self.passed && self.asks_again.is_none_or(|at| at <= now)).then_some(tick)
    }

    /// The window refused at `now` the tick that was due.
    fn refused(&mut self, now: TrackTime) {
        let soon = now.saturating_add(self.cadence.interval() / Self::ASKS_PER_TICK);
        self.asks_again = Some(soon.min(self.drawn_after(self.cadence.tick_drawn_at(now))));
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
    /// When the last track of a frame that is sampled on a cadence settles.
    pub(super) settles: Option<TrackTime>,
}

impl Sampling {
    /// Every track at rest: a frame with no cadence or no track.
    const AT_REST: Self = Self {
        at: TrackTime::REST,
        moving: None,
        settles: None,
    };

    /// Where `frame` is sampled now, after `shown`, the tick the slot drew last while its tracks
    /// moved. An owner that draws the ticks in its frames shows each at its own time. The clock
    /// shows it at that time until it is seen, and at the newest tick once it is late; it is read
    /// only for a frame that holds a track and a cadence, and a read that panics draws the frame
    /// at rest and is held in `first`. What a tick showed before the frame came is not taken back.
    pub(super) fn of(
        frame: &SceneSnapshot,
        shown: Option<TrackTime>,
        ticks: Ticks,
        clock: &dyn MonotonicClock,
        first: &mut FirstPanic,
    ) -> Self {
        let (Some(cadence), Some(settles)) =
            (frame.cadence, frame.scene.version().tracks_settle_at())
        else {
            return Self::AT_REST;
        };
        let own = match ticks {
            Ticks::Due => track_now(clock, first).map(|now| cadence.tick_drawn_at(now)),
            Ticks::None | Ticks::InFrame { .. } => Some(cadence.anchor()),
        };
        let Some(own) = own else {
            return Self::AT_REST;
        };
        let at = (shown.unwrap_or(TrackTime::ZERO)).max(own);
        Self {
            at,
            moving: (at < settles).then_some((cadence, settles)),
            settles: Some(settles),
        }
    }
}

/// The draw of a moving scene that a slot's window shows. It outlives the [`TrackedScene`] of a
/// draw that failed: the tracks stand still on the screen until one succeeds.
#[derive(Clone, Copy)]
pub(super) struct TracksSeen {
    cadence: TrackCadence,
    /// The tick the tracks are shown at.
    at: TrackTime,
    /// When the last of them settles.
    settles: TrackTime,
}

/// The clock's reading on the track timeline, read under containment: the clock is the owner's
/// code.
fn track_now(clock: &dyn MonotonicClock, first: &mut FirstPanic) -> Option<TrackTime> {
    first.contain(|| TrackTime::now(clock))
}

/// What a tick of one slot did.
#[derive(Clone, Copy, Default)]
pub(super) struct TickResult {
    /// Whether the slot drew its scene at a new tick.
    pub(super) drawn: bool,
    /// Whether the window presented that tick: one that moves nothing the window shows is not.
    pub(super) presented: bool,
    /// Whether the tick's draw reached the painter ([`DrawResult::painted`]).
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

    /// The window's picture stands for a draw, at `at`, of a scene that is drawn on `cadence` and
    /// rests from `settles` on. Answers the ticks nobody saw since the draw of a moving scene it
    /// showed before. Where the rate changed between the two the slower one counts: the first draw at
    /// the new rate comes as late as the old one or the new one has it.
    pub(super) fn shows_tracks(
        &mut self,
        cadence: TrackCadence,
        at: TrackTime,
        settles: TrackTime,
    ) -> u64 {
        let seen = (at < settles).then_some(TracksSeen {
            cadence,
            at,
            settles,
        });
        let Some(before) = std::mem::replace(&mut self.tracks_seen, seen) else {
            return 0;
        };
        let slower = if before.cadence.interval() < cadence.interval() {
            cadence
        } else {
            before.cadence
        };
        slower.passed_over(before.at, at, before.settles)
    }

    /// The slot shows `frame` at `at`: once the last of its tracks that come to rest, at `rests_at`,
    /// does, the slot's record tells the owner, whatever moves on without end beside them. Once for
    /// each settle time, since a render object may keep a settled track in every scene from then
    /// on. Answers whether the owner is told.
    pub(super) fn tracks_rest(
        &mut self,
        frame: FrameStamp,
        at: TrackTime,
        rests_at: Option<TrackTime>,
    ) -> bool {
        let rests = rests_at.filter(|rests| *rests <= at);
        let told = rests.is_some() && self.rest_told != rests;
        if told {
            self.rest_told = rests;
            self.inbox.lock().track_settled = Some(TrackSettled::new(frame, at));
        }
        told
    }

    /// The tick the slot shows of a scene whose tracks still move.
    pub(super) fn shows_tick(&self) -> Option<TrackTime> {
        self.tracked.as_ref().map(|tracked| tracked.passed)
    }
}

impl<B: RasterBackend> RasterExecutor<B> {
    /// The earliest tick a slot's tracked scene is next drawn at; `None` while no track moves.
    #[must_use]
    pub fn next_track_tick(&self) -> Option<TrackTime> {
        self.slots
            .iter()
            .flatten()
            .filter_map(|slot| slot.tracked.as_ref().map(TrackedScene::next_tick))
            .min()
    }

    /// Whether `slot` shows a scene one of whose tracks still moves, so a window whose owner
    /// turns the executor itself runs a frame at each refresh ([`Ticks::InFrame`]).
    #[must_use]
    pub fn tracks_move(&self, slot: SlotId) -> bool {
        (self.slots.iter().flatten()).any(|held| held.id == slot && held.tracked.is_some())
    }

    /// Draw slot `index`'s tracked scene at the tick `ticks` asks for, when the slot has not
    /// shown that tick yet. The scene is the one the slot shows, so the draw owes nothing of
    /// the owner's: what the tracks moved is the backend's to know, which holds the image they
    /// moved on (ADR-0530 §3).
    pub(super) fn tick(
        &mut self,
        index: usize,
        ticks: Ticks,
        first: &mut FirstPanic,
    ) -> TickResult {
        let Self {
            backend,
            slots,
            shared,
            clock,
            fault_rebuilds,
            ..
        } = self;
        if !shared.work_goes_on() {
            return TickResult::default();
        }
        let Some(slot) = slots.get_mut(index).and_then(Option::as_mut) else {
            return TickResult::default();
        };
        // The scene is the tick's while it draws, and goes back to the slot when no tick is due
        // or a track still moves in what the tick drew.
        let Some(mut tracked) = slot.tracked.take() else {
            return TickResult::default();
        };
        // A slot hidden or configured again since the frame no longer shows it: the owner's
        // next frame, which such a slot draws in full, takes the tracks up.
        if !slot.visibility.is_shown() || tracked.frame.stamp.surface_generation != slot.applied {
            slot.owe_full(RESET);
            return Self::cut_tracks(slot, tracked, None, first);
        }
        let asked = match ticks {
            Ticks::Due => track_now(&**clock, first).and_then(|now| Some((now, tracked.due(now)?))),
            Ticks::InFrame { slot: of, at } if of == slot.id => {
                (at > tracked.passed).then_some((at, at))
            }
            Ticks::InFrame { .. } | Ticks::None => None,
        };
        let Some((now, at)) = asked else {
            slot.tracked = Some(tracked);
            return TickResult::default();
        };
        // A tick takes room in the window's swap chain that its next frame may need. The one the
        // tracks settle at is drawn whatever the answer: the owner is told of it. An executor on
        // the owner's thread draws a tick in a frame of the window's.
        let asks = shared.is_threaded() && at < tracked.settles;
        if asks {
            let interval = tracked.cadence.interval();
            let mut caught = FirstPanic::new();
            let Some(room) =
                shared.ask_backend(&mut caught, || backend.tick_has_room(slot.id, interval))
            else {
                hold_panic(&slot.inbox, caught, first);
                slot.owe_full(RESET);
                return Self::cut_tracks(slot, tracked, None, first);
            };
            if !room {
                tracked.refused(now);
                slot.tracked = Some(tracked);
                return TickResult::default();
            }
        }
        let damage = match (slot.full_redraw, tracked.frame.damage) {
            (Some(reason), _) => DamageRegion::Full(reason),
            // The host draws every frame in full, and its tracks' ticks with them.
            (None, off @ DamageRegion::Full(FullReason::DamageOff)) => off,
            (None, _) => DamageRegion::Unchanged,
        };
        let state = DrawState {
            shared,
            rebuilds: fault_rebuilds,
        };
        let (draw_result, after) = draw(backend, slot, state, |backend, id| {
            let outcome =
                backend.render(id, tracked.frame.stamp, &tracked.frame.scene, damage, at)?;
            // A tick settles nothing, so no record takes its counters.
            Ok((outcome, None))
        });
        let rendered = draw_result.painted();
        let unshown = !matches!(
            draw_result,
            DrawResult::Shown {
                outcome: PresentOutcome::Presented,
                ..
            }
        );
        let mut caught = FirstPanic::new();
        if asks && unshown {
            shared.ask_backend(&mut caught, || backend.tick_not_presented(slot.id));
        }
        // The draw's own failure is held first, a later backend call's after it.
        let mut tick_result = Self::settle_tick(slot, tracked, draw_result, at, rendered, first);
        tick_result.told |=
            after.is_some() || caught.is_held() || slot.inbox.lock().left_out.is_held();
        if let Some(payload) = after {
            hold(&slot.inbox, SlotFailure::Panicked(payload), first);
        }
        hold_panic(&slot.inbox, caught, first);
        tick_result
    }

    /// What a tick's draw did to its slot and its tracked scene.
    fn settle_tick(
        slot: &mut ExecutorSlot,
        tracked: TrackedScene,
        draw_result: DrawResult,
        at: TrackTime,
        rendered: bool,
        first: &mut FirstPanic,
    ) -> TickResult {
        let ended = match draw_result {
            DrawResult::Shown {
                outcome,
                owes_redraw,
                ..
            } => {
                let presented = outcome == PresentOutcome::Presented;
                let passed_over = slot.shows_tracks(tracked.cadence, at, tracked.settles);
                let rests = at >= tracked.settles;
                let told = slot.tracks_rest(tracked.frame.stamp, at, tracked.rests_at);
                // A tick that changed nothing on the screen hides no late one before it.
                if presented {
                    slot.full_redraw = None;
                    let mut state = slot.inbox.lock();
                    state.count_ticks(1, passed_over);
                    // The next tick draws the scene again; the last one asks the owner.
                    slot.asked_to_redraw.presented(
                        tracked.frame.scene.version().id(),
                        owes_redraw.filter(|_| rests),
                        &mut state.redraw_owed,
                    );
                }
                if rests {
                    // The last track rests in what the slot shows now: the ticks end.
                    retire(Some(tracked.frame), None, first);
                } else {
                    slot.tracked = Some(TrackedScene {
                        passed: at,
                        asks_again: None,
                        ..tracked
                    });
                }
                TickResult {
                    drawn: true,
                    presented,
                    told: told || rests,
                    ..TickResult::default()
                }
            }
            DrawResult::NotShown => Self::cut_tracks(slot, tracked, None, first),
            // The failure that ended the ticks waits in the slot's record for the owner.
            DrawResult::Refused { error, loss, .. } => {
                let extra = {
                    let mut state = slot.inbox.lock();
                    surface_lost(&mut state, &mut slot.applied, loss);
                    state.hold_failure(SlotFailure::Refused(error))
                };
                Self::cut_tracks(slot, tracked, extra, first)
            }
            DrawResult::Panicked { payload, .. } => {
                hold(&slot.inbox, SlotFailure::Panicked(payload), first);
                Self::cut_tracks(slot, tracked, None, first)
            }
        };
        TickResult { rendered, ..ended }
    }

    /// End the ticks of `tracked` with its tracks on their way, for anything but a frame that
    /// takes them up: the slot's record asks the owner for that frame. `extra` is a failure the
    /// record had no place for.
    pub(super) fn cut_tracks(
        slot: &ExecutorSlot,
        tracked: TrackedScene,
        extra: Option<SlotFailure>,
        first: &mut FirstPanic,
    ) -> TickResult {
        slot.inbox.lock().tracks_cut = true;
        retire(Some(tracked.frame), extra, first);
        TickResult {
            told: true,
            ..TickResult::default()
        }
    }
}
