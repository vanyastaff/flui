//! The screen of a scripted compositor that refreshes: some time before each refresh it takes
//! what the toplevel committed last and answers its frame callbacks, at the refresh it shows
//! that and says when (`wp_presentation`).

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use rustix::time::{ClockId, clock_gettime};
use wayland_protocols::wp::presentation_time::server::wp_presentation::{self, WpPresentation};
use wayland_protocols::wp::presentation_time::server::wp_presentation_feedback::{
    self, WpPresentationFeedback,
};
use wayland_server::protocol::wl_callback::WlCallback;
use wayland_server::{Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New};

use super::Compositor;

/// How the screen of a compositor refreshes ([`Offer::refreshes`](super::Offer::refreshes)).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refreshes {
    every: Duration,
    takes_before: Duration,
}

impl Refreshes {
    /// One refresh `every` so long, which shows what was committed until `takes_before` it.
    #[must_use]
    pub const fn new(every: Duration, takes_before: Duration) -> Self {
        Self {
            every,
            takes_before,
        }
    }
}

/// A buffer of the toplevel that the screen showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct DisplayedBuffer {
    /// Its number among those the toplevel committed
    /// ([`ClientActivity::frames`](super::ClientActivity::frames)), from 1.
    pub frame: u32,
    /// The refresh that showed it first.
    pub at: Instant,
}

/// What the toplevel committed.
#[derive(Default)]
pub(super) struct Commit {
    /// The number of the buffer it shows; 0 before the first.
    pub(super) frame: u32,
    pub(super) callbacks: Vec<WlCallback>,
    pub(super) feedbacks: Vec<WpPresentationFeedback>,
}

/// The screen, on the compositor's thread.
pub(super) struct Screen {
    refreshes: Refreshes,
    /// When the clock of the feedbacks read `started`.
    epoch: Instant,
    started: Duration,
    /// When it takes the next commit.
    takes_at: Instant,
    /// Committed since it took the last.
    newest: Option<Commit>,
    /// Taken, and shown at these refreshes, the earliest first.
    taken: VecDeque<(Instant, Commit)>,
    /// How many commits it showed.
    count: u64,
    /// The number of the last buffer it showed.
    showing: u32,
}

impl Screen {
    pub(super) fn new(refreshes: Refreshes) -> Self {
        let now = clock_gettime(ClockId::Monotonic);
        let started = Duration::new(
            u64::try_from(now.tv_sec).unwrap_or_default(),
            u32::try_from(now.tv_nsec).unwrap_or_default(),
        );
        let epoch = Instant::now();
        Self {
            refreshes,
            epoch,
            started,
            takes_at: epoch + refreshes.every,
            newest: None,
            taken: VecDeque::new(),
            count: 0,
            showing: 0,
        }
    }

    /// The toplevel's commit, which takes the place of one the screen has not taken yet.
    pub(super) fn commit(&mut self, mut commit: Commit) {
        if let Some(replaced) = self.newest.take() {
            for feedback in replaced.feedbacks {
                feedback.discarded();
            }
            // The callbacks of both are answered with the one that is shown.
            commit.callbacks.splice(0..0, replaced.callbacks);
        }
        self.newest = Some(commit);
    }

    /// When it next takes a commit or shows one.
    pub(super) fn next(&self) -> Instant {
        let shows = self.taken.front().map(|(at, _)| *at);
        shows.map_or(self.takes_at, |at| at.min(self.takes_at))
    }

    /// Do what is due by `now`: `time` stamps the callbacks, and `displayed_buffer` hears of each
    /// buffer once.
    pub(super) fn turn(
        &mut self,
        now: Instant,
        time: u32,
        mut displayed_buffer: impl FnMut(DisplayedBuffer),
    ) {
        while self.next() <= now {
            if let Some((at, _)) = self.taken.front()
                && *at <= self.takes_at
            {
                let at = *at;
                self.count += 1;
                if let Some((_, commit)) = self.taken.pop_front() {
                    self.shows(commit, at, &mut displayed_buffer);
                }
                continue;
            }
            if let Some(mut commit) = self.newest.take() {
                for callback in commit.callbacks.drain(..) {
                    callback.done(time);
                }
                let at = self.takes_at + self.refreshes.takes_before;
                self.taken.push_back((at, commit));
            }
            self.takes_at += self.refreshes.every;
        }
    }

    fn shows(
        &mut self,
        commit: Commit,
        at: Instant,
        displayed_buffer: &mut impl FnMut(DisplayedBuffer),
    ) {
        let stamp = self.started + at.saturating_duration_since(self.epoch);
        let seconds = stamp.as_secs();
        let refresh = u32::try_from(self.refreshes.every.as_nanos()).unwrap_or_default();
        for feedback in commit.feedbacks {
            feedback.presented(
                high(seconds),
                low(seconds),
                stamp.subsec_nanos(),
                refresh,
                high(self.count),
                low(self.count),
                wp_presentation_feedback::Kind::Vsync,
            );
        }
        if commit.frame > self.showing {
            self.showing = commit.frame;
            displayed_buffer(DisplayedBuffer {
                frame: commit.frame,
                at,
            });
        }
    }
}

/// The upper half of a number the protocol sends in two.
const fn high(number: u64) -> u32 {
    (number >> 32) as u32
}

/// The lower half.
#[expect(
    clippy::cast_possible_truncation,
    reason = "the other half is sent beside it"
)]
const fn low(number: u64) -> u32 {
    number as u32
}

impl GlobalDispatch<WpPresentation, ()> for Compositor {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WpPresentation>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let presentation = data_init.init(resource, ());
        presentation.clock_id(ClockId::Monotonic as u32);
    }
}

impl Dispatch<WpPresentation, ()> for Compositor {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &WpPresentation,
        request: wp_presentation::Request,
        (): &(),
        _: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let wp_presentation::Request::Feedback { surface, callback } = request {
            let feedback = data_init.init(callback, ());
            if let Some(held) = state.surface_mut(&surface) {
                held.feedbacks.push(feedback);
            }
        }
    }
}

impl Dispatch<WpPresentationFeedback, ()> for Compositor {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WpPresentationFeedback,
        _: wp_presentation_feedback::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}
