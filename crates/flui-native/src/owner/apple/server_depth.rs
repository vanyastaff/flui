//! How many refreshes ahead the window server takes a frame.
//!
//! A present goes to the window server at a refresh, and is seen one refresh later. After a
//! hitch of its own the server may show each frame two refreshes after it took it, for the rest
//! of the run: a Mac did so in half the runs of one window, measured on macOS 27 at 100 Hz. The
//! drawable comes back as before; the picture waits in the server. Nothing tells of the change,
//! but Metal says when each frame was shown, which leaves one answer for most of them. A lead
//! that learned it from late frames alone ([`FrameLead`]) would lose one for each step it tries.
//!
//! [`FrameLead`]: crate::owner::frame_lead::FrameLead

#![forbid(unsafe_code)]

use std::time::Duration;

use web_time::Instant;

/// A present that was shown.
#[derive(Debug, Clone, Copy)]
pub(super) struct ShownPresent {
    /// Between which times its frame was done on the GPU, by how long others took there.
    pub(super) done: [Instant; 2],
    pub(super) at: Instant,
    /// When the display showed the present before it.
    pub(super) before: Option<Instant>,
}

/// How many refreshes after it took a present the window server shows it.
#[derive(Debug, Clone, Copy)]
pub(super) struct ServerDepth {
    refreshes: u32,
    /// How many presents were shown since one was shown later than `refreshes` allows, where
    /// that still counts.
    later: Option<u32>,
    /// How many presents were shown since `refreshes` changed.
    since: u32,
    /// After how many of them a depth that is not the least is given up for a try.
    wait: u32,
    /// The present depth is such a try.
    tries: bool,
    /// The refresh before that of the last present showed nothing new.
    was_free: bool,
}

impl Default for ServerDepth {
    fn default() -> Self {
        Self {
            refreshes: Self::LEAST,
            later: None,
            since: 0,
            wait: Self::TRIES,
            tries: false,
            was_free: false,
        }
    }
}

impl ServerDepth {
    const LEAST: u32 = 1;
    /// The layer has three drawables, of which the server holds one: no window sends frames
    /// further ahead.
    const MOST: u32 = 2;
    /// Among how many presents two have to say so before the depth grows: one is late as well
    /// where the server was busy. A try that none of so many was late for is none any more.
    const NEAR: u32 = 64;
    /// After how many presents less is tried at the soonest, which costs a refresh or two where
    /// it is not enough, and at the latest.
    const TRIES: u32 = 512;
    const RARELY: u32 = 8192;

    pub(super) fn refreshes(self) -> u32 {
        self.refreshes
    }

    /// The display, which refreshes every `period`, showed `present`.
    ///
    /// The server took it at a refresh with its frame done. So it holds a present for no longer
    /// than from the frame's end until it is seen; and where the refresh before that one showed
    /// nothing new, it holds one for longer than from the frame's end until then.
    pub(super) fn shown(&mut self, present: ShownPresent, period: Duration) {
        self.since = self.since.saturating_add(1);
        self.later = (self.later.map(|ago| ago + 1)).filter(|ago| *ago < Self::NEAR);
        let whole = |span: Duration| {
            u32::try_from(span.as_nanos() / period.as_nanos().max(1)).unwrap_or(u32::MAX)
        };
        let [longest, shortest] =
            (present.done).map(|done| present.at.saturating_duration_since(done));
        let most = whole(longest + period / 4).clamp(Self::LEAST, Self::MOST);
        let least = whole(shortest.saturating_sub(period / 16));
        let is_free = (present.before)
            .is_some_and(|before| present.at.saturating_duration_since(before) > period * 3 / 2);
        // A display that shows a present at every second refresh runs slower than it says, and
        // one held for longer than any depth waited for something else, as behind another window.
        let is_later =
            is_free && !self.was_free && (self.refreshes + 1..=Self::MOST).contains(&least);
        self.was_free = is_free;
        if is_later {
            if self.tries {
                self.wait = (self.wait * 2).min(Self::RARELY);
            }
            if self.tries || self.later.replace(0).is_some() {
                self.set_refreshes(least);
            }
        } else if most < self.refreshes {
            self.wait = Self::TRIES;
            self.set_refreshes(most);
        } else if most == self.refreshes {
            self.later = None;
        }
        if self.tries && (most == self.refreshes && !is_later || self.since >= Self::NEAR) {
            // The try is good.
            self.wait = Self::TRIES;
            self.tries = false;
        }
        if self.refreshes > Self::LEAST && self.since >= self.wait {
            self.set_refreshes(self.refreshes - 1);
            self.tries = true;
        }
    }

    fn set_refreshes(&mut self, refreshes: u32) {
        (self.refreshes, self.later, self.since) = (refreshes, None, 0);
        self.tries = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: Duration = Duration::from_millis(10);

    /// A display that shows presents, one after another.
    struct Display {
        now: Instant,
        depth: ServerDepth,
    }

    impl Display {
        fn new() -> Self {
            Self {
                now: Instant::now(),
                depth: ServerDepth::default(),
            }
        }

        /// It shows a present `after` milliseconds since the last one whose frame was done
        /// `held` microseconds before.
        fn shows(&mut self, held: u64, after: u64) -> u32 {
            self.shows_between([held; 2], after)
        }

        /// The same of one whose frame was done `held` microseconds before at the soonest and
        /// at the latest.
        fn shows_between(&mut self, held: [u64; 2], after: u64) -> u32 {
            let before = self.now;
            let at = before + Duration::from_millis(after);
            self.now = at;
            let ago = |micros| at.checked_sub(Duration::from_micros(micros));
            let present = ShownPresent {
                done: held.map(|held| ago(held).expect("a clock that ran")),
                at,
                before: Some(before),
            };
            self.depth.shown(present, PERIOD);
            self.depth.refreshes()
        }
    }

    /// What one present says of the server: held for less than two refreshes, it was taken one
    /// before it was seen. Held for two or more with the refresh before free, it was taken two
    /// before, which two have to say with none between them that says otherwise; one that
    /// waited behind another, or for longer than any depth has it, says nothing, and neither
    /// does a display that shows a new frame at every second refresh.
    ///
    /// Red-check: take the word of one late present.
    /// ```diff
    /// src/owner/apple/server_depth.rs
    /// -            if self.tries || self.later.replace(0).is_some() {
    /// +            if true {
    /// ```
    /// Or of one that waited behind another.
    /// ```diff
    /// src/owner/apple/server_depth.rs
    /// -            is_free && !self.was_free && (self.refreshes + 1..=Self::MOST).contains(&least);
    /// +            !self.was_free && (self.refreshes + 1..=Self::MOST).contains(&least);
    /// ```
    /// Or of one after another on a display that runs at half its rate.
    /// ```diff
    /// src/owner/apple/server_depth.rs
    /// -            is_free && !self.was_free && (self.refreshes + 1..=Self::MOST).contains(&least);
    /// +            is_free && (self.refreshes + 1..=Self::MOST).contains(&least);
    /// ```
    #[test]
    fn the_depth_is_what_the_presents_shown_leave_open() {
        let (free, behind) = (20, 10);
        let late = (28_500, free);
        let cases: [(&[(u64, u64)], u32); 9] = [
            (&[(11_000, behind), (11_000, behind)], 1),
            (&[late, (37_800, behind), late], 2),
            (&[late, (28_500, behind)], 1),
            (&[late, (11_000, behind), late], 1),
            (&[late, late, late, late], 1),
            (&[(28_500, behind), (28_500, behind)], 1),
            (&[(38_200, free), (38_200, behind), (38_200, free)], 1),
            (&[(20_300, free), (20_300, behind), (20_300, free)], 1),
            (&[late, (28_500, behind), late, (11_000, behind)], 1),
        ];
        for (shown, depth) in cases {
            let mut display = Display::new();
            let last = shown
                .iter()
                .map(|&(held, after)| display.shows(held, after))
                .last();
            assert_eq!(last, Some(depth), "{shown:?}");
        }
    }

    /// A display over a server that needs two refreshes.
    fn slow() -> Display {
        let mut display = Display::new();
        display.shows(28_500, 20);
        display.shows(28_500, 10);
        assert_eq!(display.shows(28_500, 20), 2);
        display
    }

    /// The end of a frame is known by how long others took: the depth grows by the latest it
    /// may have been, and shrinks by the soonest.
    ///
    /// Red-check: judge both by one, and a frame that took the GPU longer than those after it
    /// moves the depth.
    /// ```diff
    /// src/owner/apple/server_depth.rs
    /// -        let least = whole(shortest.saturating_sub(period / 16));
    /// +        let least = whole(longest.saturating_sub(period / 16));
    /// ```
    #[test]
    fn a_frame_whose_end_is_not_known_moves_nothing() {
        let mut display = slow();
        assert_eq!(display.shows_between([21_000, 15_000], 10), 2);
        assert_eq!(display.shows_between([17_000, 11_000], 10), 1);
        display.shows_between([24_000, 18_000], 20);
        display.shows_between([24_000, 18_000], 10);
        assert_eq!(display.shows_between([24_000, 18_000], 20), 1);
    }

    /// Two late presents with many between them are two hitches, and a try that many presents
    /// were in time for is over: a hitch after it is not its failure.
    ///
    /// Red-check: count the late ones for as long as none is in time for certain.
    /// ```diff
    /// src/owner/apple/server_depth.rs
    /// -        self.later = (self.later.map(|ago| ago + 1)).filter(|ago| *ago < Self::NEAR);
    /// +        self.later = self.later.map(|ago| ago + 1);
    /// ```
    #[test]
    fn a_hitch_long_ago_says_nothing_of_the_server() {
        let mut display = Display::new();
        for _ in 0..4 {
            assert_eq!(display.shows(28_500, 20), 1);
            for _ in 0..64 {
                assert_eq!(display.shows(18_500, 10), 1);
            }
        }
        let mut display = slow();
        for _ in 0..512 {
            display.shows(21_000, 10);
        }
        for _ in 0..64 {
            assert_eq!(display.shows(18_500, 10), 1, "a try");
        }
        assert_eq!(display.shows(28_500, 20), 1, "one hitch");
    }

    /// Less is tried after 512 presents, and where one of them is late for that, the next try
    /// comes after twice as many.
    #[test]
    fn less_is_tried_ever_more_rarely() {
        let mut display = slow();
        for wait in [512, 1024, 2048, 4096, 8192, 8192] {
            for _ in 1..wait {
                assert_eq!(display.shows(21_000, 10), 2, "of {wait}");
            }
            assert_eq!(display.shows(21_000, 10), 1, "after {wait}");
            assert_eq!(display.shows(20_800, 20), 2, "it was late");
        }
        for _ in 0..8191 {
            display.shows(21_000, 10);
        }
        assert_eq!(display.shows(21_000, 10), 1);
        assert_eq!(display.shows(11_000, 10), 1, "in time");
        display.shows(28_500, 20);
        display.shows(28_500, 10);
        assert_eq!(display.shows(28_500, 20), 2);
        for _ in 1..512 {
            display.shows(21_000, 10);
        }
        assert_eq!(display.shows(21_000, 10), 1, "the wait is short again");
    }
}
