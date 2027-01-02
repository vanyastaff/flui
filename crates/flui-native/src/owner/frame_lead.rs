//! How long before its refresh a window's frame starts (ADR-0514).
//!
//! What a frame shows was read as it started: one that starts early shows old input,
//! and one that starts late misses its refresh. The first costs every frame a little,
//! the second costs one frame a whole refresh. [`FrameLead`] weighs the two by how long
//! the window's frames took lately, each from the moment it was to start until the GPU
//! was done with it, and gives the next one the lead that costs least: a few
//! milliseconds for light frames, up to two refreshes for frames that overlap. Where each
//! frame is shown for several refreshes ([`FramePace`]), it is weighed in the time from one
//! frame to the next.
//!
//! Where the word of a refresh comes from is the host's: its swap chain says how many
//! presents it still holds ([`ChainState`]), and the system says when a refresh began.

#![forbid(unsafe_code)]

use std::num::NonZeroU32;
use std::time::Duration;

use smallvec::SmallVec;
use web_time::Instant;

use super::frame_pace::FramePace;

/// In how many steps the time from one frame to the next is measured, which is a refresh, or
/// several where each frame is shown for as many.
const STEPS: usize = 32;

/// The intervals between frames that the longest lead lasts: a chain of two presents is full
/// then, and a frame starts as soon as it has room.
const CHAIN: NonZeroU32 = NonZeroU32::new(2).unwrap();

/// That lead in steps.
const FULL: usize = CHAIN.get() as usize * STEPS;

/// How many whole steps of an `interval` a `span` takes, two intervals at most.
fn steps_of(span: Duration, interval: Duration) -> usize {
    let steps = span.as_nanos() * STEPS as u128 / interval.as_nanos().max(1);
    usize::try_from(steps).unwrap_or(FULL).min(FULL)
}

/// `steps` of an `interval`.
fn span(steps: usize, interval: Duration) -> Duration {
    interval.mul_f32(steps as f32 / STEPS as f32)
}

/// What a swap chain has for a window's next frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChainState {
    /// It holds so many presents, those on their way to it among them, and has `room`
    /// for one more or not. The display takes one at each refresh.
    Holds { presents: u32, room: bool },
    /// A compositor took the last present out of it, to show it from the refresh nearest to
    /// `seen` on, which may be long ago; there is room for the next.
    #[cfg(any(wayland_host, test))]
    Shows { seen: Instant },
    /// Nothing says what it holds, or the frame is not for it: it waits for nothing and
    /// tells nothing.
    #[cfg(any(room_host, test))]
    Unawaited,
}

/// What a host knows as it asks whether a window's next frame starts.
#[derive(Debug, Clone, Copy)]
pub(crate) struct StartQuery {
    pub(crate) chain: ChainState,
    /// When a refresh of the window's display began, the newest told of. It may lie a
    /// little ahead.
    pub(crate) refreshed: Option<Instant>,
    /// When the chain let go of a present that it still held at the last ask; `None` where
    /// it did not, or the host's thread was busy as it did and cannot say when.
    pub(crate) left: Option<Instant>,
    /// How long before a refresh the system takes the presents it shows then, as far as it
    /// says so: a compositor draws all windows after that.
    pub(crate) taken_before: Duration,
    /// When the frame was asked for first; `None` where nobody knows.
    pub(crate) wanted: Option<Instant>,
    /// The renderer drew on its own since the window's last frame, so what the chain
    /// holds is not the window's alone.
    pub(crate) drawn_between: bool,
}

/// One frame a window started, as the measure of its time names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ticket {
    pub(super) number: u32,
    /// It is the first one after a rest, whose time says nothing of those that follow: the
    /// machine slowed down meanwhile.
    pub(super) after_rest: bool,
}

/// A frame that started, as [`FrameLead`] had it start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Start {
    pub(crate) ticket: Ticket,
    /// The refresh it is to be seen at, where one is known.
    pub(crate) due: Option<Instant>,
    /// When it was to start; `None` where nothing tells, and its time is not measured.
    pub(crate) planned: Option<Instant>,
    /// The refresh whose time its animations show, as many before the one it is seen at as
    /// that of the frame before: each moves on by as much as the display does, whenever its
    /// frame starts.
    pub(crate) follows: Option<Instant>,
}

/// How long the window's frames took lately, in steps of an interval.
///
/// The weight of a frame halves in 256 of them.
#[derive(Clone, Debug)]
struct Needs {
    /// The weight of the frames that took each number of steps and less than one more, and
    /// last of those that took two intervals or more.
    weights: [f32; FULL + 1],
    /// The weight of the next frame: it grows, and the others need not be touched.
    next: f32,
}

impl Default for Needs {
    fn default() -> Self {
        // The first frames measured start as the chain runs empty.
        let mut weights = [0.0; FULL + 1];
        weights[STEPS - 5] = 0.25;
        Self { weights, next: 1.0 }
    }
}

impl Needs {
    /// How many frames seen a refresh sooner a refresh without a new frame is worth.
    const WORTH: u16 = 128;
    /// The 256th root of two.
    const GROWS: f32 = 1.002_711_3;
    /// How much of a frame's weight is left a step above it. The next one may take longer
    /// than each before it.
    const NEAR: f32 = 0.135;
    /// Where the weights are brought back to one, long before they lose precision.
    const HEAVY: f32 = 1e9;

    /// A frame took so many `steps`.
    fn took(&mut self, steps: usize) {
        self.weights[steps.min(FULL)] += self.next;
        self.next *= Self::GROWS;
        if self.next > Self::HEAVY {
            for weight in &mut self.weights {
                *weight /= self.next;
            }
            self.next = 1.0;
        }
    }

    /// The lead that costs least, by the frames seen: each step of it a step of latency,
    /// each refresh that a longer frame misses one without a new frame, and each frame done
    /// `early` steps before it had to be as much. Such a one is seen a refresh too soon, where
    /// frames are shown for several: no present before it holds it back.
    fn least(&self, early: Option<usize>) -> usize {
        let all: f32 = self.weights.iter().sum();
        // The weight of the frames that take longer than each number of steps.
        let mut longer = [0.0; FULL + 1];
        let (mut left, mut near) = (all, 0.0);
        for (steps, longer) in longer.iter_mut().enumerate() {
            *longer = left + near;
            left -= self.weights[steps];
            near = (near + self.weights[steps]) * Self::NEAR;
        }
        let mut shorter = 0.0;
        let mut least = (f32::INFINITY, FULL);
        for steps in 1..=FULL {
            if let Some(took) = early.and_then(|early| steps.checked_sub(early + 1)) {
                shorter += self.weights[took];
            }
            // One that takes a refresh more than its lead misses two. Those that no lead has in
            // time count once, and nothing helps them.
            let missed = if steps == FULL {
                0.0
            } else {
                let two = longer.get(steps + STEPS);
                longer[steps] + two.map_or(0.0, |two| two - self.weights[FULL])
            };
            let cost =
                steps as f32 / STEPS as f32 + f32::from(Self::WORTH) * (missed + shorter) / all;
            if cost < least.0 {
                least = (cost, steps);
            }
        }
        least.1
    }
}

/// What the measured time of a frame leaves out: the compositor's own work before a
/// refresh, or a GPU that tells no time. It shows in the frames that were late though their
/// time fitted, and so many steps more of the lead make up for it.
///
/// How many it takes no late frame says, and it may be late whatever its lead, as with a
/// compositor that misses a refresh of its own now and then. So the frames with each number
/// of steps are counted, and the steps are those that cost least by that, as in [`Needs`].
#[derive(Clone, Debug)]
struct Unseen {
    steps: usize,
    /// How the frames did with each number of steps.
    tallies: [Tally; FULL + 1],
    /// For how many frames more those of other steps than the present ones are kept.
    known: u32,
    /// How many frames were there since the steps changed.
    since: u32,
    /// After how many of them fewer steps are tried, and how many fewer.
    wait: u32,
    fewer: usize,
}

/// How many frames there were, and how many of them were late though their time fitted.
#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    frames: u32,
    late: u32,
}

impl Tally {
    /// How many frames count, or a need that comes after a long calm would be a rare one for
    /// as long.
    const MOST: u32 = 1024;

    fn with(self, other: Self) -> Self {
        Self {
            frames: self.frames + other.frames,
            late: self.late + other.late,
        }
    }

    /// The share of the late ones.
    fn share(self) -> f32 {
        self.late as f32 / self.frames.max(1) as f32
    }

    /// These, or half as many of each where they are as many as count.
    fn aged(self) -> Self {
        if self.frames < Self::MOST {
            return self;
        }
        Self {
            frames: self.frames / 2,
            late: self.late.div_ceil(2),
        }
    }

    /// Whether chance may be all that makes the late ones of these more than those of the
    /// `others`: they are no more than a deviation above what both have.
    fn is_like(self, others: Self) -> bool {
        let all = self.with(others);
        let expected = self.frames as f32 * all.share();
        let deviation = (expected * others.frames as f32 / all.frames.max(1) as f32).sqrt();
        self.late as f32 <= expected + deviation + 0.5
    }
}

impl Default for Unseen {
    fn default() -> Self {
        Self {
            steps: 0,
            tallies: [Tally::default(); FULL + 1],
            known: Self::KNOWN,
            since: 0,
            wait: Self::TRIES,
            fewer: 1,
        }
    }
}

impl Unseen {
    /// After how many frames fewer steps are tried at the soonest.
    const TRIES: u32 = 128;
    /// For how many frames what became of others with other steps counts.
    const KNOWN: u32 = 8192;

    /// The numbers of steps that frames had, from the most on, where those that did alike are
    /// one: the least steps of them, and how all did.
    fn tried(&self) -> impl Iterator<Item = (usize, Tally)> {
        let mut tried = (0..=FULL)
            .rev()
            .map(|steps| (steps, self.tallies[steps]))
            .filter(|(_, tally)| tally.frames > 0)
            .peekable();
        std::iter::from_fn(move || {
            let (mut least, mut all) = tried.next()?;
            while let Some((steps, tally)) = tried.next_if(|(_, tally)| tally.is_like(all)) {
                (least, all) = (steps, all.with(tally));
            }
            Some((least, all))
        })
    }

    /// More steps than any frame had: one, or as many as lie between the most and the least.
    fn next(&self) -> Option<usize> {
        let had = |steps: &usize| self.tallies[*steps].frames > 0;
        let (least, most) = ((0..=FULL).find(had)?, (0..=FULL).rfind(had)?);
        (most < FULL).then(|| (most + (most - least).clamp(1, STEPS / 2)).min(FULL))
    }

    /// A frame was late whose own time fitted its lead: the steps are chosen again, those not
    /// tried yet as if no frame were late with them.
    fn on_late_frame(&mut self) {
        let tally = &mut self.tallies[self.steps];
        tally.late += 1;
        // The more frames are late, the more there is to win where what is known is wrong.
        let costs = u32::from(Needs::WORTH) * tally.late / (tally.frames + 1);
        self.count_frame(1 + costs);
        let next = self.next();
        let cost = |(steps, tally): (usize, Tally)| {
            steps as f32 / STEPS as f32 + f32::from(Needs::WORTH) * tally.share()
        };
        let steps = (next.map(|next| (next, Tally::default())).into_iter())
            .chain(self.tried())
            .min_by(|one, other| cost(*one).total_cmp(&cost(*other)))
            .map_or(self.steps, |(steps, _)| steps);
        if steps == self.steps {
            return;
        }
        if Some(steps) == next {
            (self.wait, self.fewer) = ((self.wait / 2).max(Self::TRIES), 1);
        } else if steps > self.steps {
            // They were needed: the next try waits longer, and leaves half as many out. Where
            // one was one too many, it leaves out all: the need may have ended.
            self.wait = (self.wait * 2).min(Self::KNOWN);
            self.fewer = match (steps - self.steps) / 2 {
                0 => steps,
                half => half,
            };
        }
        self.set_steps(steps);
    }

    fn on_timely_frame(&mut self) {
        self.count_frame(1);
        if self.since >= self.wait && self.steps > 0 {
            let fewer = self.fewer.min(self.steps);
            self.fewer = fewer * 2;
            self.set_steps(self.steps - fewer);
        }
    }

    fn set_steps(&mut self, steps: usize) {
        (self.steps, self.since) = (steps, 0);
    }

    /// One frame more, which is worth so many of those that [`Self::KNOWN`] counts.
    fn count_frame(&mut self, worth: u32) {
        let mut tally = self.tallies[self.steps].aged();
        tally.frames += 1;
        self.known = self.known.saturating_sub(worth);
        if self.known == 0 {
            self.tallies = [Tally::default(); FULL + 1];
            self.known = Self::KNOWN;
        }
        self.tallies[self.steps] = tally;
        self.since = self.since.saturating_add(1);
    }
}

/// How many frames may start until the time of one is told.
const UNTOLD: usize = 8;

/// How long before its refresh a frame that was asked for in time could start.
#[derive(Clone, Copy, Debug)]
struct GivenLead {
    steps: usize,
    /// The chain got room for it no sooner, so no lead is longer.
    longest: bool,
}

/// A frame that started, until so many more did.
#[derive(Clone, Copy, Debug)]
struct StartedFrame {
    ticket: Ticket,
    /// The refresh it is to be seen at, moved on where it missed it.
    due: Instant,
    /// `None` where it was asked for too late for its lead.
    given: Option<GivenLead>,
    /// It started at once, since one shortly before it was late.
    after_late: bool,
    /// How many refreshes it missed, as far as is known until the next one starts.
    missed: u32,
    /// How many steps it took, once that is told.
    took: Option<usize>,
}

/// The wait of the next frame.
#[derive(Clone, Copy, Debug)]
struct Wait {
    /// When the host asked first.
    since: Instant,
    presents: u32,
    room: bool,
    /// When the chain got room, where the frame had to wait for it.
    freed: Option<Instant>,
    /// The system told of a refresh, so the chain need not.
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "an X11 window hears each word of its chain")
    )]
    told: bool,
    /// When the frame was to start where it is the first after a rest.
    rested_until: Option<Instant>,
}

/// What a frame that starts now starts with.
#[derive(Clone, Copy, Debug)]
struct Plan {
    due: Option<Instant>,
    planned: Option<Instant>,
    /// [`StartedFrame::given`].
    given: Option<GivenLead>,
    /// [`StartedFrame::after_late`].
    after_late: bool,
    after_rest: bool,
}

/// Since when a frame could start.
#[derive(Clone, Copy, Debug)]
struct Ready {
    /// [`StartQuery::wanted`].
    wanted: Instant,
    /// [`Wait::freed`].
    freed: Option<Instant>,
}

impl Ready {
    fn since(self) -> Instant {
        self.freed
            .map_or(self.wanted, |freed| freed.max(self.wanted))
    }
}

/// A frame that starts where no refresh is known.
const NO_REFRESH: Plan = Plan {
    due: None,
    planned: None,
    given: None,
    after_late: false,
    after_rest: false,
};

/// How long before its refresh a window's next frame starts, and what is known of the
/// frames before it.
#[derive(Clone, Debug, Default)]
pub(crate) struct FrameLead {
    needs: Needs,
    unseen: Unseen,
    /// [`StartQuery::taken_before`], in steps, as the last frame asked.
    taken_before: usize,
    /// What the first two come to, in steps; `None` until the time of a frame is told.
    lead: Option<usize>,
    /// How many steps the last frames after a rest took: the longest, a step less at each
    /// since.
    rested: Option<usize>,
    /// How often the window's frames follow one another, as its last one started.
    pace: Option<FramePace>,
    /// The last pace known, in whose intervals the steps above are counted.
    counted_in: Option<FramePace>,
    /// When the chain last let go of a present, which is a refresh too, where that is known.
    let_go: Option<Instant>,
    /// The last frames, the oldest first: those whose time may not have been told yet.
    started_frames: SmallVec<[StartedFrame; UNTOLD]>,
    /// The refresh the last frame was to be seen at.
    last_due: Option<Instant>,
    /// How many refreshes before its own a frame starts, at most since the last rest
    /// ([`Start::follows`]).
    ahead: u32,
    tickets: u32,
    wait: Option<Wait>,
    plan: Option<Plan>,
}

/// How long the refreshes are counted on from one that was told: the error of the period
/// adds up.
const COUNTED: Duration = Duration::from_millis(250);

/// The refreshes of a display around one moment.
#[derive(Clone, Copy, Debug)]
struct Refreshes {
    period: Duration,
    /// The last one that began.
    last: Instant,
    /// How the moment lies to the refresh nearest to it.
    near: Near,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Near {
    /// A little before it: the chain may have given up a present already, since the count
    /// is a little off.
    Before,
    /// A little after it: the word that the chain gave one up may still be on its way.
    After,
    /// Neither, or that word came: the chain says what the display holds.
    Neither,
}

impl Refreshes {
    /// Those of `period` around `now`, counted from the `known` one.
    fn around(now: Instant, known: Instant, period: Duration) -> Self {
        let whole = period.as_nanos().max(1);
        let past = |span: Duration| {
            Duration::from_nanos(u64::try_from(span.as_nanos() % whole).unwrap_or(0))
        };
        let into = match now.checked_duration_since(known) {
            Some(since) => past(since),
            None => match past(known - now) {
                Duration::ZERO => Duration::ZERO,
                until => period.saturating_sub(until),
            },
        };
        let last = now.checked_sub(into).unwrap_or(now);
        let near = if into < period / 4 {
            Near::After
        } else if into > period * 3 / 4 {
            Near::Before
        } else {
            Near::Neither
        };
        Self { period, last, near }
    }

    /// The first refresh at or after `at`, which is not before the last one.
    fn first_from(self, at: Instant) -> Instant {
        self.after(self.count_to(at))
    }

    /// How many refreshes begin until `at`, that one with it.
    fn count_to(self, at: Instant) -> u32 {
        let until = at.saturating_duration_since(self.last).as_nanos();
        u32::try_from(until.div_ceil(self.period.as_nanos().max(1))).unwrap_or(u32::MAX)
    }

    /// How many refreshes begin until the one nearest to `at`, that one with it.
    fn count_near(self, at: Instant) -> u32 {
        let until = (at + self.period / 2).saturating_duration_since(self.last);
        u32::try_from(until.as_nanos() / self.period.as_nanos().max(1)).unwrap_or(u32::MAX)
    }

    /// How many refreshes begin until the one that shows what a compositor took, that one with
    /// it: the one nearest `at` or before it, since a busy thread hears of it late, by which
    /// `at` is late too, and never early.
    fn count_heard(self, at: Instant) -> u32 {
        let until = (at + self.period / 4).saturating_duration_since(self.last);
        u32::try_from(until.as_nanos() / self.period.as_nanos().max(1)).unwrap_or(u32::MAX)
    }

    fn after(self, refreshes: u32) -> Instant {
        self.last + self.period.saturating_mul(refreshes)
    }
}

/// How long before `now` the last refresh began and how long after it the next one does, of a
/// display that refreshes every `period` and began a refresh when it `told` so. `None` where
/// that was too long ago to count on from.
#[cfg(any(windows, test))]
pub(crate) fn beside_refreshes(
    now: Instant,
    told: Instant,
    period: Duration,
) -> Option<(Duration, Duration)> {
    if now.saturating_duration_since(told) > COUNTED {
        return None;
    }
    let since = now.saturating_duration_since(Refreshes::around(now, told, period).last);
    Some((since, period.saturating_sub(since)))
}

impl FrameLead {
    /// When the window's next frame starts, as far as is known at `now`; `None` while the
    /// chain has no room for it. The host asks again then, and at each word of the chain
    /// meanwhile where `awaits_chain` says so.
    ///
    /// The chain says how many refreshes from now the last frame is seen, and the next one
    /// is for the refresh after that. A frame that is still in the chain a refresh after it
    /// was due was late.
    pub(crate) fn asked(&mut self, start_query: StartQuery, now: Instant) -> Option<Instant> {
        self.plan = None;
        let (mut presents, room, shown) = match start_query.chain {
            ChainState::Holds { presents, room } => (presents, room, None),
            #[cfg(any(wayland_host, test))]
            ChainState::Shows { seen } => (u32::from(seen > now), true, Some(seen)),
            #[cfg(any(room_host, test))]
            ChainState::Unawaited => {
                self.wait = None;
                self.started_frames.clear();
                return Some(now);
            }
        };
        let mut wait = self.wait.unwrap_or(Wait {
            since: now,
            presents,
            room,
            freed: None,
            told: false,
            rested_until: None,
        });
        if room && !wait.room {
            wait.freed = Some(now);
        }
        let Some(pace) = self.pace else {
            // The first frame, or a display whose period nobody knows: no refresh to aim at.
            self.wait = Some(Wait {
                presents,
                room,
                ..wait
            });
            return room.then_some(now);
        };
        if start_query.drawn_between {
            self.started_frames.clear();
        }
        let period = pace.refresh();
        let taken_before = steps_of(start_query.taken_before, pace.interval());
        if self.taken_before.abs_diff(taken_before) > steps_of(period / 2, pace.interval()) {
            // The last frames were late for another refresh than the next one is made for: no
            // step more of the lead helps those.
            self.started_frames.clear();
        }
        self.taken_before = taken_before;
        let counts = |at: &Instant| {
            now.saturating_duration_since(*at) <= COUNTED
                && at.saturating_duration_since(now) <= period
        };
        let told = start_query.refreshed.filter(counts);
        let left = start_query.left.filter(|_| presents < wait.presents);
        self.let_go = left.or(self.let_go);
        let (starts, plan) = match told.or(self.let_go.filter(counts)) {
            Some(known) => {
                let mut refreshes = Refreshes::around(now, known, period);
                if refreshes.near == Near::After
                    && (self.let_go).is_some_and(|at| at + period / 4 >= refreshes.last)
                {
                    // The word of this refresh came.
                    refreshes.near = Near::Neither;
                }
                let mut seen = left.map(|left| left + period * presents);
                if let Some(shown) = shown {
                    // Nothing more is to be heard of it.
                    refreshes.near = Near::Neither;
                    presents = refreshes.count_heard(shown);
                    seen = Some(shown.min(refreshes.after(presents)));
                }
                if let Some(seen) = seen.filter(|_| !start_query.drawn_between) {
                    self.last_seen_at(seen, period);
                }
                // The next frame of a window that rests was not asked for in time for the
                // refresh after the last.
                let last_seen = (self.last_due)
                    .is_none_or(|due| due + pace.interval() < refreshes.last + period / 2);
                if last_seen && (presents == 0 || start_query.drawn_between) {
                    self.plans_after_rest(refreshes, pace, presents, wait.rested_until, now)
                } else {
                    let ready = Ready {
                        wanted: start_query.wanted.unwrap_or(now),
                        freed: wait.freed,
                    };
                    self.plans(refreshes, pace, presents, ready, now)
                }
            }
            // It waits until the chain lets go of a present, which is a refresh, and no longer
            // than a frame in time takes for that.
            None if presents > 0 && self.before_refresh(self.lead.unwrap_or(0)) <= STEPS => {
                (wait.since + period * 5 / 2, NO_REFRESH)
            }
            None => (now, NO_REFRESH),
        };
        self.plan = room.then_some(plan);
        self.wait = Some(Wait {
            presents,
            room,
            told: told.is_some(),
            rested_until: plan.after_rest.then_some(starts),
            ..wait
        });
        room.then_some(starts)
    }

    /// By the presents in the chain the last frame is seen `at` that refresh, and is late where
    /// it was due sooner.
    fn last_seen_at(&mut self, at: Instant, period: Duration) {
        if self.last_due.is_none_or(|due| due + period / 2 >= at) {
            return;
        }
        self.last_due = Some(at);
        if let Some(last) = self.started_frames.last_mut() {
            last.due = at;
            last.missed += 1;
        }
    }

    /// When a frame of a window that drew none lately starts, over so many `presents` of
    /// the renderer's own: at once over none, since nothing newer is known to come, or in
    /// time for the refresh after them. One planned `before` holds, or presents that nobody
    /// takes would hold it back for good. The refresh it is seen at is a guess, by the last
    /// ones that started so: the renderer holds its ticks until then, so the lead, which
    /// weighs what a late frame costs, would have the animation stand for a refresh.
    fn plans_after_rest(
        &self,
        refreshes: Refreshes,
        pace: FramePace,
        presents: u32,
        before: Option<Instant>,
        now: Instant,
    ) -> (Instant, Plan) {
        let ahead = presents.saturating_sub(u32::from(refreshes.near == Near::After));
        // One that takes longer than a full lead is seen later, so nothing caps these.
        let lead = |steps| span(steps + self.taken_before, pace.interval());
        let window = self.lead.unwrap_or(STEPS);
        let takes = (self.rested).map_or(window, |steps| steps + self.unseen.steps);
        // The first refresh for which one that starts then and takes so many steps is done.
        let due = |starts: Instant, steps| {
            let done = starts + lead(steps);
            refreshes.first_from(done).max(refreshes.after(ahead + 1))
        };
        let starts = if ahead == 0 {
            now
        } else {
            // The last ones took less than a step more, and this one may take another, or
            // start a little late. What the compositor needs before a refresh is not in it,
            // and the window's lead, a refresh until that is known, allows for it.
            let careful = takes + 2;
            let steps = careful.max(window);
            let latest = due(now, careful).checked_sub(lead(steps)).unwrap_or(now);
            before.map_or(latest, |before| before.min(latest))
        };
        let plan = Plan {
            due: Some(due(starts.max(now), takes)),
            planned: Some(now),
            given: None,
            after_late: false,
            after_rest: true,
        };
        (starts, plan)
    }

    /// When the next frame starts, over a chain of so many `presents`, and what it starts
    /// with where that is `now`.
    fn plans(
        &mut self,
        refreshes: Refreshes,
        pace: FramePace,
        presents: u32,
        ready: Ready,
        now: Instant,
    ) -> (Instant, Plan) {
        let mut seen = presents;
        if let Some(last) = self.started_frames.last() {
            let due = refreshes.count_near(last.due);
            seen = match refreshes.near {
                _ if presents == due => due,
                Near::After if presents == due + 1 => due,
                Near::Before if presents + 1 == due => due,
                near if presents > due => {
                    let seen = presents - u32::from(near == Near::After);
                    self.last_seen_at(refreshes.after(seen), refreshes.period);
                    seen
                }
                _ => presents,
            };
        }
        // Where the first frame after a rest takes more than a refresh, one that no time is
        // known of starts as soon as it may.
        let unknown = if self.rested >= Some(STEPS) {
            FULL
        } else {
            STEPS
        };
        let mut next = seen + 1;
        let shown_for = pace.shown_for().get();
        if let Some(last) = self.last_due.filter(|_| shown_for > 1) {
            // One seen too soon moves none of those after it, unless each starts before its time,
            // as the steps of a live resize do.
            let follows = refreshes.count_near(last + pace.interval());
            next = next.max(follows.min(seen + 2 * shown_for - 1));
        }
        let due = refreshes.after(next);
        let steps = self.lead.unwrap_or(unknown);
        let lead = span(self.before_refresh(steps), pace.interval());
        let latest = due.checked_sub(lead).unwrap_or(now);
        // The wait for room is no part of the frame's time: no lead shortens it.
        let planned = latest.max(ready.since()).min(now);
        let given = if planned <= latest {
            Some(GivenLead {
                steps,
                longest: false,
            })
        } else {
            // Without what the system takes of it.
            let taken = span(self.taken_before, pace.interval());
            let there_was = due.saturating_duration_since(planned + taken);
            (ready.wanted <= latest).then(|| GivenLead {
                steps: steps_of(there_was, pace.interval()),
                longest: true,
            })
        };
        // Whatever makes one frame late may make the next ones so too. As many as fill the
        // chain start as soon as there is room, so that no more is lost than without a lead;
        // not those shown for several refreshes, which would be seen too soon.
        let each = shown_for == 1;
        let mut last = self.started_frames.iter().rev().take(CHAIN.get() as usize);
        let after_late = each && last.any(|started_frame| started_frame.missed > 0);
        let plan = Plan {
            due: Some(due),
            planned: Some(planned),
            given,
            after_late,
            after_rest: false,
        };
        let at_once = each && (after_late || steps == FULL);
        (if at_once { now } else { latest }, plan)
    }

    /// The refresh the frame that waits for its time is to be seen at, where one is known.
    #[cfg(any(lead_host, test))]
    pub(crate) fn due(&self) -> Option<Instant> {
        self.plan.and_then(|plan| plan.due)
    }

    /// Whether the next frame waits for a word of the chain: for room, or for the refresh
    /// that nothing else tells of.
    #[cfg(any(windows, test))]
    pub(crate) fn awaits_chain(&self) -> bool {
        self.wait.is_some_and(|wait| !(wait.room && wait.told))
    }

    /// Whether the next frame starts now rather than at its time, where the host's wait may
    /// end some milliseconds late: there is room for it, and the chain has no word to end
    /// that wait in time.
    #[cfg(any(windows, test))]
    pub(crate) fn starts_early(&self) -> bool {
        (self.wait).is_none_or(|wait| {
            let long = |lead| self.before_refresh(lead) > STEPS;
            wait.room && (wait.presents == 0 || self.lead.is_none_or(long))
        })
    }

    /// Weighs the lead anew, by what is known of the frames, at the pace they have.
    fn recompute_lead(&mut self) {
        let shown_for = (self.pace).map_or(1, |pace| pace.shown_for().get() as usize);
        let refresh = (shown_for > 1).then(|| STEPS / shown_for);
        self.lead = Some((self.needs.least(refresh) + self.unseen.steps).min(FULL));
    }

    /// How many steps before its refresh a frame starts that takes so many `steps`: the system
    /// takes it for the refresh a while before, and holds as many more meanwhile.
    fn before_refresh(&self, steps: usize) -> usize {
        steps + self.taken_before
    }

    /// The frame starts, in a window of that `pace`; as an `overrun`
    /// where the system said nothing for a whole grace. Answers what it starts with, where
    /// its time is to be measured.
    pub(crate) fn start_frame(&mut self, overrun: bool, pace: Option<FramePace>) -> Option<Start> {
        self.wait = None;
        let plan = self.plan.take();
        let differ = |old: Duration, new: Duration| old.abs_diff(new) > old / 16;
        if let (Some(old), Some(new)) = (self.counted_in, pace)
            && (differ(old.interval(), new.interval()) || differ(old.refresh(), new.refresh()))
        {
            // Another display: the frames are as long, and its refresh is not.
            (self.needs, self.unseen) = Default::default();
            (self.lead, self.rested) = (None, None);
            self.ahead = 0;
            self.started_frames.clear();
        }
        self.counted_in = pace.or(self.counted_in);
        self.pace = pace;
        let Some(plan) = plan.filter(|_| !overrun) else {
            // The chain holds a present now that is due at no refresh known.
            self.started_frames.clear();
            self.last_due = None;
            return None;
        };
        let Plan {
            due,
            planned,
            given,
            after_late,
            after_rest,
        } = plan;
        self.tickets = self.tickets.wrapping_add(1);
        let ticket = Ticket {
            number: self.tickets,
            after_rest,
        };
        self.last_due = due;
        if let Some(last) = self.started_frames.last().copied() {
            self.settle_frame(last);
        }
        if let Some(due) = due {
            if self.started_frames.len() == UNTOLD {
                self.started_frames.remove(0);
            }
            self.started_frames.push(StartedFrame {
                ticket,
                due,
                given,
                after_late,
                missed: 0,
                took: None,
            });
        } else {
            self.started_frames.clear();
        }
        if after_rest || due.is_none() {
            self.ahead = 0;
        }
        let follows =
            (due.zip(pace)).and_then(|(due, pace)| self.follows(due, planned.unwrap_or(due), pace));
        Some(Start {
            ticket,
            due,
            planned,
            follows,
        })
    }

    /// The refresh that a frame follows which is `due` at one and `starts` before it.
    fn follows(&mut self, due: Instant, starts: Instant, pace: FramePace) -> Option<Instant> {
        let lead = due.saturating_duration_since(starts).as_nanos();
        let refreshes = lead.div_ceil(pace.refresh().as_nanos().max(1));
        let refreshes = u32::try_from(refreshes).unwrap_or(u32::MAX);
        let taken = (self.taken_before * pace.shown_for().get() as usize).div_ceil(STEPS);
        let most = pace.shown_for().get() * CHAIN.get() + u32::try_from(taken).unwrap_or(0);
        self.ahead = self.ahead.max(refreshes).clamp(1, most);
        due.checked_sub(pace.refresh().checked_mul(self.ahead)?)
    }

    /// The frame of `ticket` was done `needed` after the moment it was to start.
    pub(crate) fn took(&mut self, ticket: Ticket, needed: Duration) {
        let Some(pace) = self.pace else {
            return;
        };
        let steps = steps_of(needed, pace.interval());
        if ticket.after_rest {
            let before = self.rested.map_or(0, |steps| steps.saturating_sub(1));
            self.rested = Some(steps.max(before));
            return;
        }
        let started =
            (self.started_frames.iter()).position(|started_frame| started_frame.ticket == ticket);
        // One that started at once waited for the late one on the GPU: a time of that one's.
        if !started.is_some_and(|at| self.started_frames[at].after_late) {
            self.needs.took(steps);
        }
        self.recompute_lead();
        let newest = self.tickets;
        if let Some(started) = started {
            let started_frame = &mut self.started_frames[started];
            started_frame.took = Some(steps);
            let started_frame = *started_frame;
            if ticket.number != newest {
                self.settle_frame(started_frame);
            }
        }
    }

    /// How long the frame `started_frame` took is told, and whether it was late: that is known once
    /// the next one starts.
    fn settle_frame(&mut self, started_frame: StartedFrame) {
        let Some(steps) = started_frame.took else {
            return;
        };
        if started_frame.missed == 0 {
            // One that started at once says nothing of its lead.
            if !started_frame.after_late {
                self.unseen.on_timely_frame();
            }
        } else if let Some(given) = (started_frame.given).filter(|given| steps < given.steps)
            && (given.longest || Some(given.steps) >= self.lead)
        {
            // One that started before the last steps were added tells nothing of those.
            self.unseen.on_late_frame();
        }
        self.recompute_lead();
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;

    use flui_foundation::{
        FrameEpoch, FrameStamp, GpuFrameTime, PresentationAddress, PresentationId,
        SurfaceGeneration, UiRuntimeId,
    };

    use super::super::frame_times::FrameTimes;
    use super::*;

    const MS: u64 = 1000;

    /// The pace of a window with a new frame at each `refresh`.
    #[expect(clippy::unnecessary_wraps, reason = "what a frame starts with")]
    fn every(refresh: Duration) -> Option<FramePace> {
        Some(FramePace::of(refresh, false))
    }

    /// What a frame takes, in microseconds: on the window's thread, which presents it, and
    /// then on the GPU.
    #[derive(Clone, Copy)]
    struct Work {
        built: u64,
        drawn: u64,
    }

    /// Numbers that look random, the same in each run.
    struct Noise(u64);

    impl Noise {
        fn below(&mut self, limit: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) % limit.max(1)
        }

        /// `typical`, up to a tenth more or less, and up to three tenths more now and then.
        fn around(&mut self, typical: u64) -> u64 {
            let most = if self.below(20) == 0 { 40 } else { 20 };
            typical * (90 + self.below(most)) / 100
        }
    }

    /// The display, and what is known of it.
    #[derive(Clone, Copy, Debug)]
    struct Setting {
        refresh: u64,
        /// How far off the display's own word of a refresh is, which it says of those that
        /// took a present; `None` where the chain's is the only one.
        told: Option<i64>,
        /// That word comes with each present taken, as on X11; or with the next present, as
        /// DXGI's statistics do, and a thread that was busy as the chain let go of one does
        /// not know when.
        tells_each: bool,
        /// The device tells how long it took for a frame, two frames later.
        timed: bool,
        /// How late the host's waits end, at most.
        wakes: u64,
        /// How late the word of the chain comes, at most.
        heard: u64,
        /// The window draws for events that come so often, or one frame after another.
        events: Option<u64>,
        /// The thread is busy with something else once in so many frames, while the next one
        /// waits, for so long.
        stalls: Option<(usize, u64)>,
        /// The compositor takes what a refresh shows so long before it.
        takes: u64,
        /// It takes what one in so many shows so much sooner still.
        sooner: Option<(u64, u64)>,
        /// How many presents the chain holds.
        depth: usize,
        /// A compositor takes the window's presents, so long before each refresh. It has room
        /// for the next one then, and tells when each is seen.
        compositor: Option<u64>,
        /// The window starts its frames as late as they allow, or as soon as there is room.
        leads: bool,
        /// The machine saves energy.
        saves: bool,
    }

    const SETTING: Setting = Setting {
        refresh: 10 * MS,
        told: Some(0),
        tells_each: false,
        timed: true,
        wakes: 100,
        heard: 100,
        events: None,
        stalls: None,
        takes: 0,
        sooner: None,
        depth: 2,
        compositor: None,
        leads: true,
        saves: false,
    };

    impl Setting {
        /// When the word comes that the compositor took the present seen at a refresh.
        fn called(self, seen: u64) -> Option<u64> {
            Some(seen * self.refresh - self.compositor? + heard(self, seen + 1))
        }

        fn pace(self) -> FramePace {
            let refresh = Duration::from_micros(self.refresh);
            FramePace::of(refresh, self.saves)
        }

        /// How long before the refresh that word came for one seen `last`, in microseconds, and
        /// nothing where none was.
        fn taken_before(self, last: Option<u64>) -> u64 {
            let called = last.and_then(|seen| Some(seen * self.refresh - self.called(seen)?));
            called.unwrap_or(0)
        }
    }

    /// How long after the refresh `number` began the word comes that a present left the
    /// chain.
    fn heard(setting: Setting, number: u64) -> u64 {
        100 + Noise(number * 7919 + 1).below(setting.heard)
    }

    /// One window: its chain, and a queue of its own on the GPU.
    #[derive(Default)]
    struct Window {
        lead: FrameLead,
        times: FrameTimes,
        /// The refresh each frame was seen at, by its number.
        seen: Vec<u64>,
        gpu_free: u64,
        untold: VecDeque<GpuFrameTime>,
        /// When the last frame began.
        began: u64,
        /// The last refresh that took a present, as the statistics told at the last one made.
        counted: Option<u64>,
        /// When the word comes that the thread sleeps for.
        sleeps_for: Option<u64>,
        /// The thread was busy while this frame waited.
        stalled: Option<usize>,
        /// How old the newest event a frame shows was as it was seen, over all frames.
        age: u64,
        /// How long before it was seen the last frame's animations were, and how many frames
        /// had another such time than the one before.
        behind: Option<u64>,
        uneven: u64,
    }

    /// How a window did, from the 200th refresh on.
    #[derive(Debug)]
    struct Run {
        /// Of 1000 refreshes, so many showed no new frame.
        lost: u64,
        /// How long after the newest event a frame could show it was seen, in hundredths of
        /// a refresh.
        age: u64,
        /// The frames counted, and the sum of their ages.
        shown: (u64, u64),
        /// Of 1000 frames, so many moved their animations on by more or less than the display
        /// did.
        uneven: u64,
        /// Of 1000 frames, so many were shown for another number of refreshes than they were to
        /// be.
        unpaced: u64,
    }

    fn frame(epoch: usize) -> FrameStamp {
        FrameStamp::new(
            PresentationAddress {
                ui_runtime_id: UiRuntimeId::new(1),
                presentation_id: PresentationId::new(1),
            },
            FrameEpoch::from_raw(epoch as u64),
            SurfaceGeneration::ZERO.next(),
        )
    }

    impl Window {
        /// Draws its next frame at `now`, on a thread that is free then, if it may. Answers
        /// when the thread is free again, or `Err` with when the window asks next.
        fn draws(
            &mut self,
            setting: Setting,
            works: &dyn Fn(usize) -> Work,
            noise: &mut Noise,
            now: u64,
            origin: Instant,
        ) -> Result<u64, u64> {
            let Setting { refresh, .. } = setting;
            let at = |micros| origin + Duration::from_micros(micros);
            let mut newest = now;
            if let Some(every) = setting.events {
                let next = (self.began / every + 1) * every;
                if next > now {
                    return Err(next);
                }
                newest = now / every * every;
            }
            let last = now / refresh;
            let came = now % refresh >= heard(setting, last);
            let known = if came { last } else { last.saturating_sub(1) };
            let presents = self
                .seen
                .iter()
                .rev()
                .take_while(|seen| **seen > known)
                .count();
            let called = self.seen.last().and_then(|seen| setting.called(*seen));
            let room = called.map_or(presents < setting.depth, |called| now >= called);
            let taken = self.seen.iter().rev().find(|seen| **seen <= known).copied();
            let told = |taken: Option<u64>| {
                let (taken, off) = (taken?, setting.told?);
                Some(at((taken * refresh).saturating_add_signed(off)))
            };
            let slept = self.sleeps_for.take() == Some(now);
            let starts = if setting.leads {
                for (ticket, needed) in self.times.take() {
                    self.lead.took(ticket, needed);
                }
                let (refreshed, left) = if setting.tells_each {
                    (told(taken), told(taken))
                } else {
                    (told(self.counted), slept.then_some(at(now)))
                };
                let start_query = StartQuery {
                    chain: match (called, taken.or(self.counted)) {
                        (Some(called), Some(_)) if room => ChainState::Shows {
                            seen: at(if presents == 0 {
                                taken.unwrap() * refresh
                            } else {
                                called + setting.taken_before(taken)
                            }),
                        },
                        _ => ChainState::Holds {
                            presents: u32::try_from(presents).unwrap(),
                            room,
                        },
                    },
                    refreshed,
                    left,
                    taken_before: Duration::from_micros(setting.taken_before(taken)),
                    wanted: Some(at(if setting.events.is_some() {
                        newest
                    } else {
                        self.began
                    })),
                    drawn_between: false,
                };
                self.lead.asked(start_query, at(now))
            } else {
                room.then_some(at(now))
            };
            if starts.is_none_or(|starts| starts > at(now)) {
                if let Some((every, long)) = setting.stalls
                    && self.seen.len() % every == every / 2
                    && self.stalled != Some(self.seen.len())
                {
                    self.stalled = Some(self.seen.len());
                    return Err(now + long);
                }
                // The host looks at the chain's word where the wait needs it, and sleeps on
                // where none comes.
                let word = (self.seen.iter().rev())
                    .take_while(|seen| **seen > known)
                    .last()
                    .filter(|_| !setting.leads || self.lead.awaits_chain())
                    .map(|seen| seen * refresh + heard(setting, *seen))
                    .into_iter()
                    .chain(called.filter(|called| *called > now))
                    .min();
                let timer = starts.map(|starts| {
                    let wait = (starts - at(now)).as_micros();
                    now + u64::try_from(wait).unwrap() + 1 + noise.below(setting.wakes)
                });
                self.sleeps_for = word.filter(|word| timer.is_none_or(|timer| *word < timer));
                return Err(self.sleeps_for.or(timer).expect("the wait ends"));
            }
            let (epoch, work) = (self.seen.len(), works(self.seen.len()));
            let start = (self.lead).start_frame(false, Some(setting.pace()));
            self.times.on_frame_started(start);
            self.began = now;
            self.counted = taken;
            let presented = now + work.built;
            self.times.on_present(frame(epoch), at(presented));
            self.gpu_free = presented.max(self.gpu_free) + work.drawn;
            let before = self.seen.last().copied().unwrap_or(0);
            let taken = self.gpu_free + setting.compositor.unwrap_or(0) + setting.takes;
            let mut seen = taken.div_ceil(refresh).max(before + 1);
            if let Some((every, long)) = setting.sooner {
                let one_of_them = Noise(seen * 7919 + 3).below(every) == 0;
                seen += u64::from(one_of_them && taken + long > seen * refresh);
            }
            self.seen.push(seen);
            if seen >= 200 {
                self.age += seen * refresh - newest;
                let follows = (start.and_then(|start| start.follows)).unwrap_or(at(now));
                let behind = (at(seen * refresh) - follows).as_micros();
                let behind = u64::try_from(behind).unwrap();
                let before = self.behind.replace(behind);
                self.uneven +=
                    u64::from(before.is_some_and(|before| before.abs_diff(behind) > refresh / 50));
            }
            if setting.timed {
                let took = Duration::from_micros(work.drawn);
                let epoch = FrameEpoch::from_raw(epoch as u64);
                self.untold.push_back(GpuFrameTime::new(epoch, took));
                if self.untold.len() > 2 {
                    let time = self.untold.pop_front().unwrap();
                    self.times.gpu(time);
                }
            }
            Ok(presented)
        }
    }

    /// Windows on one thread for `refreshes`, each with frames of its own `works`.
    fn windows<const N: usize>(
        setting: Setting,
        works: [&dyn Fn(usize) -> Work; N],
        refreshes: u64,
    ) -> [Run; N] {
        let origin = Instant::now();
        let mut noise = Noise(77);
        let mut windows: [Window; N] = std::array::from_fn(|_| Window::default());
        let mut now = 0;
        while now < refreshes * setting.refresh {
            let mut next = None;
            let mut drew = false;
            for (window, works) in windows.iter_mut().zip(works) {
                match window.draws(setting, works, &mut noise, now, origin) {
                    Ok(free) => (now, drew) = (free, true),
                    Err(asks) => next = Some(next.map_or(asks, |next: u64| next.min(asks))),
                }
            }
            if !drew {
                now = next.unwrap().max(now + 1);
            }
        }
        windows.map(|window| {
            let counted = |seen: &&u64| (200..refreshes).contains(*seen);
            let frames = window.seen.iter().filter(counted).count() as u64;
            let shown_for = u64::from(setting.pace().shown_for().get());
            let unpaced = (window.seen.windows(2))
                .filter(|pair| counted(&&pair[0]) && pair[1] - pair[0] != shown_for)
                .count();
            Run {
                unpaced: unpaced as u64 * 1000 / frames,
                lost: (refreshes - 200 - frames) * 1000 / (refreshes - 200),
                age: window.age * 100 / setting.refresh / frames,
                shown: (frames, window.age * 100 / setting.refresh),
                uneven: window.uneven * 1000 / frames,
            }
        })
    }

    fn window(setting: Setting, works: &dyn Fn(usize) -> Work, refreshes: u64) -> Run {
        let [run] = windows(setting, [works], refreshes);
        run
    }

    /// Frames of about these times, in microseconds: a tenth more or less, and now and then
    /// three tenths more.
    fn about(built: u64, drawn: u64) -> impl Fn(usize) -> Work {
        move |frame| {
            let mut noise = Noise(0x9E37_79B9 + frame as u64 * 7919);
            // The first ones lie close together.
            let _ = (noise.below(2), noise.below(2));
            Work {
                built: noise.around(built),
                drawn: noise.around(drawn),
            }
        }
    }

    /// [`about`], and one in `every` of them `long` microseconds on the window's thread.
    fn one_in(every: usize, long: u64) -> impl Fn(usize) -> Work {
        move |frame| {
            let work = about(1800, 1200)(frame);
            let built = if frame % every == every / 2 {
                long
            } else {
                work.built
            };
            Work { built, ..work }
        }
    }

    /// Frames show what is about as old as the longest of them take, in place of two
    /// refreshes, and as many refreshes show a new one as over a full chain. Those that take
    /// longer than two start as soon as they may, as over a full one.
    /// Red-check: start each frame a refresh before it is due, and the light ones show input
    /// of twice the age they need to, and the heavy ones miss every second refresh.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let lead = span(self.before_refresh(steps), pace.interval());
    /// +        let lead = pace.interval();
    /// ```
    #[test]
    fn a_frame_starts_as_late_as_it_may() {
        for refresh in [4167, 6944, 10 * MS, 16_667, 33_333] {
            for [built, drawn] in [[1800, 1200], [5000, 3800], [3000, 9000], [6000, 6000]] {
                let setting = Setting { refresh, ..SETTING };
                let run = |leads| window(Setting { leads, ..setting }, &about(built, drawn), 1500);
                let [full, lead] = [run(false), run(true)];
                let named = format!("{built} and {drawn} us at {refresh}: {lead:?}, not {full:?}");
                assert!(lead.lost <= full.lost + 1, "{named}");
                let longest = (built + drawn) * 130 / refresh;
                assert!(lead.age <= full.age + 1, "{named}");
                assert!(longest > 200 || lead.age <= longest + 30, "{named}");
            }
        }
    }

    /// On a machine that saves energy each frame is shown for as many refreshes as the one
    /// before, however long it takes and whoever tells of the refreshes, is no older than it has
    /// to be, and moves what is animated on by that many. A long one now and then costs its own,
    /// and so does a short one.
    /// Red-check: start each frame for the refresh after the last, and the pace is the
    /// display's.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            next = next.max(follows.min(seen + 2 * shown_for - 1));
    /// ```
    /// Or weigh no frame that is done a refresh too early, and those beside a long one are
    /// seen then.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        self.lead = Some((self.needs.least(refresh) + self.unseen.steps).min(FULL));
    /// +        let _ = refresh;
    /// +        self.lead = Some((self.needs.least(None) + self.unseen.steps).min(FULL));
    /// ```
    /// Or count the presents a compositor took in place of the refreshes until the last one is
    /// seen, and the pace is off beside a compositor.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -                    presents = refreshes.count_heard(shown);
    /// ```
    #[test]
    fn a_frame_is_shown_for_as_many_refreshes_as_the_last() {
        for refresh in [16_667, 8333, 6944, 5556, 4167] {
            for (compositor, tells_each) in [(None, false), (None, true), (Some(2000), true)] {
                let setting = Setting {
                    refresh,
                    compositor,
                    tells_each,
                    saves: true,
                    ..SETTING
                };
                let light = &about(1800, 1200);
                let long_ones = &one_in(100, 14_000);
                let short_ones = &|frame: usize| match frame % 100 {
                    50 => about(600, 400)(frame),
                    _ => about(5000, 4400)(frame),
                };
                let works: [(&dyn Fn(usize) -> Work, u64); 5] = [
                    (light, 0),
                    (&about(5000, 3800), 0),
                    (&about(3000, 9000), 15),
                    (long_ones, 20),
                    (short_ones, 20),
                ];
                for (number, (works, unpaced)) in works.into_iter().enumerate() {
                    let run = window(setting, works, 3000);
                    let named = format!("frames {number} at {setting:?}: {run:?}");
                    let even = run.unpaced <= unpaced && run.uneven <= 2 * unpaced + 1;
                    assert!(even, "{named}");
                    let taken = compositor.unwrap_or(0) + 5000;
                    assert!(
                        number > 0 || run.age <= taken * 100 / refresh + 10,
                        "{named}"
                    );
                }
            }
        }
    }

    /// A device that tells no time leaves frames without the word that they are done too soon.
    /// Those that take seven eighths of the interval or less keep the pace all the same: at most
    /// one in six of them is off it.
    /// Red-check: count the next frame's refresh from where the last was seen, and frames of
    /// half an interval are shown for a refresh less, half of the time.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            next = next.max(follows.min(seen + 2 * shown_for - 1));
    /// ```
    #[test]
    fn frames_keep_their_pace_on_a_device_that_tells_no_time() {
        for refresh in [8333, 6944, 5556, 4167] {
            for compositor in [None, Some(2000)] {
                let setting = Setting {
                    refresh,
                    compositor,
                    tells_each: true,
                    timed: false,
                    saves: true,
                    ..SETTING
                };
                let shown_for = u64::from(setting.pace().shown_for().get());
                for (built, drawn) in [(1800, 1200), (5000, 3800), (3000, 9000)] {
                    let run = window(setting, &about(built, drawn), 3000);
                    let named = format!("{built} and {drawn} us at {setting:?}: {run:?}");
                    let every = 1000 - 1000 / shown_for;
                    assert!(run.lost.abs_diff(every) <= 5, "{named}");
                    assert!(run.unpaced <= 160, "{named}");
                }
            }
        }
    }

    /// A step of a live resize starts its frame at once and ends with it on the screen: there is
    /// one at each refresh, and the first frame after them is for a refresh less than two
    /// intervals later, however many there were.
    /// Red-check: have each frame follow the last by the interval whenever that was seen, and
    /// the window stands still for as long as it was resized.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            next = next.max(follows.min(seen + 2 * shown_for - 1));
    /// +            next = next.max(follows);
    /// ```
    #[test]
    fn frames_that_start_early_book_no_refreshes_ahead() {
        for refresh in [6944, 4167] {
            let refresh = Duration::from_micros(refresh);
            let pace = FramePace::of(refresh, true);
            let (mut lead, first) = (FrameLead::default(), Instant::now());
            let mut starts = |step, starts_it: bool| {
                let refreshed = first + refresh * step;
                let now = refreshed + refresh / 16;
                let starts = asks(&mut lead, 0, Some(refreshed), Some(now), now);
                let due = lead.due().map(|due| due - refreshed);
                if starts_it && let Some(start) = lead.start_frame(false, Some(pace)) {
                    lead.took(start.ticket, refresh / 4);
                }
                (due, starts.unwrap().saturating_duration_since(now))
            };
            for step in 0..500 {
                starts(step, true);
            }
            let (due, waits) = starts(500, false);
            let ends = due.map(|due| due + refresh);
            assert_eq!(ends, Some(pace.interval() * 2), "at {pace:?}");
            assert!(waits > pace.interval() / 2, "{waits:?}");
        }
    }

    /// Each frame moves what is animated on by as much as the display does, also where its
    /// start comes up to a millisecond late, waits for another window's frame, or lies around
    /// the edge of a refresh.
    /// Red-check: give the animations the time their frame starts at, and two thirds of the
    /// frames move on by another.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let follows =
    /// -            (due.zip(pace)).and_then(|(due, pace)| self.follows(due, planned.unwrap_or(due), pace));
    /// +        let follows = planned;
    /// ```
    #[test]
    fn animations_move_on_as_the_display_does() {
        for tells_each in [true, false] {
            let setting = Setting {
                wakes: MS,
                tells_each,
                ..SETTING
            };
            for (built, drawn) in [(1800, 1200), (4500, 2000), (5900, 2000), (3000, 9000)] {
                let run = window(setting, &about(built, drawn), 1000);
                let named = format!("{built} and {drawn} us: {run:?}");
                assert!(run.lost <= 1 && run.uneven <= 2 * run.lost, "{named}");
            }
            let runs = windows(setting, [&about(3000, 2000), &about(1800, 1200)], 1000);
            for run in runs {
                let even = run.lost <= 1 && run.uneven <= 2 * run.lost;
                assert!(even, "two windows: {run:?}");
            }
        }
    }

    /// Animations follow a refresh that is past as their frame starts: once a frame had to start
    /// more than one before its own, two before each until the window rests, or they would stand
    /// still for a refresh whenever the lead crosses one.
    /// Red-check: count them for each frame by itself.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        self.ahead = self.ahead.max(refreshes).clamp(1, most);
    /// +        self.ahead = refreshes.clamp(1, most);
    /// ```
    /// Or since the last rest that ended at a known refresh.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        if after_rest || due.is_none() {
    /// +        if after_rest {
    /// ```
    /// Or in the intervals of a machine that saves energy.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let refreshes = lead.div_ceil(pace.refresh().as_nanos().max(1));
    /// +        let refreshes = lead.div_ceil(pace.interval().as_nanos().max(1));
    /// ```
    #[test]
    fn animations_keep_their_distance_until_a_rest() {
        let mut lead = FrameLead::default();
        let now = Instant::now() + Duration::from_secs(1);
        for nanos in [4_166_667, 6_944_444, 16_666_667, 33_333_334] {
            let period = Duration::from_nanos(nanos);
            let mut lead = FrameLead::default();
            for whole in [1, 2] {
                let starts = now.checked_sub(span(whole * STEPS, period)).unwrap();
                let follows = lead.follows(now, starts, FramePace::of(period, false));
                assert_eq!(
                    follows,
                    now.checked_sub(period * whole as u32),
                    "{period:?}"
                );
            }
        }
        for (steps, refreshes) in [(8, 1), (40, 2), (8, 2), (80, 2)] {
            let starts = now.checked_sub(span(steps, REFRESH)).unwrap();
            let follows = lead.follows(now, starts, FramePace::of(REFRESH, false));
            assert_eq!(follows, now.checked_sub(REFRESH * refreshes), "{steps}");
        }
        // Frames that are shown for three refreshes start up to six before their own.
        let pace = FramePace::of(REFRESH / 2, true);
        lead.ahead = 0;
        for (steps, refreshes) in [(8, 1), (40, 4), (8, 4), (80, 6)] {
            let starts = now.checked_sub(span(steps, pace.interval())).unwrap();
            let follows = lead.follows(now, starts, pace);
            let expected = now.checked_sub(pace.refresh() * refreshes);
            assert_eq!(follows, expected, "{steps} of each three");
        }

        let start = |lead: &mut FrameLead, told, now| {
            asks(lead, 0, Some(told), Some(now), now);
            (lead.start_frame(false, every(REFRESH))).expect("the chain is known")
        };
        let distance = |start: Start| Some(start.due? - start.follows?);
        // A rest so long that no refresh is known at its end is one too.
        for (rest, after) in [(9, Some(REFRESH)), (100, None)] {
            let (mut lead, refresh) = learned(Duration::from_millis(3));
            lead.ahead = 2;
            assert_eq!(
                distance(start(&mut lead, refresh, refresh)),
                Some(REFRESH * 2)
            );
            let again = refresh + REFRESH * rest;
            assert_eq!(distance(start(&mut lead, refresh, again)), after);
            assert_eq!(lead.ahead, u32::from(after.is_some()));
        }
    }

    /// A frame drawn for each step of a pointer shows a place of it that is less than a
    /// refresh old, whether or not the pointer moves at the pace of the display.
    /// Red-check: start the frame at the event that asked for it, and the place is as old as
    /// the refresh is long, and the frame's own time more.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        (if at_once { now } else { latest }, plan)
    /// +        (if at_once { now } else { ready.wanted }, plan)
    /// ```
    #[test]
    fn a_frame_shows_a_pointers_newest_place() {
        for (every, most) in [
            (MS, 55),
            (4 * MS, 75),
            (8 * MS, 95),
            (12 * MS, 85),
            (40 * MS, 105),
        ] {
            let run = |leads| {
                let setting = Setting {
                    events: Some(every),
                    leads,
                    ..SETTING
                };
                window(setting, &about(1800, 1200), 1500)
            };
            let [full, lead] = [run(false), run(true)];
            let named = format!("a step every {every} us: {lead:?}, not {full:?}");
            assert_eq!(lead.lost, full.lost, "{named}");
            assert!(lead.age <= most.min(full.age), "{named}");
        }
    }

    /// The display's word of a refresh may be off or missing, the word of the chain come
    /// late, the timer that ends a wait too, and the device tell no time: a few refreshes in
    /// a thousand are lost while the window finds out, and frames stay as late. A chain that
    /// holds one present says of a late frame only as it is seen, a refresh after it was due.
    /// Red-check: learn nothing of the frames that were late though their time fitted, and
    /// the frames of a device without a clock miss their refreshes for good.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            self.unseen.on_late_frame();
    /// ```
    /// Or count the wait for room as the frame's time, which no lead shortens.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let planned = latest.max(ready.since()).min(now);
    /// +        let planned = latest.max(ready.wanted).min(now);
    /// ```
    #[test]
    fn what_is_not_known_well_costs_few_refreshes() {
        let told = [
            Some(0),
            Some(-1500),
            Some(-500),
            Some(500),
            Some(1500),
            None,
        ];
        let works = [
            (2, [1800, 1200], 65),
            (2, [3000, 9000], 185),
            (1, [1800, 1200], 65),
        ];
        for told in told {
            for heard in [100, 1000] {
                for (wakes, timed) in [(100, true), (1000, true), (100, false)] {
                    for (depth, [built, drawn], most) in works {
                        let setting = Setting {
                            told,
                            timed,
                            wakes,
                            heard,
                            depth,
                            ..SETTING
                        };
                        let run = window(setting, &about(built, drawn), 1500);
                        let named = format!(
                            "{built} and {drawn} us in a chain of {depth}, refreshes told \
                             {told:?} us off, the chain's {heard} us late, a timer {wakes} us, \
                             timed {timed}: {run:?}"
                        );
                        assert!(run.lost <= 9 && run.age <= most, "{named}");
                    }
                }
            }
        }
    }

    /// A compositor takes what a refresh shows some time before it, a millisecond or nearly a
    /// whole refresh, and nothing tells the time but its own word as it did. Frames start as
    /// late for that moment, and as few refreshes are lost as where each starts at that word.
    /// Red-check: leave the compositor's time out of the lead, and the frames of a device
    /// without a clock miss up to a third of their refreshes.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        steps + self.taken_before
    /// +        steps
    /// ```
    #[test]
    fn a_frame_starts_as_late_as_a_compositor_takes_it() {
        for (refresh, works) in [
            (6944, &[[1800, 1200]][..]),
            (16_667, &[[1800, 1200], [5000, 3800], [3000, 9000]]),
        ] {
            for before in [500, 2000, refresh / 2, refresh - 500] {
                for (&[built, drawn], timed) in
                    works.iter().flat_map(|work| [(work, true), (work, false)])
                {
                    let setting = Setting {
                        refresh,
                        timed,
                        tells_each: true,
                        compositor: Some(before),
                        ..SETTING
                    };
                    let run =
                        |leads| window(Setting { leads, ..setting }, &about(built, drawn), 2000);
                    let [full, lead] = [run(false), run(true)];
                    let named = format!(
                        "{built} and {drawn} us at {refresh}, taken {before} before, timed {timed}: \
                         {lead:?}, not {full:?}"
                    );
                    assert!(lead.lost <= full.lost + 5, "{named}");
                    let longest = ((built + drawn) * 130 + before * 100) / refresh;
                    assert!(lead.age <= (longest + 25).min(full.age), "{named}");
                }
            }
        }
    }

    /// A compositor that needs what it shows sooner than others do, always or now and then,
    /// gets it so: the refreshes lost are those until that is found. One that misses a refresh
    /// of its own now and then, whatever it has for it, hides no need that is there beside it,
    /// and makes frames little older where it does so less often than once in fifty.
    /// Red-check: keep each step that a late frame added, and frames get as old as over a full
    /// chain without a refresh saved.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        if self.since >= self.wait && self.steps > 0 {
    /// +        if false {
    /// ```
    /// Or take all numbers of steps for alike, and no need is met.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        self.late as f32 <= expected + deviation + 0.5
    /// +        true
    /// ```
    /// Or take no two for alike, and frames get old where nothing helps.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        self.late as f32 <= expected + deviation + 0.5
    /// +        false
    /// ```
    #[test]
    fn a_longer_lead_has_to_help() {
        // How much sooner the compositor needs each frame, in hundredths of a refresh; one in
        // how many still sooner, and by how much; at most how many refreshes of a thousand are
        // lost more than over a full chain, and how old the frames are.
        let rows = [
            (10, 1, 0, 1, 52),
            (50, 1, 0, 2, 90),
            (0, 3, 50, 2, 90),
            (0, 50, 30, 2, 72),
            (0, 50, 80, 3, 120),
            (0, 5, 300, 1, 178),
            (0, 20, 300, 1, 103),
            (0, 50, 300, 1, 61),
            (0, 140, 300, 1, 55),
            (0, 400, 300, 1, 63),
            (10, 20, 300, 1, 103),
            (10, 50, 300, 3, 63),
            (10, 140, 300, 3, 57),
            (30, 20, 300, 2, 162),
            (30, 50, 300, 1, 150),
            (30, 140, 300, 5, 77),
            (60, 20, 300, 1, 200),
            (60, 140, 300, 2, 148),
        ];
        for (takes, every, sooner, lost, age) in rows {
            let hundredths = |part: u64| part * SETTING.refresh / 100;
            let run = |leads| {
                let setting = Setting {
                    takes: hundredths(takes),
                    sooner: Some((every, hundredths(sooner))),
                    leads,
                    ..SETTING
                };
                window(setting, &about(1800, 1200), 5000)
            };
            let [full, lead] = [run(false), run(true)];
            let named = format!("by {takes}, one in {every} by {sooner} more: {lead:?}");
            assert!(
                lead.lost <= full.lost + lost && lead.age <= age,
                "{named}, not {full:?}"
            );
        }
        // Frames of events are asked for too late now and then, and those tell nothing.
        let setting = Setting {
            events: Some(11 * MS),
            takes: 3 * MS,
            ..SETTING
        };
        let run = |leads| window(Setting { leads, ..setting }, &about(1800, 1200), 5000);
        let [full, lead] = [run(false), run(true)];
        assert!(lead.lost <= full.lost + 2, "{lead:?}, not {full:?}");
    }

    /// Frames of a chain that a compositor takes from later than the clocks tell are seen as
    /// often as over a full chain, but for what it takes to find out, whatever they need: one
    /// refresh more than their time, or more than any lead gives. So they are over a chain of
    /// one, where a frame that waits for its time after the one before it was seen takes a
    /// refresh more.
    /// Red-check: start the frame after a late one at its time, and a chain of one loses six
    /// refreshes of ten in place of five.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let at_once = each && (after_late || steps == FULL);
    /// +        let at_once = each && steps == FULL;
    /// ```
    #[test]
    fn a_need_no_lead_meets_costs_what_a_full_chain_does() {
        let light = [1800, 1200];
        for (takes, [built, drawn], timed) in [
            (12_000, light, true),
            (12_000, light, false),
            (18_000, light, true),
            (16_000, light, false),
            (6_500, [3000, 9000], false),
            (8_000, [3000, 9000], true),
        ] {
            for depth in [2, 1] {
                let run = |leads| {
                    let setting = Setting {
                        timed,
                        takes,
                        depth,
                        leads,
                        ..SETTING
                    };
                    window(setting, &about(built, drawn), 12_000)
                };
                let [full, lead] = [run(false), run(true)];
                assert!(
                    lead.lost <= full.lost + 16 && lead.age <= full.age + 1,
                    "{takes} over a chain of {depth}, timed {timed}: {lead:?}, not {full:?}"
                );
            }
        }
    }

    /// Frames that need a full chain start as soon as it has room, also where that is a little
    /// before the refresh as the clock counts it: they lose no more than without a lead.
    /// Red-check: start them two whole refreshes before the one they are for, and those of 8 ms
    /// lose 330 refreshes of 1000 in place of 193.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let at_once = each && (after_late || steps == FULL);
    /// +        let at_once = each && after_late;
    /// ```
    #[test]
    fn a_full_lead_waits_for_room_alone() {
        for (built, drawn) in [(6000, 6000), (2000, 5000), (4000, 4000)] {
            let run = |leads| {
                let setting = Setting {
                    refresh: 4167,
                    told: Some(900),
                    tells_each: true,
                    leads,
                    ..SETTING
                };
                window(setting, &about(built, drawn), 4000)
            };
            let [full, lead] = [run(false), run(true)];
            assert!(lead.lost <= full.lost + 3, "{lead:?}, not {full:?}");
        }
    }

    /// The steps tried next are those of the longest lead at the last, wherever the others lie.
    #[test]
    fn the_longest_lead_is_tried_at_the_last() {
        let mut unseen = Unseen::default();
        let mut tried = Vec::new();
        for steps in [0, 1, 40, 60, FULL] {
            unseen.tallies[steps].frames = 1;
            tried.push(unseen.next());
        }
        assert_eq!(tried, [Some(1), Some(2), Some(56), Some(FULL), None]);
    }

    /// A need that comes after a long calm is met within a second, as that of a new window.
    /// Red-check: count all frames of the calm, and each step that is tried has to be paid for
    /// by that many times as many late frames.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        if self.frames < Self::MOST {
    /// +        if true {
    /// ```
    #[test]
    fn a_need_after_a_calm_is_met_soon() {
        for calm in [1_000, 30_000] {
            for needed in [5, 20, 40] {
                let mut unseen = Unseen::default();
                let mut late = 0;
                for frame in 0..calm + 1_000 {
                    if frame >= calm && unseen.steps < needed {
                        unseen.on_late_frame();
                        late += 1;
                    } else {
                        unseen.on_timely_frame();
                    }
                }
                assert!(late <= 15, "{needed} steps after {calm} frames: {late}");
            }
        }
    }

    /// That no lead helped holds for a while only: frames late as rarely as then may be so for
    /// a need that a longer one meets.
    /// Red-check: keep the tallies for good, and one frame in twenty is late for ever.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        if self.known == 0 {
    /// +        if false {
    /// ```
    /// Or keep them for as many frames where each is late, and so is each of thousands after
    /// them.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        self.count_frame(1 + costs);
    /// +        self.count_frame(1);
    /// ```
    #[test]
    fn what_no_lead_helped_is_tried_again() {
        // One in so many frames is late, whatever its lead before a frame, and how many are
        // from then on.
        for (every, helpless, late_ones) in [(20, 2_000, 1..300), (1, 20, 1..70)] {
            let mut unseen = Unseen::default();
            let mut late = 0;
            for frame in 0..100_000 {
                let helped = frame >= helpless && unseen.steps >= 10;
                if frame % every != 0 || helped {
                    unseen.on_timely_frame();
                    continue;
                }
                unseen.on_late_frame();
                late += usize::from(frame >= helpless);
            }
            assert!(late_ones.contains(&late), "one in {every}: {late}");
        }
    }

    /// A need as hard as the first frames of a window tell of is given up when it ends, in no
    /// more than twice the time that it was there.
    /// Red-check: where one step fewer was too few, leave out one again, and a need that ends
    /// after thousands of frames is given up in some thousands for each few steps.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -                0 => steps,
    /// +                0 => 1,
    /// ```
    #[test]
    fn a_need_that_ends_is_forgotten() {
        for (needed, frames) in [(1, 1_000), (20, 1_000), (20, 20_000), (60, 20_000)] {
            let mut unseen = Unseen::default();
            let mut kept = 0;
            for frame in 0..100_000 {
                kept += u32::from(frame >= frames && unseen.steps > 0);
                if frame < frames && unseen.steps < needed {
                    unseen.on_late_frame();
                } else {
                    unseen.on_timely_frame();
                }
            }
            assert!(
                kept <= 2 * frames,
                "{needed} steps for {frames} frames: {kept}"
            );
        }
    }

    /// Two windows on one thread, each of any length, show as many frames as two full chains
    /// do, and newer ones.
    /// Red-check: count no time that a frame waited for the other window's, and the lighter
    /// one misses a third of its refreshes.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let planned = latest.max(ready.since()).min(now);
    /// +        let planned = now;
    /// ```
    #[test]
    fn windows_that_share_a_thread_keep_the_pace_of_full_chains() {
        let mut ages = [0; 2];
        for one in (500..10 * MS).step_by(1000) {
            for other in (500..10 * MS).step_by(1000) {
                for timed in [true, false] {
                    let works = [about(one, 500), about(other, 500)];
                    let run = |leads| {
                        let setting = Setting {
                            timed,
                            leads,
                            ..SETTING
                        };
                        windows(setting, [&works[0], &works[1]], 1500)
                    };
                    let [full, lead] = [run(false), run(true)];
                    for (full, lead) in full.iter().zip(&lead) {
                        assert!(
                            lead.lost <= full.lost + 20,
                            "{one} and {other} us, timed {timed}: {lead:?}, not {full:?}"
                        );
                        ages = [ages[0] + full.age, ages[1] + lead.age];
                    }
                }
            }
        }
        assert!(ages[1] * 10 <= ages[0] * 7, "{ages:?}");
    }

    /// Frames that grow take their time a refresh or two to be known, and a long one now and
    /// then costs its own refresh at most: where it comes often, the others make room for it.
    /// Red-check: leave no share of a frame's weight to the steps above it, and a list that
    /// grows loses a refresh at each step.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -    const NEAR: f32 = 0.135;
    /// +    const NEAR: f32 = 0.0;
    /// ```
    /// Or count the time of the frame after a long one, and light frames are twice as old for
    /// one in 300.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        if !started.is_some_and(|at| self.started_frames[at].after_late) {
    /// +        if true {
    /// ```
    #[test]
    fn long_frames_now_and_then_cost_little() {
        let pages = |frame: usize| about([1000, 3800, 6600][frame / 400 % 3], 1200)(frame);
        let grows = |frame: usize| about(1500 + 3 * (frame as u64 % 1500), 1000)(frame);
        let heavy = |long| {
            move |frame: usize| Work {
                drawn: if frame % 300 == 150 { long } else { 1200 },
                ..about(1800, 0)(frame)
            }
        };
        type Row<'a> = (&'a str, &'a dyn Fn(usize) -> Work, u64, u64);
        let rows: [Row<'_>; 8] = [
            ("one in 8 of 5 ms", &one_in(8, 5000), 0, 85),
            ("one in 100 of 14 ms", &one_in(100, 14_000), 1, 175),
            ("one in 1000 of 14 ms", &one_in(1000, 14_000), 3, 60),
            ("one in 200 of 25 ms", &one_in(200, 25_000), 16, 50),
            ("one in 300 of 45 ms on the GPU", &heavy(45_000), 16, 50),
            ("one in 300 of 25 ms on the GPU", &heavy(25_000), 10, 50),
            ("longer pages", &pages, 3, 110),
            ("ever longer ones", &grows, 0, 85),
        ];
        for (named, works, lost, age) in rows {
            let run = window(SETTING, works, 4000);
            assert!(run.lost <= lost && run.age <= age, "{named}: {run:?}");
        }
    }

    /// A lead whose window drew light frames for a while, each asked for as the one before it
    /// ended, over a chain that is empty from refresh to refresh. Answers it, and a refresh
    /// that just began.
    fn learned(work: Duration) -> (FrameLead, Instant) {
        learned_at(work, FramePace::of(REFRESH, false))
    }

    fn learned_at(work: Duration, pace: FramePace) -> (FrameLead, Instant) {
        let (mut lead, mut refresh) = (FrameLead::default(), Instant::now());
        for _ in 0..500 {
            let starts = asks(&mut lead, 0, Some(refresh), None, refresh).expect("room");
            let now = starts.max(refresh);
            asks(&mut lead, 0, Some(refresh), None, now);
            if let Some(start) = lead.start_frame(false, Some(pace)) {
                lead.took(start.ticket, work);
            }
            refresh += pace.interval();
        }
        (lead, refresh)
    }

    const REFRESH: Duration = Duration::from_millis(10);

    fn asks(
        lead: &mut FrameLead,
        presents: u32,
        refreshed: Option<Instant>,
        wanted: Option<Instant>,
        now: Instant,
    ) -> Option<Instant> {
        let start_query = StartQuery {
            chain: ChainState::Holds {
                presents,
                room: presents < 2,
            },
            refreshed,
            left: Some(now),
            taken_before: Duration::ZERO,
            wanted,
            drawn_between: false,
        };
        lead.asked(start_query, now)
    }

    /// A frame is measured from when it was to start, so one that a busy thread kept waiting
    /// took that time too; but no frame is to start before it was asked for, or a pointer
    /// that moves late in a refresh would make all of them early.
    /// Red-check: measure from the time by the refresh alone.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let planned = latest.max(ready.since()).min(now);
    /// +        let planned = latest;
    /// ```
    /// Or from the frame's start.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let planned = latest.max(ready.since()).min(now);
    /// +        let planned = now;
    /// ```
    #[test]
    fn a_frame_is_measured_from_when_it_could_start() {
        let (lead, refresh) = learned(Duration::from_millis(3));
        let ms = Duration::from_millis;
        let latest = asks(&mut lead.clone(), 0, Some(refresh), None, refresh).expect("room");
        assert!(
            (ms(4)..ms(7)).contains(&(latest - refresh)),
            "{:?}",
            latest - refresh
        );
        let now = refresh + ms(8);
        for (wanted, planned) in [
            (Some(refresh), latest),
            (Some(refresh + ms(7)), refresh + ms(7)),
            (None, now),
        ] {
            let mut lead = lead.clone();
            assert!(asks(&mut lead, 0, Some(refresh), wanted, now) <= Some(now));
            let start = lead.start_frame(false, every(REFRESH)).expect("measured");
            assert_eq!(start.planned, Some(planned), "{wanted:?}");
            assert_eq!(start.due, Some(refresh + REFRESH));
        }
    }

    /// A frame starts sooner by as long as the system takes it before its refresh, which is no
    /// part of its own time: neither of what it was given where the chain had room late, nor of
    /// how long the longest lead is.
    /// Red-check: count it to what the frame was given, and one that was late for want of room
    /// has the next ones start sooner.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            let taken = span(self.taken_before, pace.interval());
    /// +            let taken = Duration::ZERO;
    /// ```
    /// Or leave it out of the refreshes that a frame starts before its own, and animations
    /// show a time to come.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let most = pace.shown_for().get() * CHAIN.get() + u32::try_from(taken).unwrap_or(0);
    /// +        let _ = taken;
    /// +        let most = pace.shown_for().get() * CHAIN.get();
    /// ```
    #[test]
    fn what_the_system_takes_is_no_part_of_a_frames_time() {
        let ms = Duration::from_millis;
        let (mut lead, refresh) = learned(ms(3));
        let asked = |room| StartQuery {
            chain: ChainState::Holds { presents: 1, room },
            refreshed: Some(refresh),
            left: None,
            taken_before: REFRESH,
            wanted: Some(refresh),
            drawn_between: false,
        };
        assert_eq!(lead.asked(asked(false), refresh), None);
        let freed = refresh + ms(8);
        assert!(lead.asked(asked(true), freed) <= Some(freed));
        let plan = lead.plan.expect("a refresh is known");
        assert_eq!(plan.due, Some(refresh + REFRESH * 2));
        let given = plan.given.expect("it was asked for in time");
        assert_eq!(
            (given.steps, given.longest),
            (steps_of(ms(2), REFRESH), true)
        );

        let now = refresh + REFRESH * 9;
        for (steps, refreshes) in [(STEPS + 8, 2), (FULL + STEPS, 3), (FULL + STEPS * 2, 3)] {
            let starts = now.checked_sub(span(steps, REFRESH)).unwrap();
            let follows = lead.follows(now, starts, FramePace::of(REFRESH, false));
            assert_eq!(follows, now.checked_sub(REFRESH * refreshes), "{steps}");
        }
    }

    /// The first frame after a rest starts at once, and its time, long after the machine slept,
    /// is not measured.
    /// Red-check: have it wait for its time, and a click is answered a refresh later than
    /// it could be.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let starts = if ahead == 0 {
    /// +        let starts = if false {
    /// ```
    #[test]
    fn a_frame_after_a_rest_starts_at_once() {
        let (mut lead, refresh) = learned(Duration::from_millis(3));
        let now = refresh + REFRESH * 5 + Duration::from_millis(1);
        let told = Some(refresh + REFRESH * 5);
        assert_eq!(asks(&mut lead, 0, told, Some(now), now), Some(now));
        let start = lead
            .start_frame(false, every(REFRESH))
            .expect("a refresh is known");
        assert_eq!(
            (start.planned, start.due),
            (Some(now), Some(refresh + REFRESH * 6))
        );
        let lead_before = lead.lead;
        lead.took(start.ticket, REFRESH * 3 / 2);
        assert_eq!(lead.lead, lead_before, "it says nothing of the next ones");

        let now = now + REFRESH * 5;
        let told = Some(refresh + REFRESH * 10);
        assert_eq!(asks(&mut lead, 0, told, Some(now), now), Some(now));
        let start = lead
            .start_frame(false, every(REFRESH))
            .expect("a refresh is known");
        assert_eq!(
            start.due,
            Some(refresh + REFRESH * 12),
            "it takes as long as that one"
        );
    }

    /// So does the first one after a rest behind a compositor, and it is for the refresh that
    /// the compositor still takes it for.
    /// Red-check: leave out when the compositor takes it, and it is due at the refresh that
    /// shows it only where nothing is in its way.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let lead = |steps| span(steps + self.taken_before, pace.interval());
    /// +        let lead = |steps| span(steps, pace.interval());
    /// ```
    #[test]
    fn a_frame_after_a_rest_is_due_as_the_compositor_takes_it() {
        for (taken_before, due) in [(2, 6), (8, 7)] {
            let (mut lead, refresh) = learned(Duration::from_millis(3));
            let rested = refresh + REFRESH * 5;
            let now = rested + Duration::from_millis(1);
            let start_query = StartQuery {
                chain: ChainState::Shows { seen: refresh },
                refreshed: Some(rested),
                left: None,
                taken_before: Duration::from_millis(taken_before),
                wanted: Some(now),
                drawn_between: false,
            };
            assert_eq!(
                lead.asked(start_query, now),
                Some(now),
                "{taken_before} ms before"
            );
            let start = lead
                .start_frame(false, every(REFRESH))
                .expect("a refresh is known");
            assert_eq!(
                start.due,
                Some(refresh + REFRESH * due),
                "{taken_before} ms before"
            );
        }
    }

    /// The first frame after a rest beside an animation the renderer draws alone starts in
    /// time for the refresh after the presents in the chain, which are not the window's, by
    /// how long such a frame took before; and at once where nobody takes those presents.
    /// Red-check: take them for frames of the window, and one that needs two refreshes
    /// starts one before it is due.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -                if last_seen && (presents == 0 || start_query.drawn_between) {
    /// +                if last_seen && presents == 0 {
    /// ```
    /// Or keep the last time alone, and one long frame in two is late.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            self.rested = Some(steps.max(before));
    /// +            self.rested = Some(steps);
    /// ```
    #[test]
    fn a_frame_after_a_rest_waits_for_what_the_renderer_drew() {
        let rests = |lead: &mut FrameLead, presents, told, now| {
            let start_query = StartQuery {
                chain: ChainState::Holds {
                    presents,
                    room: true,
                },
                refreshed: Some(told),
                left: Some(told),
                taken_before: Duration::ZERO,
                wanted: Some(now),
                drawn_between: true,
            };
            lead.asked(start_query, now).expect("room")
        };
        let (mut lead, refresh) = learned(Duration::from_millis(3));
        let (told, now) = (refresh + REFRESH * 5, refresh + REFRESH * 11 / 2);
        let starts = rests(&mut lead.clone(), 1, told, now);
        let before = told + REFRESH * 2 - starts;
        assert!(
            (REFRESH * 3 / 10..REFRESH * 6 / 10).contains(&before),
            "{before:?}"
        );
        assert_eq!(rests(&mut lead.clone(), 0, told, now), now);

        // The chain gives up nothing: it starts when it was to.
        let mut stuck = lead.clone();
        rests(&mut stuck, 1, told, now);
        assert!(rests(&mut stuck, 1, told + REFRESH, starts) <= starts);

        // One that took long.
        assert_eq!(rests(&mut lead, 0, told, now), now);
        let start = lead.start_frame(false, every(REFRESH)).expect("measured");
        lead.took(start.ticket, REFRESH * 5 / 4);
        let (told, now) = (told + REFRESH * 5, now + REFRESH * 5);
        let due = told + REFRESH * 2;
        let starts = rests(&mut lead, 1, told, now);
        assert!(
            (REFRESH * 5 / 4..REFRESH * 3 / 2).contains(&(due - starts)),
            "{:?}",
            due - starts
        );
        // Its host wakes a little late, and it is seen at that refresh all the same.
        let late = starts + REFRESH / 32;
        assert!(rests(&mut lead, 1, told, late) <= late);
        let start = lead.start_frame(false, every(REFRESH)).expect("measured");
        assert_eq!(start.due, Some(due));

        // A short one says little of the next: it may take as long as the one before.
        lead.took(start.ticket, REFRESH / 4);
        let (told, now) = (told + REFRESH * 5, now + REFRESH * 5);
        let before = told + REFRESH * 2 - rests(&mut lead, 1, told, now);
        assert!(before > REFRESH * 9 / 8, "{before:?}");
    }

    /// What frames were late by though their time fitted counts for the first frame after a
    /// rest too, which is seen a refresh later for it.
    /// Red-check: guess by its time alone.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let takes = (self.rested).map_or(window, |steps| steps + self.unseen.steps);
    /// +        let takes = (self.rested).map_or(window, |steps| steps);
    /// ```
    #[test]
    fn a_frame_after_a_rest_allows_for_what_no_clock_tells() {
        let (mut lead, refresh) = learned(Duration::from_millis(3));
        let told = refresh + REFRESH * 5;
        let now = told + REFRESH * 5 / 8;
        for (unseen, refreshes) in [(0, 1), (4, 2)] {
            lead.unseen.steps = unseen;
            lead.rested = Some(10);
            let mut lead = lead.clone();
            assert_eq!(asks(&mut lead, 0, Some(told), Some(now), now), Some(now));
            let start = lead.start_frame(false, every(REFRESH)).expect("measured");
            assert_eq!(start.due, Some(told + REFRESH * refreshes), "{unseen}");
        }
    }

    /// Until the time of a frame in a row is known the first one after a rest tells how soon
    /// the next may start: as the chain takes it where that one fitted a refresh, and at once
    /// where it did not, or the second frame of a heavy window misses its refresh.
    /// Red-check: have the next one wait a refresh whatever the first one took.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let unknown = if self.rested >= Some(STEPS) {
    /// +        let unknown = if false {
    /// ```
    /// Or let one that took the whole refresh pass for one that fitted.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let unknown = if self.rested >= Some(STEPS) {
    /// +        let unknown = if self.rested > Some(STEPS) {
    /// ```
    #[test]
    fn a_frame_of_a_window_just_awake_starts_as_the_first_one_tells() {
        for (took, waits) in [(REFRESH * 3 / 4, true), (REFRESH, false)] {
            let mut lead = FrameLead::default();
            let told = Instant::now();
            assert_eq!(asks(&mut lead, 0, None, None, told), Some(told));
            assert!(
                lead.start_frame(false, every(REFRESH))
                    .is_none_or(|start| start.due.is_none())
            );

            let told = told + REFRESH * 5;
            assert_eq!(asks(&mut lead, 0, Some(told), None, told), Some(told));
            let start = lead.start_frame(false, every(REFRESH)).expect("measured");
            lead.took(start.ticket, took);
            let now = told + REFRESH / 8;
            let starts = asks(&mut lead, 1, Some(told), Some(now), now).expect("room");
            assert_eq!(starts > now, waits, "{took:?}");
        }
    }

    /// A chain that has room, and whose present the display does not take, as that of a
    /// covered window, holds the next frame back for three refreshes at most.
    /// Red-check: aim at the refresh after the present in it for as long as it is there, and
    /// the window draws nothing any more.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let at_once = each && (after_late || steps == FULL);
    /// +        let at_once = each && steps == FULL;
    /// ```
    #[test]
    fn a_present_nobody_takes_holds_no_frame_back() {
        for told in [true, false] {
            let (mut lead, refresh) = learned(Duration::from_millis(3));
            let mut now = refresh;
            loop {
                let into = Duration::from_nanos(
                    u64::try_from((now - refresh).as_nanos() % REFRESH.as_nanos()).unwrap(),
                );
                let starts = asks(
                    &mut lead,
                    1,
                    told.then(|| now.checked_sub(into).unwrap()),
                    Some(refresh),
                    now,
                );
                if starts.expect("room") <= now {
                    break;
                }
                assert!(now <= refresh + REFRESH * 3, "told {told}");
                now += REFRESH / 10;
            }
        }
    }

    /// What frames were late by though their time fitted is given up again when nothing is
    /// late any more, and so is the time of long frames once they are short again.
    /// A chain of one present has no room for a frame before the one before it is seen: that
    /// wait is no work, and what comes of it needs no longer lead.
    /// Red-check: keep the time of long frames for good, and one hard second costs a window
    /// its lead.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -    const GROWS: f32 = 1.002_711_3;
    /// +    const GROWS: f32 = 1.0;
    /// ```
    #[test]
    fn a_window_that_is_light_again_starts_late_again() {
        let turns_light = |frame: usize| {
            let heavy = frame < 2000;
            about(
                if heavy { 3000 } else { 1800 },
                if heavy { 9000 } else { 1200 },
            )(frame)
        };
        // The long ones take two refreshes each over a chain of one.
        for depth in [2, 1] {
            for (timed, by, age) in [(true, 8000, 45), (false, 12000, 70)] {
                let setting = Setting {
                    timed,
                    depth,
                    ..SETTING
                };
                let light = |refreshes| window(setting, &turns_light, refreshes);
                let ages = [light(by), light(by + 1000)].map(|run| run.shown);
                let last = (ages[1].1 - ages[0].1) / (ages[1].0 - ages[0].0);
                assert!(last <= age, "a chain of {depth}, timed {timed}: {last}");
            }
        }
    }

    /// A display of another pace starts over from the lead of a window nobody knows.
    /// Red-check: keep what was learned, and frames of three milliseconds start two
    /// before a refresh of four.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            (self.lead, self.rested) = (None, None);
    /// ```
    #[test]
    fn another_display_starts_over() {
        let (mut lead, _) = learned(Duration::from_millis(3));
        let known = lead.lead;
        assert!(known.is_some());
        lead.start_frame(false, every(REFRESH + REFRESH / 20));
        assert_eq!(lead.lead, known, "a period measured anew");
        lead.start_frame(false, None);
        lead.start_frame(false, every(REFRESH));
        assert_eq!(lead.lead, known, "the same one, unknown for a frame");
        lead.start_frame(false, None);
        lead.ahead = 2;
        lead.start_frame(false, every(REFRESH * 5 / 12));
        assert_eq!((lead.lead, lead.ahead), (None, 0));

        // The machine starts to save energy: its frames are measured in longer intervals.
        let refresh = REFRESH / 2;
        let (mut lead, _) = learned(Duration::from_millis(3));
        lead.start_frame(false, every(refresh));
        lead.lead = known;
        lead.start_frame(false, Some(FramePace::of(refresh, true)));
        assert_eq!(lead.lead, None);

        // Its window moves to a display that shows each of them for one refresh as long.
        let refresh = Duration::from_micros(8333);
        for refresh in [refresh, refresh * 2] {
            (lead.lead, lead.ahead) = (known, 2);
            lead.start_frame(false, Some(FramePace::of(refresh, true)));
            assert_eq!((lead.lead, lead.ahead), (None, 0), "{refresh:?}");
        }
    }

    /// What a frame took that nobody measures costs a step of lead, and going without that
    /// step is tried ever more rarely while it is needed.
    /// Red-check: try as often after each time that it was needed.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            self.wait = (self.wait * 2).min(Self::KNOWN);
    /// ```
    #[test]
    fn a_step_that_is_needed_is_rarely_tried_without() {
        let mut unseen = Unseen::default();
        let mut late = 0;
        for _ in 0..100_000 {
            if unseen.steps == 0 {
                unseen.on_late_frame();
                late += 1;
            } else {
                unseen.on_timely_frame();
            }
        }
        assert!(late <= 30, "{late}");
    }

    /// A thread that is busy while a frame waits finds late that the one before was seen, and
    /// cannot say when: that costs the frame it kept back, and none after it.
    /// Red-check: take the moment the thread asks for the one the chain let go of the frame
    /// at, and stalls a second or two apart make every frame early.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        let left = start_query.left.filter(|_| presents < wait.presents);
    /// +        let left = (presents < wait.presents).then_some(now);
    /// ```
    #[test]
    fn a_busy_thread_makes_no_frame_late() {
        for (depth, tells_each) in [(2, true), (2, false), (1, true), (1, false)] {
            for stall in [14 * MS, 25 * MS] {
                let setting = Setting {
                    stalls: Some((200, stall)),
                    depth,
                    tells_each,
                    ..SETTING
                };
                let run = window(setting, &about(1800, 1200), 8000);
                let named = format!("{stall} us over a chain of {depth}: {run:?}");
                assert!(run.lost <= 11 && run.age <= 45, "{named}");
            }
        }
    }

    /// A frame that starts at no refresh known is in the chain behind the one before, which
    /// it says nothing of. Nor does a frame teach anything that was late without its whole
    /// lead: neither that something is unseen, nor that nothing is.
    /// Red-check: keep the frames before the one without a refresh, and the last of them was
    /// late.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            self.started_frames.clear();
    /// -            self.last_due = None;
    /// ```
    /// Or count one that was late for want of its lead as late with all of it.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        } else if let Some(given) = (started_frame.given).filter(|given| steps < given.steps)
    /// -            && (given.longest || Some(given.steps) >= self.lead)
    /// -        {
    /// +        } else if started_frame.given.is_none_or(|given| steps < given.steps) {
    /// ```
    #[test]
    fn a_frame_that_is_not_measured_teaches_nothing() {
        let frame = Duration::from_millis(3);
        let (mut lead, refresh) = learned(frame);
        let known = lead.lead;
        lead.asked(at_once(0, false, refresh), refresh);
        let start = lead.start_frame(false, None).expect("measured");
        lead.asked(at_once(1, false, refresh), refresh);
        assert_eq!(lead.start_frame(false, every(REFRESH)), None);
        let seen = refresh + REFRESH;
        let next = lead.asked(at_once(1, false, seen), seen + REFRESH / 10);
        assert!(next > Some(seen + REFRESH), "for the refresh after its own");
        lead.asked(at_once(1, false, seen), seen + REFRESH / 2);
        lead.took(start.ticket, frame);
        assert_eq!(lead.lead, known);

        let (mut lead, mut refresh) = learned(frame);
        lead.unseen = Unseen {
            steps: 5,
            ..Unseen::default()
        };
        for _ in 0..4 * Unseen::TRIES {
            // Asked for when its lead is over, and in the chain a refresh after it was due.
            let now = refresh + REFRESH * 9 / 10;
            let mut start_query = at_once(0, false, refresh);
            start_query.wanted = Some(now);
            assert!(lead.asked(start_query, now) <= Some(now));
            let start = lead.start_frame(false, every(REFRESH)).expect("measured");
            refresh += REFRESH;
            lead.asked(at_once(1, false, refresh), refresh + REFRESH / 2);
            lead.took(start.ticket, frame);
            refresh += REFRESH;
        }
        assert_eq!(lead.unseen.steps, 5);
    }

    /// A frame whose time is told before the refresh it then misses is late all the same, as
    /// one whose time is told after it.
    /// Red-check: judge a frame as its time is told alone, and what a quick GPU tells teaches
    /// nothing of the time that the compositor needs.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        if let Some(last) = self.started_frames.last().copied() {
    /// -            self.settle_frame(last);
    /// -        }
    /// @@
    /// -            if ticket.number != newest {
    /// +            if true {
    /// ```
    #[test]
    fn a_frame_is_late_whenever_its_time_is_told() {
        let frame = Duration::from_millis(3);
        for told_first in [true, false] {
            let (mut lead, refresh) = learned(frame);
            let now = asks(&mut lead, 0, Some(refresh), None, refresh).expect("room");
            asks(&mut lead, 0, Some(refresh), None, now);
            let start = lead.start_frame(false, every(REFRESH)).expect("measured");
            if told_first {
                lead.took(start.ticket, frame);
            }
            let missed = refresh + REFRESH;
            lead.asked(at_once(1, false, missed), missed + REFRESH / 2);
            assert!(lead.start_frame(false, every(REFRESH)).is_some());
            if !told_first {
                lead.took(start.ticket, frame);
            }
            assert_eq!(lead.unseen.steps, 1, "told first: {told_first}");
        }
    }

    /// A frame that was late because the system turned out to take it a refresh sooner says
    /// nothing of the time others need, on a machine that shows every second refresh too.
    /// Red-check: judge it as any other.
    /// ```diff
    /// src/owner/frame_lead.rs
    ///              // step more of the lead helps those.
    /// -            self.started_frames.clear();
    /// ```
    /// Or measure what changed by the frames' interval, and the machine that saves energy does.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        if self.taken_before.abs_diff(taken_before) > steps_of(period / 2, pace.interval()) {
    /// +        if self.taken_before.abs_diff(taken_before) > steps_of(pace.interval() / 2, pace.interval())
    /// +        {
    /// ```
    #[test]
    fn a_frame_late_for_another_refresh_teaches_nothing() {
        let (frame, quick) = (Duration::from_millis(3), Duration::from_millis(8));
        for pace in [FramePace::of(REFRESH, false), FramePace::of(quick, true)] {
            for sooner in [false, true] {
                let (mut lead, refresh) = learned_at(frame, pace);
                let now = asks(&mut lead, 0, Some(refresh), None, refresh).expect("room");
                asks(&mut lead, 0, Some(refresh), None, now);
                let start = lead.start_frame(false, Some(pace)).expect("measured");
                let missed = refresh + pace.interval();
                let start_query = StartQuery {
                    taken_before: pace.refresh() * u32::from(sooner),
                    ..at_once(1, false, missed)
                };
                lead.asked(start_query, missed + pace.refresh() / 2);
                assert!(lead.start_frame(false, Some(pace)).is_some());
                lead.took(start.ticket, frame);
                let steps = lead.unseen.steps;
                assert_eq!(steps, usize::from(!sooner), "{pace:?}, sooner: {sooner}");
            }
        }
    }

    /// What the renderer drew behind the window's frame is in the chain, and says nothing of
    /// that frame.
    /// Red-check: take the presents that are left for the frame's own, and it was late.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -        if start_query.drawn_between {
    /// -            self.started_frames.clear();
    /// -        }
    /// ```
    #[test]
    fn a_present_of_the_renderers_own_makes_no_frame_late() {
        let (mut lead, mut refresh) = learned(Duration::from_millis(3));
        let known = lead.lead;
        for _ in 0..8 {
            let start = lead.asked(at_once(1, true, refresh), refresh);
            assert!(start.is_some());
            let ticket = lead
                .start_frame(false, every(REFRESH))
                .expect("measured")
                .ticket;
            refresh += REFRESH;
            // Its own present was seen, and the renderer's is next.
            let later = refresh + REFRESH / 2;
            lead.asked(at_once(1, true, refresh), later);
            lead.took(ticket, Duration::from_millis(3));
            refresh += REFRESH * 4;
        }
        assert_eq!(lead.lead, known);
    }

    /// A moment is counted from the last refresh a display told of, unless that was long ago.
    ///
    /// Red-check: count from an old one, and the error of the period says where the refreshes
    /// were.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -    if now.saturating_duration_since(told) > COUNTED {
    /// -        return None;
    /// -    }
    /// ```
    /// Or count from one ahead as if it were past, and the two times change places.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            None => match past(known - now) {
    /// -                Duration::ZERO => Duration::ZERO,
    /// -                until => period.saturating_sub(until),
    /// -            },
    /// +            None => past(known - now),
    /// ```
    #[test]
    fn a_moment_lies_between_the_refreshes_counted_from_a_told_one() {
        let ms = Duration::from_millis;
        let before = Instant::now();
        let told = before + ms(3);
        let beside = |now: Instant| beside_refreshes(now, told, ms(10));
        assert_eq!(beside(told), Some((ms(0), ms(10))));
        assert_eq!(beside(told + ms(34)), Some((ms(4), ms(6))));
        assert_eq!(beside(before), Some((ms(7), ms(3))));
        assert_eq!(beside(told + COUNTED + ms(1)), None);
    }

    /// What a window that wants its frame right away asks with.
    fn at_once(presents: u32, drawn_between: bool, refreshed: Instant) -> StartQuery {
        StartQuery {
            chain: ChainState::Holds {
                presents,
                room: presents < 2,
            },
            refreshed: Some(refreshed),
            left: Some(refreshed),
            taken_before: Duration::ZERO,
            wanted: Some(refreshed),
            drawn_between,
        }
    }

    /// Where the wait may end late, a frame starts at once over an empty chain, and over one
    /// present where it needs more than a refresh; never without room.
    /// Red-check: start none over a present, and a window of long frames misses a refresh at
    /// each step of a resize.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            wait.room && (wait.presents == 0 || self.lead.is_none_or(long))
    /// +            wait.room && wait.presents == 0
    /// ```
    #[test]
    fn a_frame_starts_early_where_its_wait_may_end_late() {
        for (work, over_one) in [(3, false), (12, true)] {
            let (mut lead, refresh) = learned(Duration::from_millis(work));
            for (presents, early) in [(0, true), (1, over_one), (2, false)] {
                lead.asked(at_once(presents, false, refresh), refresh);
                assert_eq!(lead.starts_early(), early, "{work} ms over {presents}");
            }
        }
    }

    /// A chain without room for the frame is waited for, whatever the time, on a display
    /// whose pace nobody knows too; and one that nobody can ask holds no frame back, nor does
    /// that display.
    /// Red-check: leave out the wait where no pace is known, and nothing ends it.
    /// ```diff
    /// src/owner/frame_lead.rs
    /// -            self.wait = Some(Wait {
    /// -                presents,
    /// -                room,
    /// -                ..wait
    /// -            });
    ///              return room.then_some(now);
    /// ```
    #[test]
    fn a_frame_starts_with_room_alone() {
        let now = Instant::now();
        let mut lead = FrameLead::default();
        assert_eq!(asks(&mut lead, 2, None, None, now), None);
        assert!(lead.awaits_chain() && !lead.starts_early());
        assert_eq!(
            asks(&mut lead, 1, None, None, now),
            Some(now),
            "no pace is known"
        );
        assert!(lead.starts_early());
        let (mut lead, refresh) = learned(Duration::from_millis(3));
        let nobody_told = asks(&mut lead.clone(), 1, None, None, refresh);
        assert!(nobody_told > Some(refresh + REFRESH), "its present is one");
        let mut full = lead.clone();
        assert_eq!(asks(&mut full, 2, Some(refresh), None, refresh), None);
        assert!(full.awaits_chain());
        assert!(asks(&mut lead, 1, Some(refresh), None, refresh) > Some(refresh));
        assert!(!lead.awaits_chain(), "time alone ends the wait");
        assert!(asks(&mut lead, 1, None, None, refresh) > Some(refresh));
        assert!(lead.awaits_chain(), "a present that leaves it is a refresh");
        let start_query = StartQuery {
            chain: ChainState::Unawaited,
            refreshed: Some(refresh),
            left: None,
            taken_before: Duration::ZERO,
            wanted: None,
            drawn_between: false,
        };
        assert_eq!(lead.asked(start_query, refresh), Some(refresh));
    }
}
