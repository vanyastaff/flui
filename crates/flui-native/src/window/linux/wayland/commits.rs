//! What a Wayland window's surface committed and what the compositor said of it: when it took
//! the last commit, when the commit was seen, and by that when the window's next frame starts
//! (ADR-0495, ADR-0514).
//!
//! The compositor takes a surface's newest commit some time before each refresh, draws its
//! windows and answers the commit's frame callback. A commit made right after that is not seen
//! before the refresh after the next one, so a frame that starts at the callback shows input
//! older than it needs to by all the time between its end and the moment the compositor takes
//! it. `wp_presentation` tells when each commit was seen; the callback came so long before it
//! as the compositor needs, and the frame starts so much and its own time before a refresh.

#![forbid(unsafe_code)]

use std::time::Duration;

use flui_foundation::FrameStamp;
use web_time::Instant;

use super::frame::Callbacks;
use super::presented::CommitFeedbacks;
use crate::owner::frame_hold::{FrameHold, FrameStart, HOLD_GRACE};
use crate::owner::frame_lead::{ChainState, FrameLead, StartQuery};
use crate::owner::frame_pace::FramePace;
use crate::owner::frame_turns::{FrameTurns, Turn};

/// The commits of one window's surface, and the frames they show. The renderer's thread makes
/// them, and the owner's hears of them and starts the frames.
#[derive(Debug, Default)]
pub(crate) struct Commits {
    callbacks: Callbacks,
    /// The presentation feedbacks the surface asked for, until the compositor answers each or
    /// the window forgets it.
    feedbacks: CommitFeedbacks,
    /// Whether the next refresh is the window's or that of an animation its renderer draws.
    pub(crate) turns: FrameTurns,
    lead: FrameLead,
    newest: Option<Newest>,
    display: Option<Display>,
}

/// The newest commit.
#[derive(Clone, Copy, Debug)]
struct Newest {
    ticket: u64,
    feedback: Option<u64>,
    /// When its callback was answered.
    taken: Option<Instant>,
    /// When it was seen.
    seen: Option<Instant>,
}

/// The display the window is on, as the last commit seen told of it.
#[derive(Clone, Copy, Debug)]
struct Display {
    /// When the refresh began that showed it.
    refreshed: Instant,
    /// `None` for one of a variable rate.
    period: Option<Duration>,
    /// How long before a refresh the compositor takes what that shows: the longest of late, a
    /// sixteenth of it less at each commit, since a thread that was busy hears a callback late.
    taken_before: Duration,
}

/// What a commit asks of the compositor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Commit {
    /// The number of its presentation feedback; `None` where it asks for none.
    pub(crate) feedback: Option<u64>,
    pub(crate) callback: Callback,
}

/// What a commit's frame callback says when it is answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Callback {
    /// The ticket it was armed with ([`Callbacks::arm`]).
    ticket: u64,
    /// The feedbacks up to this one are committed then ([`CommitFeedbacks::confirm`]).
    confirms: Option<u64>,
}

impl Commits {
    /// The renderer is about to commit at `now` a present of `frame`, `None` for one that shows
    /// no frame; `tells` whether the compositor says when it is seen.
    pub(crate) fn on_present(
        &mut self,
        frame: Option<FrameStamp>,
        tells: bool,
        now: Instant,
    ) -> Commit {
        self.turns.on_present(frame, now);
        let feedback = tells.then(|| self.feedbacks.request(frame)).flatten();
        let ticket = self.callbacks.arm(now);
        self.newest = Some(Newest {
            ticket,
            feedback,
            taken: None,
            seen: None,
        });
        let confirms = self.feedbacks.arm();
        Commit {
            feedback,
            callback: Callback { ticket, confirms },
        }
    }

    /// The window hid: what it committed is not waited for, and is not heard of when the
    /// compositor answers it after all. The window that is shown again is a new one on its
    /// display, whose first frame waits for nothing.
    pub(crate) fn unmapped(&mut self) {
        *self = Self {
            callbacks: self.callbacks.forget(),
            feedbacks: self.feedbacks.forget(),
            ..Self::default()
        };
    }

    /// The compositor answered `callback` at `now`: it took the commit, and has room for
    /// another. `false` for one from before the window hid.
    pub(crate) fn taken(&mut self, callback: Callback, now: Instant) -> bool {
        if self.callbacks.forgot(callback.ticket) {
            return false;
        }
        self.callbacks.answered(callback.ticket);
        if let Some(through) = callback.confirms {
            self.feedbacks.confirm(through, now);
        }
        if let Some(newest) = &mut self.newest
            && newest.ticket == callback.ticket
        {
            newest.taken = Some(now);
        }
        true
    }

    /// The commit of `feedback` was seen at a refresh that began then, on a display with such a
    /// `period`: the frame it showed, as [`CommitFeedbacks::presented`] says.
    pub(crate) fn seen(
        &mut self,
        feedback: u64,
        refreshed: Instant,
        period: Option<Duration>,
    ) -> Option<FrameStamp> {
        let commit = self.feedbacks.presented(feedback)?;
        if let Some(newest) = &mut self.newest
            && newest.feedback == Some(feedback)
        {
            newest.seen = Some(refreshed);
        }
        let mut taken_before = self.taken_before();
        if let Some(taken) = commit.taken {
            let before = refreshed.saturating_duration_since(taken);
            taken_before = before.max(taken_before * 15 / 16);
        }
        self.display = Some(Display {
            refreshed,
            period,
            taken_before,
        });
        Some(commit.frame)
    }

    /// The commit of `feedback` was never seen: another took its place first.
    pub(crate) fn discarded(&mut self, feedback: u64) {
        self.feedbacks.discarded(feedback);
    }

    /// What holds back a frame of the window at `now`, which was asked for first at `wanted`,
    /// or would be asked for now; the compositor `shows` the window, or has not configured it
    /// yet or suspended it, and says then when it does.
    pub(crate) fn hold(&mut self, shows: bool, wanted: Option<Instant>, now: Instant) -> FrameHold {
        if !shows {
            return FrameHold::Compositor;
        }
        let awaits = self.awaits_until();
        if wanted.is_none() {
            return awaits.map_or(FrameHold::Free, FrameHold::Until);
        }
        for (ticket, needed) in self.turns.frames_took() {
            self.lead.took(ticket, needed);
        }
        let start_query = StartQuery {
            chain: self.chain(),
            refreshed: self.display.map(|display| display.refreshed),
            left: None,
            taken_before: self.taken_before(),
            wanted,
            drawn_between: self.turns.ticked(),
        };
        // Without room for it the frame waits for that, for its grace at most.
        let starts = self.lead.asked(start_query, now).or(awaits);
        let hold = match starts {
            Some(starts) if starts > now => FrameHold::Until(starts),
            _ => FrameHold::Free,
        };
        self.turns.frame_asked(hold, self.lead.due(), now);
        hold
    }

    /// Until when the window's next frame waits for the one before it: until that is committed
    /// and the compositor took it, for a grace at most. `None` where there is room for the next.
    fn awaits_until(&self) -> Option<Instant> {
        let committed = self.callbacks.gives_up_at();
        committed.or_else(|| Some(self.turns.on_its_way_since()? + HOLD_GRACE))
    }

    fn chain(&self) -> ChainState {
        let room = self.awaits_until().is_none();
        if let Some(seen) = self.last_seen().filter(|_| room) {
            return ChainState::Shows { seen };
        }
        // The callback of a commit may be heard after the word that it was seen.
        let shown = self.callbacks.gives_up_at().is_some()
            && (self.newest).is_some_and(|newest| newest.seen.is_some());
        ChainState::Holds {
            presents: u32::from(!(room || shown)),
            room,
        }
    }

    /// [`Display::taken_before`], as far as the compositor told.
    fn taken_before(&self) -> Duration {
        (self.display).map_or(Duration::ZERO, |display| display.taken_before)
    }

    /// When the newest commit was seen, or is to be since the compositor took it: a refresh
    /// after the last one told of at the least, whose commit was another, though the compositor
    /// takes it longer before than it took those.
    fn last_seen(&self) -> Option<Instant> {
        let newest = self.newest?;
        newest.seen.or_else(|| {
            let (taken, display) = (newest.taken?, self.display?);
            let next = display.refreshed + display.period.unwrap_or_default();
            Some(next.max(taken + display.taken_before))
        })
    }

    /// The window starts the frame it asked for at `now`: a callback out past its grace is
    /// given up, so the next one waits longer ([`Callbacks::deliver`]).
    pub(crate) fn start_frame(&mut self, saves: bool, now: Instant) -> FrameStart {
        let overrun = self.callbacks.deliver(now);
        let period = self.display.and_then(|display| display.period);
        let pace = period.map(|period| FramePace::of(period, saves));
        let start = self.lead.start_frame(overrun, pace);
        self.turns.on_frame_started(start, now);
        FrameStart {
            overrun,
            start,
            pace,
            paced: true,
        }
    }

    /// Whether the renderer may commit at `now` what it draws of its own, one tick of an
    /// animation every `interval`: where the refresh is not the window's ([`FrameTurns::next`]),
    /// and the compositor took the commit before it, which it would replace otherwise.
    pub(crate) fn tick_has_room(&mut self, now: Instant, interval: Duration) -> bool {
        // One that the compositor takes for the frame's own refresh only keeps the renderer
        // from that frame. It takes a while to draw, too.
        let before = self.taken_before() + interval / 4;
        let turn = self.turns.next(now, interval, before);
        let waits = || self.last_seen().is_some_and(|seen| seen > now);
        if turn == Turn::Window || turn == Turn::TickOnceShown && waits() {
            return false;
        }
        self.callbacks.deliver(now);
        let room = self.callbacks.gives_up_at().is_none();
        if room {
            self.turns.tick_starts();
        }
        room
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::{
        FrameEpoch, GpuFrameTime, PresentationAddress, PresentationId, SurfaceGeneration,
        UiRuntimeId,
    };

    use super::*;
    use crate::owner::frame_hold::grace;

    const REFRESH: Duration = ms(10);

    const fn ms(ms: u64) -> Duration {
        Duration::from_millis(ms)
    }

    fn frame(epoch: u64) -> FrameStamp {
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        FrameStamp::new(
            address,
            FrameEpoch::from_raw(epoch),
            SurfaceGeneration::ZERO.next(),
        )
    }

    /// A window whose compositor takes what a refresh shows so long before it, and says so at
    /// once.
    struct SimulatedWindow {
        commits: Commits,
        taken_before: Duration,
        period: Option<Duration>,
        epoch: u64,
        /// The refresh that shows its last commit, and the feedback that is to tell of it then.
        seen: Instant,
        untold: Option<u64>,
        now: Instant,
    }

    impl SimulatedWindow {
        /// One that drew so many `frames`, each in `work`.
        fn after(
            frames: u32,
            work: Duration,
            taken_before: Duration,
            period: Option<Duration>,
        ) -> Self {
            let now = Instant::now();
            let mut window = Self {
                commits: Commits::default(),
                taken_before,
                period,
                epoch: 0,
                seen: now + REFRESH,
                untold: None,
                now,
            };
            for _ in 0..frames {
                window.draws(work);
            }
            window
        }

        /// The window asks for its next frame now, and it starts then.
        fn starts(&mut self) -> Instant {
            let mut starts = self.now;
            loop {
                self.hears(starts);
                match self.commits.hold(true, Some(self.now), starts) {
                    FrameHold::Until(until) => starts = until,
                    hold => {
                        assert_eq!(hold, FrameHold::Free);
                        return starts;
                    }
                }
            }
        }

        /// The window's next frame starts, takes `work` and is taken: how long before its
        /// refresh it started.
        fn draws(&mut self, work: Duration) -> Duration {
            let starts = self.starts();
            self.commits.start_frame(false, starts);
            self.epoch += 1;
            self.commits.turns.sent(frame(self.epoch));
            self.commits_at(starts + work);
            self.seen - starts
        }

        /// The renderer draws something of its own, if it may.
        fn ticks(&mut self) -> bool {
            self.hears(self.now);
            let ticks = self.commits.tick_has_room(self.now, REFRESH);
            if ticks {
                self.commits_at(self.now);
            }
            ticks
        }

        /// The last frame is committed at that time, and the compositor takes it.
        fn commits_at(&mut self, at: Instant) {
            self.hears(at);
            let commit = self.commits.on_present(Some(frame(self.epoch)), true, at);
            while self.seen < at + self.taken_before {
                self.seen += REFRESH;
            }
            self.untold = commit.feedback;
            self.now = (self.seen.checked_sub(self.taken_before)).expect("the clock runs");
            self.commits.taken(commit.callback, self.now);
        }

        fn hears(&mut self, now: Instant) {
            if let Some(feedback) = self.untold.take_if(|_| self.seen <= now) {
                let _ = self.commits.seen(feedback, self.seen, self.period);
            }
        }
    }

    /// The compositor's answer to a commit of before the window hid says nothing of the
    /// window shown again.
    #[test]
    fn a_window_that_hid_forgets_its_commits() {
        let now = Instant::now();
        let mut commits = Commits::default();
        let before = commits.on_present(Some(frame(1)), true, now);
        commits.unmapped();
        assert!(!commits.taken(before.callback, now));
        let after = commits.on_present(Some(frame(2)), true, now);
        assert!(!commits.taken(before.callback, now));
        assert!(commits.taken(after.callback, now));
    }

    /// A window that draws one frame after another, each on the renderer's thread after its
    /// own, for a compositor whose display refreshes every [`REFRESH`]. Times are in
    /// microseconds.
    #[derive(Clone, Copy, Debug)]
    struct Scene {
        /// How long before the refresh of this number the compositor takes what that shows,
        /// and how much later the window's thread hears of it.
        taken: fn(u64) -> (u64, u64),
        /// How long after a refresh that thread hears which commit it showed.
        told: u64,
        /// What a frame takes on the window's thread, on the renderer's and on the GPU.
        work: [u64; 3],
        /// The GPU tells what it took.
        timed: bool,
    }

    impl Scene {
        /// How many of a thousand refreshes showed no new frame, how many frames were seen at
        /// another than the one they started for, and how old they were on average as they were
        /// seen, once the window had drawn for a few seconds. Something else wakes the window's
        /// thread every millisecond.
        fn runs(self) -> (u64, u64, u64) {
            enum Word {
                Taken(Callback),
                Seen(u64, u64),
            }
            /// A frame's commit that the compositor has not taken.
            struct Waits {
                started: u64,
                due: Option<Instant>,
                ready: u64,
                commit: Commit,
            }
            const PERIOD: u64 = 10_000;
            const MEASURED: std::ops::Range<u64> = 400..1400;

            let begin = Instant::now();
            let at = |time| begin + Duration::from_micros(time);
            let [built, drawn, on_gpu] = self.work;
            let mut commits = Commits::default();
            let mut words = Vec::new();
            // Since when the next frame is wanted, and when it is asked for again.
            let (mut wanted, mut asks) = (at(0), at(0));
            // The frame the window's thread draws and the renderer's, by when each started and
            // the refresh it is for.
            let (mut builds, mut draws, mut waits) = (None, None, None::<Waits>);
            let (mut epoch, mut shown, mut strayed, mut ages) = (0, 0, 0, 0);

            for now in (0..MEASURED.end * PERIOD).step_by(100) {
                let mut woken = now.is_multiple_of(1_000);
                let refresh = now / PERIOD + 1;
                let (before, late) = (self.taken)(refresh);
                if now + before == refresh * PERIOD
                    && let Some(taken) = waits.take_if(|waits| waits.ready <= now)
                {
                    if MEASURED.contains(&refresh) {
                        shown += 1;
                        strayed += u64::from(taken.due != Some(at(refresh * PERIOD)));
                        ages += refresh * PERIOD - taken.started;
                    }
                    words.push((now + late, Word::Taken(taken.commit.callback)));
                    let feedback = taken.commit.feedback.expect("asked");
                    let told = refresh * PERIOD + self.told;
                    words.push((told, Word::Seen(feedback, refresh * PERIOD)));
                }
                words.retain(|(heard, word)| {
                    if *heard > now {
                        return true;
                    }
                    woken = true;
                    match word {
                        Word::Taken(callback) => {
                            let _ = commits.taken(*callback, at(now));
                        }
                        Word::Seen(feedback, refreshed) => {
                            let _ = commits.seen(*feedback, at(*refreshed), Some(REFRESH));
                        }
                    }
                    false
                });
                if let Some((started, due)) =
                    draws.take_if(|(started, _)| *started + built + drawn <= now)
                {
                    let commit = commits.on_present(Some(frame(epoch)), true, at(now));
                    let ready = now + on_gpu;
                    let replaced = waits.replace(Waits {
                        started,
                        due,
                        ready,
                        commit,
                    });
                    assert!(replaced.is_none(), "a frame nobody saw: {self:?}");
                    if self.timed {
                        let took = Duration::from_micros(on_gpu);
                        let epoch = FrameEpoch::from_raw(epoch);
                        commits.turns.gpu(GpuFrameTime::new(epoch, took));
                    }
                }
                if let Some(frame_at) = builds.take_if(|(started, _)| *started + built <= now) {
                    commits.turns.sent(frame(epoch));
                    draws = Some(frame_at);
                    (wanted, asks) = (at(now), at(now));
                }
                if builds.is_none() && (woken || asks <= at(now)) {
                    match commits.hold(true, Some(wanted), at(now)) {
                        FrameHold::Until(until) => asks = until,
                        hold => {
                            assert_eq!(hold, FrameHold::Free);
                            assert_eq!(draws, None, "the renderer has a frame: {self:?}");
                            let start = commits.start_frame(false, at(now)).start;
                            epoch += 1;
                            builds = Some((now, start.and_then(|start| start.due)));
                        }
                    }
                }
            }
            (1000 - shown, strayed, ages / shown.max(1))
        }
    }

    /// Each refresh shows a new frame, which started before it by little more than its own time
    /// and that the compositor needs: whether that is a part of a refresh or a whole one, was
    /// longer a while ago, or is heard of late; whether or not the GPU tells its time; and
    /// though the window's thread asks for the next frame while the renderer has the last. One
    /// that the compositor takes much sooner now and then starts so where that is soon enough,
    /// and as late as ever where nothing is. Each is seen at the refresh it was started for.
    ///
    /// Red-check: have a frame on its way hold back none, and the next one starts beside it;
    /// keep the longest time the compositor ever needed, and the frames after it start as
    /// early; take the newest instead, and a frame after a callback heard late is late.
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -        committed.or_else(|| Some(self.turns.on_its_way_since()? + HOLD_GRACE))
    /// +        committed
    /// ```
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -            taken_before = before.max(taken_before * 15 / 16);
    /// +            taken_before = before.max(taken_before);
    /// ```
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -            taken_before = before.max(taken_before * 15 / 16);
    /// +            taken_before = before;
    /// ```
    #[test]
    fn each_refresh_shows_a_frame_that_started_late() {
        const PROMPT: u64 = 200;
        const LIGHT: [u64; 3] = [500, 300, 200];
        const WORK: [u64; 3] = [2_000, 1_000, 1_000];
        fn one_in(every: u64, refresh: u64, its: u64, others: u64) -> u64 {
            if refresh.is_multiple_of(every) {
                its
            } else {
                others
            }
        }
        let needs = |taken| Scene {
            taken,
            told: PROMPT,
            work: WORK,
            timed: true,
        };
        let untimed = |scene| Scene {
            timed: false,
            ..scene
        };
        // Each with the refreshes it may lose, and the time its compositor needs on average.
        let scenes = [
            (needs(|_| (2_000, 100)), 0, 2_000),
            (untimed(needs(|_| (2_000, 100))), 0, 2_000),
            (needs(|_| (5_000, 100)), 0, 5_000),
            (needs(|_| (9_900, 100)), 0, 9_900),
            (untimed(needs(|_| (9_900, 100))), 0, 9_900),
            (
                needs(|refresh| (if refresh < 200 { 8_000 } else { 2_000 }, 100)),
                0,
                2_000,
            ),
            (
                needs(|refresh| (5_000, one_in(7, refresh, 3_000, 100))),
                0,
                5_000,
            ),
            (
                Scene {
                    told: 7_000,
                    ..untimed(needs(|refresh| (5_000, one_in(7, refresh, 5_500, 100))))
                },
                5,
                5_000,
            ),
            (
                Scene {
                    work: LIGHT,
                    ..needs(|refresh| (2_000, one_in(7, refresh, 8_000, 100)))
                },
                0,
                2_000,
            ),
            (
                needs(|refresh| (one_in(50, refresh, 9_900, 2_000), 100)),
                20,
                9_900,
            ),
            (
                needs(|refresh| (one_in(20, refresh, 6_500, 2_000), 100)),
                3,
                6_500,
            ),
        ];
        for (index, (scene, most, needs)) in scenes.into_iter().enumerate() {
            let (lost, strayed, age) = scene.runs();
            assert!(lost <= most, "scene {index}: {lost} lost");
            assert!(strayed <= most, "scene {index}: {strayed} strayed");
            let least = scene.work.iter().sum::<u64>() + needs;
            assert!(age < least + 1_500, "scene {index}: {age} of {least}");
        }
    }

    /// A frame waits for the callback of the commit before it, for its grace at most, whether or
    /// not one is asked for; the grace doubles while none is answered. An older callback's
    /// answer lets no frame go while a newer one is out. A window that the compositor does not
    /// show gets none, however long it waits.
    /// Red-check: count no frame as given up, and each waits a second; take any answer for the
    /// newest commit's, and the frame starts though that is not taken.
    /// ```diff
    /// src/window/linux/wayland/frame.rs
    /// -            self.unanswered = self.unanswered.saturating_add(1);
    /// ```
    /// ```diff
    /// src/window/linux/wayland/frame.rs
    /// -            Some(out) if out.ticket <= ticket => self.out = None,
    /// +            Some(_) => self.out = None,
    /// ```
    #[test]
    fn a_frame_waits_for_the_callback_for_its_grace() {
        let start = Instant::now();
        let mut commits = Commits::default();
        let wanted = Some(start);
        assert_eq!(commits.hold(true, wanted, start), FrameHold::Free);
        let first = commits.on_present(Some(frame(1)), true, start);
        for wanted in [wanted, None] {
            let hold = commits.hold(true, wanted, start);
            assert_eq!(hold, FrameHold::Until(start + HOLD_GRACE), "{wanted:?}");
        }
        let now = start + HOLD_GRACE;
        assert_eq!(commits.hold(false, wanted, now), FrameHold::Compositor);
        assert_eq!(commits.hold(true, wanted, now), FrameHold::Free, "given up");
        commits.start_frame(false, now);
        let second = commits.on_present(Some(frame(2)), true, now);
        let hold = commits.hold(true, wanted, now);
        assert_eq!(hold, FrameHold::Until(now + grace(1)));
        commits.taken(first.callback, now);
        let hold = commits.hold(true, wanted, now);
        assert_eq!(hold, FrameHold::Until(now + HOLD_GRACE), "it answers again");
        commits.taken(second.callback, now);
        assert_eq!(commits.hold(true, wanted, now), FrameHold::Free);
    }

    /// A frame waits as long for one the renderer has and never commits, and starts at once
    /// where that ended without a commit.
    ///
    /// Red-check: wait for it without an end, and the window stands still.
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -        committed.or_else(|| Some(self.turns.on_its_way_since()? + HOLD_GRACE))
    /// +        committed.or_else(|| Some(self.turns.on_its_way_since()? + Duration::from_secs(3600)))
    /// ```
    #[test]
    fn a_frame_waits_for_one_that_is_not_committed_for_a_grace() {
        let start = Instant::now();
        let mut commits = Commits::default();
        commits.start_frame(false, start);
        commits.turns.sent(frame(1));
        for wanted in [Some(start), None] {
            let hold = commits.hold(true, wanted, start);
            assert_eq!(hold, FrameHold::Until(start + HOLD_GRACE), "{wanted:?}");
        }
        let hold = commits.hold(true, Some(start), start + HOLD_GRACE);
        assert_eq!(hold, FrameHold::Free, "given up");
        commits.turns.settled(Some(frame(1)));
        assert_eq!(commits.hold(true, Some(start), start), FrameHold::Free);
    }

    /// A commit that another replaced before a refresh was never seen, and names no frame.
    #[test]
    fn a_replaced_commit_shows_no_frame() {
        let now = Instant::now();
        let mut commits = Commits::default();
        let [first, second] = [1, 2].map(|epoch| {
            let commit = commits.on_present(Some(frame(epoch)), true, now);
            commits.taken(commit.callback, now);
            commit.feedback.expect("the compositor tells")
        });
        commits.discarded(first);
        let mut seen = |feedback| commits.seen(feedback, now, Some(ms(10)));
        assert_eq!(seen(first), None);
        assert_eq!(seen(second), Some(frame(2)));
    }

    /// A display of a variable rate has no refresh to aim at: a frame starts as soon as the
    /// compositor took the one before.
    #[test]
    fn a_frame_starts_at_once_for_a_display_of_a_variable_rate() {
        let mut window = SimulatedWindow::after(200, ms(3), ms(2), None);
        assert_eq!(window.starts(), window.now);
    }

    /// The renderer's own tick has the refreshes no frame of the window is for: none while the
    /// next one waits for its time, nor before the compositor took the commit before it, which
    /// it would replace; and the next frame waits until the compositor took the tick. A tick
    /// whose callback never comes is given up after its grace, and the animation goes on.
    ///
    /// Red-check: let a tick go beside a frame that waits, and the frame is a refresh late; keep
    /// waiting for the callback, and the animation stands still.
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -        if turn == Turn::Window || turn == Turn::TickOnceShown && waits() {
    /// +        if turn == Turn::TickOnceShown && waits() {
    /// ```
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -        self.callbacks.deliver(now);
    /// ```
    #[test]
    fn a_tick_leaves_the_refresh_to_a_frame_that_waits() {
        let mut window = SimulatedWindow::after(200, ms(3), ms(2), Some(REFRESH));
        assert!(!window.ticks(), "its last is not seen");
        let (commits, taken) = (&mut window.commits, window.now);
        let hold = commits.hold(true, Some(taken), taken);
        assert!(matches!(hold, FrameHold::Until(_)), "{hold:?}");
        assert!(!commits.tick_has_room(taken + REFRESH / 4, REFRESH));

        // The window's thread has been busy since.
        let now = taken + REFRESH * 3;
        assert!(commits.tick_has_room(now, REFRESH), "the animation goes on");
        let tick = commits.on_present(Some(frame(window.epoch)), true, now);
        let soon = now + REFRESH / 4;
        let has_room = commits.tick_has_room(soon, REFRESH);
        assert!(!has_room, "the compositor has not taken the one before");
        let hold = commits.hold(true, Some(now), soon);
        assert_eq!(hold, FrameHold::Until(now + HOLD_GRACE));
        assert!(commits.tick_has_room(now + HOLD_GRACE, REFRESH), "given up");
        commits.taken(tick.callback, soon);
        let hold = commits.hold(true, Some(now), soon);
        assert_ne!(hold, FrameHold::Until(now + HOLD_GRACE));
    }

    /// A frame that is drawn for longer than a refresh leaves the one before its own to a tick,
    /// but none where the compositor takes that for the frame's own refresh.
    ///
    /// Red-check: go by the refreshes alone, and the renderer draws a tick nobody sees while the
    /// frame waits for it.
    /// ```diff
    /// src/owner/frame_turns.rs
    /// -        if due.is_some_and(|due| now + before + interval < due) {
    /// +        if due.is_some_and(|due| now + interval < due) {
    /// ```
    #[test]
    fn a_tick_beside_a_frame_is_seen_before_it() {
        // How long the frame takes, how long before a refresh the compositor takes what that
        // shows, and when after the frame's start the tick asks.
        for (work, taken_before, asks, ticks) in [
            (16, 2, 1, true),
            (16, 2, 8, false),
            (16, 10, 1, true),
            (3, 10, 1, false),
        ] {
            let mut window = SimulatedWindow::after(1, ms(work), ms(taken_before), Some(REFRESH));
            // The frames after a rest say how long another one after a rest takes.
            for _ in 0..8 {
                window.now += REFRESH * 5;
                window.draws(ms(work));
            }
            window.now += REFRESH * 5;
            let starts = window.starts();
            window.commits.start_frame(false, starts);
            let has_room = window.commits.tick_has_room(starts + ms(asks), REFRESH);
            assert_eq!(has_room, ticks, "{work} ms, after {asks} ms");
        }
    }

    /// A frame that waits for its time leaves the refresh before its own to a tick.
    ///
    /// Red-check: tell the ticks nothing of when it is to be seen, and that refresh shows
    /// nothing new.
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -        self.turns.frame_asked(hold, self.lead.due(), now);
    /// +        self.turns.frame_asked(hold, None, now);
    /// ```
    #[test]
    fn a_tick_is_seen_while_a_frame_waits() {
        let mut window = SimulatedWindow::after(1, ms(16), ms(2), Some(REFRESH));
        for _ in 0..8 {
            window.now += REFRESH * 5;
            assert!(window.ticks());
            window.draws(ms(16));
        }
        window.now += REFRESH * 5;
        assert!(window.ticks());
        // The compositor took that right now, and the frame is seen two refreshes after it.
        let asks = window.now;
        let hold = window.commits.hold(true, Some(asks), asks);
        assert!(
            matches!(hold, FrameHold::Until(until) if until > asks),
            "{hold:?}"
        );
        assert!(window.commits.tick_has_room(asks + ms(1), REFRESH));
    }

    /// A commit is out of the chain once it was seen, though its callback is heard later: the
    /// frame it shows was not late.
    ///
    /// Red-check: count it as one that waits until then, and the frames after a few such start
    /// earlier for it.
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -        let shown = self.callbacks.gives_up_at().is_some()
    /// -            && (self.newest).is_some_and(|newest| newest.seen.is_some());
    /// +        let shown = false;
    /// ```
    #[test]
    fn a_callback_heard_after_its_refresh_makes_no_frame_late() {
        let mut window = SimulatedWindow::after(100, ms(3), ms(2), Some(REFRESH));
        let usual = window.draws(ms(3));
        for _ in 0..4 {
            // How long a frame took is told as the second one after it starts.
            for _ in 0..4 {
                window.draws(ms(3));
            }
            let starts = window.starts();
            window.commits.start_frame(false, starts);
            window.epoch += 1;
            let frame = frame(window.epoch);
            window.commits.turns.sent(frame);
            let commit = window.commits.on_present(Some(frame), true, starts + ms(3));
            window.seen += REFRESH;
            let feedback = commit.feedback.expect("asked");
            let _ = window.commits.seen(feedback, window.seen, window.period);
            let asks = window.seen + ms(3);
            let hold = window.commits.hold(true, Some(asks), asks);
            assert!(matches!(hold, FrameHold::Until(_)), "for the callback");
            window.now = asks + ms(1) / 2;
            window.commits.taken(commit.callback, window.now);
        }
        let leads = [(); 4].map(|()| window.draws(ms(3)));
        assert!(leads[3] < usual + REFRESH / 8, "{leads:?}, not {usual:?}");
    }

    /// A window's frames follow one another as the pace of its display and of the machine has
    /// them, which each frame starts with.
    #[test]
    fn a_frame_starts_with_the_pace_of_a_machine_that_saves_energy() {
        let period = REFRESH / 2;
        for saves in [false, true] {
            let mut window = SimulatedWindow::after(1, ms(1), ms(2), Some(period));
            let seen = window.seen;
            window.hears(seen);
            let frame_start = window.commits.start_frame(saves, seen);
            assert_eq!(
                (frame_start.pace, frame_start.paced),
                (Some(FramePace::of(period, saves)), true)
            );
        }
    }

    /// The renderer's ticks after a frame tell nothing of when that was seen: the frames after
    /// them start as late as those of a window without any.
    ///
    /// Red-check: take what the window last committed for its last frame, and each tick after
    /// one makes it a late one.
    /// ```diff
    /// src/window/linux/wayland/commits.rs
    /// -            drawn_between: self.turns.ticked(),
    /// +            drawn_between: false,
    /// ```
    #[test]
    fn ticks_teach_no_lateness() {
        let started = |ticks: bool| {
            let mut window = SimulatedWindow::after(100, ms(3), ms(2), Some(REFRESH));
            for _ in 0..40 {
                window.draws(ms(3));
                // The window's thread rests, and its renderer goes on or does not.
                for _ in 0..3 {
                    window.now += REFRESH;
                    assert!(!ticks || window.ticks(), "an animation of the renderer's");
                }
                window.now += REFRESH;
                window.draws(ms(3));
            }
            window.draws(ms(3))
        };
        assert_eq!(started(true), started(false));
    }
}
