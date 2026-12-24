//! How far ahead of the display a window's frames start (ADR-0508).
//!
//! A swap chain that holds two presents takes the next frame while the last one
//! still waits in it, so what a frame shows was read two refreshes before it is
//! seen. A frame whose work fits one refresh gains nothing by that: started as the
//! chain runs empty it is seen at the next refresh, with input one refresh newer.
//! One whose work does not fit misses that refresh, every time, and needs the
//! second present to keep the display's pace.
//!
//! [`FrameLead`] tells the two apart by what the chain does: no work is measured, on
//! the CPU or the GPU, and an application says nothing. Beside an animation that the
//! renderer draws on its own the chain is never seen empty, and the ticks tell of the
//! window's frames ([`Ticked`]).

#![forbid(unsafe_code)]

use std::time::Duration;

use web_time::Instant;

/// What the next frame of a window waits for in its swap chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Awaits {
    /// The display took every present: the frame is seen one refresh after it
    /// starts.
    Empty,
    /// The chain takes one present more.
    Room,
}

/// What a window's swap chain holds as the window asks for its next frame, the
/// presents on their way to it among them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChainState {
    /// Nothing: the display took every present.
    Empty,
    /// Some, and it takes one more.
    Room,
    /// As many as it takes.
    Full,
    /// Nobody tells, or the frame waits for none of it: it presents nothing, or
    /// goes to another chain.
    Unawaited,
}

impl ChainState {
    /// Whether the chain has what a frame `awaits`.
    pub(crate) fn has(self, awaits: Awaits) -> bool {
        match self {
            Self::Empty | Self::Unawaited => true,
            Self::Room => awaits == Awaits::Room,
            Self::Full => false,
        }
    }
}

/// What an animation the renderer draws on its own, a tick at each refresh the
/// window has no frame for, tells of the window since its last frame started. Of what
/// several ticks tell, the greatest holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Ticked {
    /// Nothing: no tick was drawn.
    #[default]
    No,
    /// The window asked for no frame, or was away from one that waited: what the chain
    /// holds is not the window's.
    #[cfg(any(windows, test))]
    Alone,
    /// The window asked for no frame since, and that one was seen at the refresh after its
    /// start.
    Fitted,
    /// That frame took longer than a refresh: the window's own thread still drew it, or it
    /// was presented too late, or the GPU was not done with it in time.
    Missed,
}

/// The refreshes of the display a window is on.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Refreshes {
    pub(crate) period: Duration,
    /// When one of them began, the newest that the window's own presents tell of: another
    /// display refreshes as often, and at other times.
    pub(crate) at: Option<Instant>,
}

impl Refreshes {
    /// How long after the refresh told of the next ones are counted from it: the period
    /// is told a thousandth wrong.
    const COUNTED: Duration = Duration::from_millis(250);

    /// The refresh told of, where it is near `now`: not one of long ago, nor by the
    /// clock of another machine.
    fn told(self, now: Instant) -> Option<Instant> {
        self.at.filter(|at| {
            now.saturating_duration_since(*at) <= Self::COUNTED
                && at.saturating_duration_since(now) <= self.period
        })
    }

    /// When the last one before `now` began, counted from a `known` one.
    fn last_before(self, now: Instant, known: Instant) -> Instant {
        let period = self.period.as_nanos().max(1);
        let past = |span: Duration| u64::try_from(span.as_nanos() % period).unwrap_or(0);
        let into = match now.checked_duration_since(known) {
            Some(since) => past(since),
            // A refresh to come is told as well.
            None => match past(known - now) {
                0 => 0,
                until => u64::try_from(period).unwrap_or(until) - until,
            },
        };
        now.checked_sub(Duration::from_nanos(into)).unwrap_or(now)
    }

    /// When the one began that let a frame go, which its chain `held` back then still
    /// and no more at `let_go`, the host's looks at it.
    fn that_let_go(self, held: Instant, let_go: Instant) -> Instant {
        let Some(told) = self.told(let_go) else {
            return let_go;
        };
        let last = self.last_before(let_go, told);
        // The count is a little off: where none is well after the first look, it is the
        // one about to begin by the count.
        let off = self.period / 16;
        if last < held + off && last + self.period <= let_go + off {
            let_go
        } else {
            last
        }
    }
}

/// How far ahead of the display the frames of one window start.
///
/// A window's frames start as its chain runs empty. One that the chain still holds
/// half a refresh after it was to be seen missed its refresh, and the next one goes
/// at once: the window's frames start as soon as the chain has room from there on.
/// After so many frames, one a refresh, the window tries an empty chain again. Frames
/// that take longer than a refresh leave no such run, so their window never tries.
///
/// A frame seen a refresh sooner and a refresh that shows no new frame are weighed at
/// one rate, [`Self::WORTH`] of the first for one of the second. A try that paid by it
/// is followed by a short wait for room after the next miss, and one that did not by
/// twice the wait before, or four times where it failed at once: frames that overlap,
/// on two threads or on the GPU, look as if they fit until they are tried. Time without
/// a frame counts as frames do.
#[derive(Clone, Debug, Default)]
pub(crate) struct FrameLead {
    lead: Lead,
    /// How many frames went for room after the last miss; 0 before the first.
    waited: u32,
    /// The period of the display, as the last frame was told it.
    refresh: Option<Duration>,
    /// The last frame, unless it tells nothing of the next one.
    last: Option<Started>,
    asks: Asks,
}

#[derive(Debug, Clone, Copy)]
enum Lead {
    /// One refresh. `fitted` frames were seen at the refresh after their start.
    One { fitted: u32 },
    /// As many as the chain holds, for `left` more frames, one a refresh.
    Full { left: u32 },
}

impl Default for Lead {
    fn default() -> Self {
        Self::One { fitted: 0 }
    }
}

/// A frame that started.
#[derive(Debug, Clone, Copy)]
struct Started {
    at: Instant,
    /// When the chain is done with it and with what it found there, unless it missed
    /// its refresh.
    due: Instant,
    /// The refresh it started right after, over an empty chain, so that it is seen at the
    /// next one if it fits.
    after: Option<Instant>,
}

/// What the window's next frame found as it was asked for.
#[derive(Debug, Clone, Copy, Default)]
enum Asks {
    /// It was not asked for yet, or waits for nothing.
    #[default]
    No,
    /// The chain had what it awaits as it was asked for, and was `empty` or not.
    AtOnce { at: Instant, empty: bool },
    /// The chain held it back `at` the last look. A present that is in it still at
    /// `gives_up` missed its refresh; `None` where no display's period is known.
    Held {
        at: Instant,
        gives_up: Option<Instant>,
    },
    /// The chain `held` it back at that look and no more `at` the next: a refresh began
    /// between the two.
    LetGo { held: Instant, at: Instant },
}

impl FrameLead {
    /// How many frames seen a refresh sooner are worth one refresh that shows no new
    /// frame: a second's or two's.
    const WORTH: u32 = 128;
    /// How many frames wait for room after a miss that came after so many that fitted.
    const FIRST: u32 = 16;
    /// The most that do, however many tries missed. A try that fails costs a refresh or
    /// two, so they cost less than half of what they would be worth.
    const MOST: u32 = 1024;

    /// What the window's next frame waits for.
    pub(crate) fn awaits(&self) -> Awaits {
        match self.lead {
            Lead::One { .. } => Awaits::Empty,
            Lead::Full { .. } => Awaits::Room,
        }
    }

    /// The next frame is asked for at `now`, over a chain in the `state` told, as
    /// often as the host likes before the frame starts; `ticked` is what the renderer
    /// drew on its own since the last one. Answers whether the chain has what the frame
    /// [awaits](Self::awaits).
    pub(crate) fn asked(&mut self, state: ChainState, ticked: Ticked, now: Instant) -> bool {
        if state == ChainState::Unawaited {
            // It ends the wait and tells nothing of the display.
            (self.asks, self.last) = (Asks::No, None);
            return true;
        }
        if let (Ticked::Missed, Lead::One { .. }) = (ticked, self.lead) {
            // The frame after it goes for room already.
            self.missed();
        }
        let gives_up = match self.asks {
            Asks::Held { gives_up, .. } => gives_up,
            // What the renderer drew since is in the chain, and seen a refresh or two
            // from now.
            _ => match self.last {
                Some(last) if ticked == Ticked::No => Some(last.due),
                _ => self.refresh.and_then(|refresh| after(now, 2, refresh)),
            },
        };
        if !state.has(self.awaits()) && gives_up.is_some_and(|gives_up| gives_up <= now) {
            self.gives_up();
        }
        let has = state.has(self.awaits());
        self.asks = match self.asks {
            Asks::LetGo { .. } if has => self.asks,
            Asks::Held { at, .. } if has => Asks::LetGo { held: at, at: now },
            asked if has => Asks::AtOnce {
                at: match asked {
                    Asks::AtOnce { at, .. } => at,
                    _ => now,
                },
                empty: state == ChainState::Empty,
            },
            _ => Asks::Held { at: now, gives_up },
        };
        has
    }

    /// The chain was to run empty by now, and did not.
    fn gives_up(&mut self) {
        if let Lead::One { .. } = self.lead {
            self.missed();
            // The frame goes in the middle of a refresh.
            self.asks = Asks::No;
        }
    }

    /// When the frame held back is to be asked for again, though the chain told
    /// nothing: it goes for room alone from then on.
    pub(crate) fn asks_again(&self) -> Option<Instant> {
        match (self.lead, self.asks) {
            (Lead::One { .. }, Asks::Held { gives_up, .. }) => gives_up,
            _ => None,
        }
    }

    /// The frame starts at `now`, on a display with these `refreshes`, `None` where
    /// nobody knows their period: with what it awaited of the chain, or without once its
    /// grace is over (`overrun`). `ticked` is as in [`Self::asked`].
    pub(crate) fn starts(
        &mut self,
        overrun: bool,
        ticked: Ticked,
        refreshes: Option<Refreshes>,
        now: Instant,
    ) {
        let asks = std::mem::take(&mut self.asks);
        let last = self.last.take();
        self.refresh = refreshes.map(|refreshes| refreshes.period);
        let Some(refreshes) = refreshes else {
            // Without the display's period no miss can be told.
            if let Lead::One { .. } = self.lead {
                self.missed();
            }
            return;
        };
        if overrun || ticked == Ticked::Missed {
            self.missed();
            return;
        }
        let period = refreshes.period;
        self.counts(asks, last, ticked, period);
        let tries = matches!(self.lead, Lead::Full { left: 0 });
        if tries {
            self.lead = Lead::default();
        }
        let started = |due: Option<Instant>, after| {
            due.map(|due| Started {
                at: now,
                due,
                after,
            })
        };
        let early = refreshes
            .told(now)
            .map(|told| refreshes.last_before(now, told))
            .filter(|at| now - *at <= period / 2);
        self.last = match (asks, early) {
            // It is late by the refresh it starts in, whenever the host heard of that.
            (Asks::LetGo { held, at }, _) => {
                let refreshed = refreshes.last_before(now, refreshes.that_let_go(held, at));
                // A present in the chain is seen before this one.
                let due = after(refreshed, 1 + u32::from(tries), period);
                started(due, (!tries).then_some(refreshed))
            }
            // So is one of a run that starts by itself in the first half of a refresh: the
            // thread was busy as the refresh began. The first of a run starts wherever an
            // event came, which says nothing of the frames after it, unless that is right
            // after a refresh as well.
            (Asks::AtOnce { at, empty: true }, Some(refreshed))
                if last.is_some_and(|last| at <= last.due) || now - refreshed <= period / 16 =>
            {
                started(after(refreshed, 1, period), Some(refreshed))
            }
            // It starts somewhere inside a refresh, and has one more.
            _ => started(after(now, 2, period), None),
        };
    }

    /// The refresh that the last frame started right after, over an empty chain: where it
    /// fits one it is seen at the next.
    #[cfg(any(windows, test))]
    pub(crate) fn started_after(&self) -> Option<Instant> {
        match self.lead {
            Lead::One { .. } => self.last?.after,
            Lead::Full { .. } => None,
        }
    }

    /// What the frame that `asks` tells of the `last` one: whether that one fitted a
    /// refresh of the `period`.
    fn counts(&mut self, asks: Asks, last: Option<Started>, ticked: Ticked, period: Duration) {
        let Some(last) = last else {
            return;
        };
        let (at, held_back, empty) = match asks {
            Asks::LetGo { at, .. } => (at, true, true),
            Asks::AtOnce { at, empty } => (at, false, empty),
            Asks::No | Asks::Held { .. } => return,
        };
        // How long the window drew nothing after the chain was done with that one.
        let rested = at.saturating_duration_since(last.due).as_nanos() / period.as_nanos().max(1);
        let rested = u32::try_from(rested).unwrap_or(u32::MAX);
        // The window's thread was done with it, and asked for the next, in a refresh.
        let in_one = at <= last.at + period;
        match &mut self.lead {
            // What the renderer drew since is in the chain, and the window rested.
            Lead::One { fitted } if ticked != Ticked::No => {
                *fitted = fitted.saturating_add(u32::from(ticked == Ticked::Fitted));
            }
            Lead::Full { left } if ticked != Ticked::No => {
                *left = left.saturating_sub(rested);
            }
            Lead::One { fitted } => {
                let fits = if held_back {
                    at <= last.due && last.after.is_some()
                } else {
                    empty && in_one
                };
                *fitted = fitted.saturating_add(u32::from(fits));
            }
            Lead::Full { left } if held_back => {
                *left = if at <= last.due {
                    left.saturating_sub(1)
                } else {
                    left.saturating_add(Self::WORTH).min(self.waited)
                };
            }
            Lead::Full { left } => {
                let rested = if empty { rested } else { 0 };
                *left = left.saturating_sub(rested.max(u32::from(in_one)));
            }
        }
    }

    /// A frame missed its refresh.
    fn missed(&mut self) {
        self.lead = match self.lead {
            Lead::One { fitted } => {
                self.waited = if fitted >= Self::WORTH {
                    Self::FIRST
                } else {
                    // One of the first frames of a try says that the window's frames do
                    // not fit, a later one that some do not.
                    let longer = if fitted < Self::FIRST { 4 } else { 2 };
                    (self.waited * longer).clamp(Self::FIRST, Self::MOST)
                };
                Lead::Full { left: self.waited }
            }
            Lead::Full { left } => Lead::Full {
                left: left.saturating_add(Self::WORTH).min(self.waited),
            },
        };
    }
}

/// Half a refresh past the one that comes `refreshes` after `at`.
fn after(at: Instant, refreshes: u32, refresh: Duration) -> Option<Instant> {
    at.checked_add(refresh * refreshes + refresh / 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const REFRESH: Duration = Duration::from_millis(10);
    const DISPLAY: Refreshes = Refreshes {
        period: REFRESH,
        at: None,
    };
    /// The frames of a long run.
    const FRAMES: usize = 60_000;

    /// The refresh that let a frame go is told from any other one near it, before it or
    /// to come, however late the host looked. Where the one told of is a little off, it
    /// is the one counted to begin right after the look; where none is told near it, it
    /// is the look itself.
    /// Red-check: take the last one before the look, and a display told half a
    /// millisecond late makes every frame one that missed.
    #[test]
    fn the_refresh_that_let_a_frame_go_is_found_from_any_other() {
        // Tenths of a millisecond, a hundred a refresh.
        let start = Instant::now() + REFRESH * 100;
        let at = |tenths: u64| start + Duration::from_micros(tenths * 100);
        for (told, held, let_go, refresh) in [
            (Some(200), 150, 201, 200),
            (Some(200), 150, 260, 200),
            (Some(300), 150, 260, 200),
            (Some(300), 150, 300, 300),
            (Some(205), 150, 200, 200),
            (Some(205), 101, 200, 200),
            (Some(205), 150, 260, 205),
            (Some(220), 150, 200, 120),
            (Some(200), 190, 295, 200),
            (Some(200), 5190, 5260, 5260),
            (Some(400), 150, 260, 260),
            (None, 150, 260, 260),
        ] {
            let refreshes = Refreshes {
                at: told.map(at),
                ..DISPLAY
            };
            let found = refreshes.that_let_go(at(held), at(let_go));
            assert_eq!(found, at(refresh), "told {told:?}, looks {held} {let_go}");
        }
        for (known, now, last) in [(200, 260, 200), (200, 470, 400), (500, 270, 200)] {
            assert_eq!(DISPLAY.last_before(at(now), at(known)), at(last));
        }
    }

    /// What a run of frames came to, in refreshes.
    struct Run {
        /// The refresh each frame was seen at, from the first frame's start.
        seen: Vec<u32>,
        /// How many refreshes after its start each frame was seen, rounded up.
        ahead: Vec<u32>,
        /// How many of the frames started over a present that waited in the chain.
        over_another: usize,
        /// When the last frame's work was done.
        end: Instant,
    }

    impl Run {
        /// How many refreshes later than `other` the last frame was seen.
        fn behind(&self, other: &Self) -> u32 {
            self.seen.last().unwrap() - other.seen.last().unwrap()
        }

        /// The share of the frames that started over another, in percent.
        fn share_over_another(&self) -> f64 {
            100.0 * self.over_another as f64 / self.seen.len() as f64
        }
    }

    /// The work of one frame: on the window's thread, which asks for the next one as
    /// it is done, and then on the renderer's, one frame after another.
    #[derive(Clone, Copy)]
    struct Work {
        window: Duration,
        renderer: Duration,
    }

    /// A frame of `work` on the window's thread alone.
    fn ms(work: u64) -> Work {
        overlaps(work, 0)
    }

    fn overlaps(window: u64, renderer: u64) -> Work {
        Work {
            window: Duration::from_millis(window),
            renderer: Duration::from_millis(renderer),
        }
    }

    #[derive(Clone, Copy, Default)]
    struct Case {
        /// The chain holds so many presents more, which nobody takes.
        lost: usize,
        /// Each frame is asked for by an event, which comes so long after every refresh,
        /// and not by the frame before it.
        events: Option<Duration>,
        /// The host knows when the refreshes began, so many microseconds off.
        told: Option<i64>,
    }

    /// `at`, told so many microseconds `off`.
    fn told_off(at: Instant, off: i64) -> Option<Instant> {
        let by = Duration::from_micros(off.unsigned_abs());
        if off < 0 {
            at.checked_sub(by)
        } else {
            at.checked_add(by)
        }
    }

    /// An animation of one frame after another from `origin` on, right after a refresh,
    /// into a chain of two, which a display takes one present from at every refresh:
    /// with the `lead` of a window, or without one as soon as the chain has room.
    fn animate_from(
        origin: Instant,
        mut lead: Option<&mut FrameLead>,
        case: Case,
        work: impl IntoIterator<Item = Work>,
    ) -> Run {
        let at = |refreshes: u32| origin + REFRESH * refreshes;
        let refresh_after = |at: Instant| {
            let past = (at - origin).as_nanos().div_ceil(REFRESH.as_nanos());
            u32::try_from(past).unwrap()
        };
        // The first frame is asked for a little after a refresh, of an empty chain.
        let mut now = origin + Duration::from_millis(1);
        let mut run = Run {
            seen: Vec::new(),
            ahead: Vec::new(),
            over_another: 0,
            end: now,
        };
        let mut renderer_free = now;
        let mut start = origin;
        for work in work {
            if let Some(events) = case.events {
                let since = (start - origin).saturating_sub(events).as_nanos();
                let past = u32::try_from(since / REFRESH.as_nanos()).unwrap() + 1;
                now = now.max(origin + events + REFRESH * past);
            }
            let in_it = loop {
                let waiting = run.seen.iter().rev().take_while(|seen| at(**seen) > now);
                let in_it = waiting.count();
                let state = match in_it + case.lost {
                    0 => ChainState::Empty,
                    1 => ChainState::Room,
                    _ => ChainState::Full,
                };
                let has = match &mut lead {
                    Some(lead) => lead.asked(state, Ticked::No, now),
                    None => state.has(Awaits::Room),
                };
                if has {
                    break in_it;
                }
                let taken = at(refresh_after(now + Duration::from_nanos(1)));
                let asks_again = lead.as_ref().and_then(|lead| lead.asks_again());
                now = asks_again.map_or(taken, |asks_again| asks_again.min(taken));
            };
            if let Some(lead) = &mut lead {
                let last = at(refresh_after(now + Duration::from_nanos(1)) - 1);
                let at = case.told.and_then(|off| told_off(last, off));
                let refreshes = Refreshes { at, ..DISPLAY };
                lead.starts(false, Ticked::No, Some(refreshes), now);
            }
            run.over_another += usize::from(in_it > 0);
            start = now;
            now += work.window;
            renderer_free = renderer_free.max(now) + work.renderer;
            let seen = refresh_after(renderer_free).max(run.seen.last().map_or(0, |last| last + 1));
            run.ahead.push(seen - refresh_after(start));
            run.seen.push(seen);
        }
        run.end = now;
        run
    }

    fn animate(lead: Option<&mut FrameLead>, work: impl IntoIterator<Item = Work>) -> Run {
        animate_from(Instant::now(), lead, Case::default(), work)
    }

    /// The runs of a new window, and how many refreshes each lost to one whose frames
    /// start over a full chain: with a host that knows when the refreshes begin, and
    /// with one that does not.
    fn adapts(work: impl Fn() -> Box<dyn Iterator<Item = Work>>) -> [(Run, u32); 2] {
        let full = animate(None, work());
        [None, Some(0)].map(|told| {
            let case = Case {
                told,
                ..Case::default()
            };
            let mut lead = FrameLead::default();
            let run = animate_from(Instant::now(), Some(&mut lead), case, work());
            let lost = run.behind(&full);
            (run, lost)
        })
    }

    /// Frames of 4 ms, with one of 14 in so many.
    fn long_one_in(every: usize, frames: usize) -> Box<dyn Iterator<Item = Work>> {
        Box::new((1..=frames).map(move |frame| ms(if frame % every == 0 { 14 } else { 4 })))
    }

    /// Frames that fit a refresh are each seen at the one after they start, where a
    /// chain kept full shows them at the second, and no refresh goes without one.
    /// Red-check: start with a full chain, and every frame is seen a refresh later.
    #[test]
    fn frames_that_fit_a_refresh_are_seen_at_the_next() {
        for work in [ms(4), overlaps(2, 5)] {
            let full = animate(None, std::iter::repeat_n(work, 400));
            assert_eq!(
                full.ahead[2..],
                [2; 398],
                "a full chain is a refresh behind"
            );
            for (run, lost) in adapts(|| Box::new(std::iter::repeat_n(work, FRAMES))) {
                assert!(run.ahead[1..].iter().all(|ahead| *ahead == 1));
                assert_eq!(
                    (lost, run.over_another),
                    (0, 0),
                    "one at each refresh, over none"
                );
            }
        }
    }

    /// Frames that take longer than a refresh lose one refresh to the first miss, up to
    /// two where they overlap, and none after it, however long they go on: a chain of
    /// theirs has gaps, which says that they would not fit.
    /// Red-check: count the frames that waited too long for room as well, and those
    /// whose renderer takes longer lose some at every try.
    #[test]
    fn frames_that_take_longer_keep_the_pace_of_a_full_chain() {
        for work in [
            ms(11),
            ms(12),
            ms(14),
            ms(17),
            ms(19),
            ms(25),
            overlaps(3, 11),
            overlaps(3, 12),
            overlaps(8, 14),
            overlaps(3, 19),
        ] {
            let bar = if work.renderer.is_zero() { 1 } else { 2 };
            let frames = || std::iter::repeat_n(work, FRAMES);
            let full = animate(None, frames());
            for (run, lost) in adapts(|| Box::new(frames())) {
                assert!(
                    lost <= bar && run.over_another.abs_diff(full.over_another) <= 2,
                    "{:?} and {:?}: {lost} refreshes lost, {} frames over another, not {}",
                    work.window,
                    work.renderer,
                    run.over_another,
                    full.over_another
                );
            }
        }
    }

    /// What the rate of [`FrameLead::WORTH`] comes to, as ADR-0508 §4 states it: how
    /// many frames in a hundred start over another, and how many refreshes are lost to a
    /// full chain's.
    ///
    /// A long frame now and then costs the refresh it missed and a short wait for room
    /// where it is rare enough to pay, and is hidden by a full chain where it is not.
    /// Frames that keep the display's pace only as they overlap look as if they fit: the
    /// tries grow rare, so the ones that fail cost less than half of what the window
    /// gains by one that does not.
    /// Red-check: wait twice as long after every miss, and a window that stutters every
    /// few seconds is a refresh behind for good; start over at every miss, and frames
    /// that overlap lose many times as much.
    #[test]
    fn what_a_window_gives_for_its_shorter_latency() {
        type Frames = Box<dyn Iterator<Item = Work>>;
        let overlap = |work| -> Frames { Box::new(std::iter::repeat_n(work, FRAMES)) };
        let rare = |every| -> Frames { long_one_in(every, FRAMES) };
        let rows: [(&str, &dyn Fn() -> Frames, f64, u32); 10] = [
            ("one of 14 ms in 10 000", &|| rare(10_000), 0.2, 6),
            ("in 2000", &|| rare(2000), 0.9, 30),
            ("in 300", &|| rare(300), 5.7, 200),
            ("in 150", &|| rare(150), 11.4, 400),
            ("in 100", &|| rare(100), 93.6, 60),
            ("in 50", &|| rare(50), 99.3, 62),
            ("in 7", &|| rare(7), 99.9, 60),
            ("3 and then 9", &|| overlap(overlaps(3, 9)), 99.9, 65),
            ("7 and then 7", &|| overlap(overlaps(7, 7)), 99.9, 65),
            ("9 and then 9", &|| overlap(overlaps(9, 9)), 99.9, 130),
        ];
        for (named, frames, over_another, most_lost) in rows {
            for (run, lost) in adapts(frames) {
                let over = run.share_over_another();
                assert!(
                    over <= over_another && (1..=most_lost).contains(&lost),
                    "{named}: {over:.1} % over another, {lost} refreshes lost"
                );
            }
        }
    }

    /// Once the frames fit again, the window returns to an empty chain within the
    /// longest wait for room, and at once after a pause as long.
    /// Red-check: count the frames alone, and an application that rests between short
    /// animations is a refresh behind in all of them.
    #[test]
    fn frames_that_fit_again_are_seen_at_the_next_refresh_again() {
        let mut lead = FrameLead::default();
        animate(Some(&mut lead), std::iter::repeat_n(ms(12), 300));
        assert_eq!(lead.awaits(), Awaits::Room);
        let run = animate(Some(&mut lead), std::iter::repeat_n(ms(4), 200));
        assert_eq!(run.ahead[20..], [1; 180]);

        for pause in [0, FrameLead::MOST] {
            let mut lead = FrameLead::default();
            let run = animate(Some(&mut lead), std::iter::repeat_n(overlaps(7, 7), 10_000));
            assert_eq!(lead.waited, FrameLead::MOST);
            let again = run.end + REFRESH * (pause + 3);
            let light = std::iter::repeat_n(ms(4), 1200);
            let run = animate_from(again, Some(&mut lead), Case::default(), light);
            let behind = if pause == 0 { 1030 } else { 1 };
            assert!(
                run.ahead[behind..].iter().all(|ahead| *ahead == 1),
                "a pause of {pause} refreshes"
            );
        }
    }

    /// The refresh a frame is to be seen after is known of one that started as the chain
    /// ran empty. Over another present it is seen a refresh later, and says nothing of
    /// that by being in the chain still.
    /// Red-check: tell it of any frame that a refresh let go, and one that fits is taken
    /// for a miss.
    #[test]
    fn a_frame_over_another_is_not_due_at_the_next_refresh() {
        let start = Instant::now() + REFRESH;
        let at = |ms| start + Duration::from_millis(ms);
        let mut lead = FrameLead::default();
        held_until(&mut lead, at(0), Ticked::No);
        assert_eq!(lead.started_after(), Some(at(0)));
        held_until(&mut lead, at(30), Ticked::Missed);
        assert_eq!((lead.awaits(), lead.started_after()), (Awaits::Room, None));
        assert!(!lead.asked(ChainState::Full, Ticked::No, at(35)));
        assert!(lead.asked(ChainState::Room, Ticked::No, at(40)));
        lead.starts(false, Ticked::No, Some(DISPLAY), at(40));
        assert_eq!(lead.started_after(), None);
    }

    /// A window rests while the renderer animates on its own: the time counts towards the
    /// next try as time without a frame does, though the frame after it waits for the
    /// last tick to leave the chain.
    /// Red-check: judge that wait as one for a frame of the window's, and the try is put
    /// off by each of them.
    #[test]
    fn a_window_rests_while_the_renderer_animates() {
        let mut lead = FrameLead::default();
        let run = animate(Some(&mut lead), std::iter::repeat_n(ms(12), 300));
        assert_eq!(lead.awaits(), Awaits::Room);
        let held = run.end + REFRESH * (FrameLead::FIRST + 3);
        let at = held + REFRESH / 2;
        assert!(!lead.asked(ChainState::Full, Ticked::Alone, held));
        assert!(lead.asked(ChainState::Room, Ticked::Alone, at));
        lead.starts(false, Ticked::Alone, Some(DISPLAY), at);
        assert_eq!(lead.awaits(), Awaits::Empty);
    }

    /// A display that takes nothing for a while costs the window no more than any other
    /// miss, and a chain that counts a present nobody takes costs each try a refresh and
    /// a half.
    /// Red-check: wait for the chain to run empty as long as for room, and such a window
    /// stands still for a second at each try.
    #[test]
    fn a_chain_that_does_not_run_empty_is_waited_for_until_the_miss_is_certain() {
        let mut lead = FrameLead::default();
        let first = animate(Some(&mut lead), std::iter::repeat_n(ms(4), 400));
        // The display rests for a second, over a present of the window.
        assert!(!lead.asked(ChainState::Room, Ticked::No, first.end));
        let again = lead.asks_again().expect("a miss is told by then");
        assert!(
            again - first.end <= REFRESH * 5 / 2,
            "{:?}",
            again - first.end
        );
        assert!(lead.asked(ChainState::Room, Ticked::No, again), "it goes");
        lead.starts(false, Ticked::No, Some(DISPLAY), again);
        let after = again + Duration::from_secs(1);
        assert!(!lead.asked(ChainState::Full, Ticked::No, after));
        lead.starts(true, Ticked::No, Some(DISPLAY), after);
        let run = animate_from(
            after + REFRESH * 3,
            Some(&mut lead),
            Case::default(),
            std::iter::repeat_n(ms(4), 200),
        );
        assert!(
            run.ahead[70..].iter().all(|ahead| *ahead == 1),
            "{:?}",
            run.ahead
        );

        let light = || std::iter::repeat_n(ms(4), 10_000);
        let stuck = Case {
            lost: 1,
            ..Case::default()
        };
        let mut lead = FrameLead::default();
        let origin = animate(Some(&mut lead), light()).end + REFRESH * 3;
        let run = animate_from(origin, Some(&mut lead), stuck, light());
        let lost = run.behind(&animate_from(origin, None, stuck, light()));
        assert!(lost <= 40, "{lost} refreshes lost");
    }

    /// Frames that an event asks for at each refresh, as a pointer's motion does, go
    /// back to an empty chain after a miss as an animation's do, though each one finds
    /// room in it and none waits: the miss left a present in the chain that nothing
    /// takes out.
    /// Red-check: count only the frames that waited for room, and the pointer is a
    /// refresh behind for good.
    #[test]
    fn frames_that_events_ask_for_are_seen_at_the_next_refresh_again() {
        for (phase, told) in (0..10).flat_map(|phase| [(phase, None), (phase, Some(0))]) {
            let events = Case {
                events: Some(Duration::from_millis(phase)),
                told,
                ..Case::default()
            };
            let long = |frame| ms(if frame == 200 || frame == 205 { 14 } else { 2 });
            let mut lead = FrameLead::default();
            let run = animate_from(Instant::now(), Some(&mut lead), events, (0..600).map(long));
            let again = 205 + 3 * usize::try_from(FrameLead::FIRST).unwrap();
            assert!(
                run.ahead[again..].iter().all(|ahead| *ahead == 1),
                "{phase} ms after a refresh: {:?}",
                &run.ahead[195..]
            );
        }
    }

    /// The share of 1000 refreshes each of two windows showed a frame at, in percent.
    /// Both animate on one thread, a frame of the first and then one of the second, for
    /// `work` microseconds each, and hear of a refresh one after the other. The host
    /// knows when a refresh began, so many microseconds off, where the windows have a
    /// lead: `None` for windows that start their frames as their chains have room.
    fn two_windows(work: [u64; 2], leads: Option<i64>) -> [u32; 2] {
        const HEARD: Duration = Duration::from_micros(50);
        let refreshes = 1000;
        let origin = Instant::now();
        let at = |refresh: u32| origin + REFRESH * refresh;
        let after = |now: Instant| {
            let past = (now - origin).as_nanos() / REFRESH.as_nanos();
            u32::try_from(past).unwrap() + 1
        };
        let mut lead: [_; 2] = std::array::from_fn(|_| FrameLead::default());
        let mut seen = [const { Vec::<u32>::new() }; 2];
        let mut now = origin + HEARD;
        while now < at(refreshes) {
            let mut drew = false;
            let mut wakes = at(after(now));
            for window in [0, 1] {
                let heard = |seen: &&u32| at(**seen) + HEARD * window as u32 > now;
                let state = match seen[window].iter().rev().take_while(heard).count() {
                    0 => ChainState::Empty,
                    1 => ChainState::Room,
                    _ => ChainState::Full,
                };
                let lead = &mut lead[window];
                let has = if leads.is_some() {
                    lead.asked(state, Ticked::No, now)
                } else {
                    state.has(Awaits::Room)
                };
                if !has {
                    wakes = lead.asks_again().map_or(wakes, |asks| asks.min(wakes));
                    continue;
                }
                let refreshes = Refreshes {
                    at: leads.and_then(|off| told_off(at(after(now) - 1), off)),
                    ..DISPLAY
                };
                lead.starts(false, Ticked::No, Some(refreshes), now);
                now += Duration::from_micros(work[window]);
                let next = after(now).max(seen[window].last().map_or(0, |last| last + 1));
                seen[window].push(next);
                drew = true;
            }
            if !drew {
                now = wakes.max(now + HEARD);
            }
        }
        seen.map(|seen| u32::try_from(seen.len()).unwrap() * 100 / refreshes)
    }

    /// Two windows on one thread, whose frames fit a refresh each and not both together:
    /// the second starts late in the refresh and misses it, and takes the room of its
    /// chain for that as a window with long frames does. Whatever the two take, and also
    /// where the refreshes are told a little off, they lose no more to two full chains
    /// than ADR-0508 §4 says; the lengths it names as the worst are among these.
    /// Red-check: count from when the thread heard of the refresh, after the other
    /// window's frame, and the second window loses every second refresh for good.
    #[test]
    fn windows_that_share_a_thread_keep_the_pace_of_full_chains() {
        let mut lengths = (0..13).map(|step| 500 + step * 1000).collect::<Vec<u64>>();
        lengths.extend([600, 9400]);
        for off in [0, 500, -500] {
            let (mut all, mut pairs, mut few) = (0.0, 0.0, 0);
            for first in &lengths {
                for second in &lengths {
                    let work = [*first, *second];
                    let full = two_windows(work, None);
                    let run = two_windows(work, Some(off));
                    let share = |run: u32, full: u32| f64::from(run) / f64::from(full);
                    let both = share(run.iter().sum(), full.iter().sum());
                    let one = share(run[0], full[0]).min(share(run[1], full[1]));
                    assert!(
                        both >= 0.66 && one >= 0.5,
                        "{work:?} us: {run:?} of 100 refreshes, {full:?} over full chains"
                    );
                    few += u32::from(both < 0.9 || one < 0.75);
                    all += both;
                    pairs += 1.0;
                }
            }
            assert!(all / pairs >= 0.99, "{:.3} of full chains", all / pairs);
            assert!(few <= 6, "{few} of {pairs} pairs, told {off} us off");
        }
    }

    /// Pointer motion that starts in the middle of a refresh, with frames that then end
    /// after it, says nothing of the frames that follow: those of the motion and of the
    /// animation it sets off are seen at the next refresh, time after time.
    /// Red-check: hold the first frame of a motion to the refresh it starts in, and the
    /// animations are a refresh behind from the third one on.
    #[test]
    fn a_motion_that_starts_late_in_a_refresh_keeps_no_animation_behind() {
        for (starts, work) in [(3, 8), (4, 7), (5, 6)] {
            let mut lead = FrameLead::default();
            let mut origin = Instant::now();
            for motion in 0..20 {
                let moves = Case {
                    events: Some(Duration::from_millis(starts)),
                    told: Some(0),
                    ..Case::default()
                };
                let settles = Case {
                    told: Some(0),
                    ..Case::default()
                };
                for (case, work, frames) in [(moves, work, 5), (settles, 4, 60)] {
                    let run =
                        animate_from(origin, Some(&mut lead), case, [ms(work)].repeat(frames));
                    assert_eq!(run.ahead[1..], vec![1; frames - 1], "motion {motion}");
                    origin += REFRESH * (run.seen.last().unwrap() + 30);
                }
            }
        }
    }

    /// Frames that fit a refresh are seen at the next one also where the refreshes are
    /// told a little off, and where the one told of is long ago.
    /// Red-check: take the refresh before the look for the one that let the frame go,
    /// and every frame but the first ones is a refresh behind.
    #[test]
    fn refreshes_told_a_little_off_make_no_frame_late() {
        for off in [600, 150, -150, -1500, -2_000_000] {
            let case = Case {
                told: Some(off),
                ..Case::default()
            };
            for work in [ms(0), ms(4), ms(8), overlaps(2, 5)] {
                let work = std::iter::repeat_n(work, 2000);
                let run = animate_from(
                    Instant::now() + REFRESH * 300,
                    Some(&mut FrameLead::default()),
                    case,
                    work,
                );
                assert_eq!(run.ahead[1..], [1; 1999], "told {off} us off");
            }
        }
    }

    /// The start of a frame that the chain held back until `at`.
    fn held_until(lead: &mut FrameLead, at: Instant, ticked: Ticked) {
        let asked = at.checked_sub(Duration::from_millis(5)).unwrap();
        assert!(!lead.asked(ChainState::Full, ticked, asked));
        assert!(lead.asked(ChainState::Empty, ticked, at));
        lead.starts(false, ticked, Some(DISPLAY), at);
    }

    /// A frame missed its refresh where the chain still holds it half a refresh after
    /// that, however much later the window's thread came to start or to ask.
    /// What says nothing of a frame's length moves nothing: a frame asked for only
    /// after the chain ran empty, one behind an animation of the renderer's own, a
    /// thread that was away as the chain ran empty, and one that waited for no chain.
    #[test]
    fn a_missed_refresh_is_told_from_everything_else() {
        let start = Instant::now() + REFRESH;
        let at = |ms| start + Duration::from_millis(ms);
        let mut lead = FrameLead::default();
        held_until(&mut lead, at(0), Ticked::No);
        held_until(&mut lead, at(14), Ticked::No);
        assert_eq!(lead.awaits(), Awaits::Empty, "a refresh, heard late");
        held_until(&mut lead, at(50), Ticked::Alone);
        assert_eq!(lead.awaits(), Awaits::Empty, "behind an animation");
        assert!(!lead.asked(ChainState::Full, Ticked::No, at(54)));
        assert!(lead.asked(ChainState::Empty, Ticked::No, at(77)));
        lead.starts(false, Ticked::No, Some(DISPLAY), at(77));
        assert_eq!(lead.awaits(), Awaits::Empty, "the thread was away");
        assert!(lead.asked(ChainState::Empty, Ticked::No, at(500)));
        lead.starts(false, Ticked::No, Some(DISPLAY), at(500));
        assert_eq!(lead.awaits(), Awaits::Empty, "asked for late");
        held_until(&mut lead, at(510), Ticked::No);
        assert!(!lead.asked(ChainState::Full, Ticked::No, at(515)));
        assert!(lead.asked(ChainState::Unawaited, Ticked::No, at(530)));
        lead.starts(false, Ticked::No, Some(DISPLAY), at(530));
        assert_eq!(lead.awaits(), Awaits::Empty, "waited for no chain");
        assert!(lead.asked(ChainState::Empty, Ticked::No, at(592)));
        lead.starts(false, Ticked::No, Some(DISPLAY), at(592));

        // Let go at 600, it starts at 606, behind another window's work.
        assert!(!lead.asked(ChainState::Full, Ticked::No, at(598)));
        assert!(lead.asked(ChainState::Empty, Ticked::No, at(600)));
        assert!(lead.asked(ChainState::Empty, Ticked::No, at(606)));
        lead.starts(false, Ticked::No, Some(DISPLAY), at(606));
        assert!(!lead.asked(ChainState::Room, Ticked::No, at(609)));
        assert_eq!(lead.asks_again(), Some(at(615)));
        assert!(lead.asked(ChainState::Room, Ticked::No, at(615)), "it goes");
        assert_eq!(lead.awaits(), Awaits::Room, "missed its refresh");

        let mut drawn_long = FrameLead::default();
        held_until(&mut drawn_long, at(0), Ticked::No);
        held_until(&mut drawn_long, at(30), Ticked::Missed);
        assert_eq!(drawn_long.awaits(), Awaits::Room, "drawn longer than one");

        let mut silent = FrameLead::default();
        assert!(!silent.asked(ChainState::Room, Ticked::No, at(0)));
        silent.starts(true, Ticked::No, Some(DISPLAY), at(500));
        assert_eq!(silent.awaits(), Awaits::Room, "waited its grace out");

        let mut unknown = FrameLead::default();
        for refresh in 0..200 {
            assert!(!unknown.asked(ChainState::Full, Ticked::No, at(refresh * 10)));
            assert_eq!(unknown.asks_again(), None);
            assert!(unknown.asked(ChainState::Empty, Ticked::No, at(refresh * 10)));
            unknown.starts(false, Ticked::No, None, at(refresh * 10));
            assert_eq!(unknown.awaits(), Awaits::Room, "no period");
        }
    }
}
