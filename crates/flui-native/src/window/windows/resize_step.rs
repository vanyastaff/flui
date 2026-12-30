//! The pure half of a step of a live resize (ADR-0523): which size a drag is about to give the
//! window, and when the frame of that size may be shown beside it.
//!
//! The rules take plain values, so every host runs their tests; `live_resize` reads the window
//! and the desktop.

#![forbid(unsafe_code)]
// Elsewhere than on Windows this module is compiled for its tests alone.
#![cfg_attr(
    not(windows),
    allow(
        dead_code,
        reason = "off Windows the rules are compiled for their tests"
    )
)]

use std::time::Duration;

use flui_foundation::geometry::Size;

use super::chrome::Edges;
use super::frame_timing::RefreshTiming;

/// How long before a refresh of the display a frame is presented at the latest for the desktop to
/// show it at that refresh, with the size its window takes right after. The size alone needs about
/// one millisecond, the present nearly three: at 144 Hz one frame in 43 of the desktop had content of
/// another size than its window with 2 ms here, and one in 3940 with 3 (ADR-0523, Confirmation).
const BEFORE_REFRESH: Duration = Duration::from_millis(3);

/// How long after a refresh a frame that missed the last moment before it is presented: the
/// desktop may still be composing for that refresh, and would show the window's size without it.
const AFTER_REFRESH: Duration = Duration::from_millis(1);

/// How long a frame drawn for its window's next size waits before it is presented, so that the
/// desktop shows it and the window of that size at one refresh. `None`: it is presented now.
///
/// The wait is at most [`BEFORE_REFRESH`] and [`AFTER_REFRESH`] together. Of a refresh too short for
/// both they take five and two eighths, so that each has a time to present in: a step whose frame is
/// done early in one waits for no other.
fn until_shown_with_size(timing: RefreshTiming) -> Option<Duration> {
    let RefreshTiming {
        since_refresh: since,
        until_refresh: until,
        period,
    } = timing;
    let eighth = period / 8;
    let (before, after) = (
        BEFORE_REFRESH.min(eighth * 5),
        AFTER_REFRESH.min(eighth * 2),
    );
    let wait = if since < after {
        after.saturating_sub(since)
    } else if until < before {
        until + after
    } else {
        return None;
    };
    Some(wait)
}

/// How long such a frame waits on the window's own display, whose refreshes its swap chain
/// tells of. One that told of none lately is taken to be shown at the `desktop`'s, which it is on the
/// only display or on one of the same rate, and where neither knows of a refresh nothing is waited
/// for.
pub(super) fn time_to_show(
    own: Option<RefreshTiming>,
    desktop: impl FnOnce() -> Option<RefreshTiming>,
) -> Option<Duration> {
    own.or_else(desktop).and_then(until_shown_with_size)
}

/// A rectangle a drag is about to give the window, in pixels of the desktop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ComingSize {
    pub(super) window: Edges,
    /// The client size the window has there.
    pub(super) client: Size<i32>,
}

/// What is known of the next size of a window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum NextSize {
    /// Nothing: no drag proposed one since the window took its last.
    #[default]
    Unknown,
    /// The window is about to take this one, and its frame is drawn: whoever reads the window
    /// meanwhile reads it.
    Coming(ComingSize),
    /// This drag does not give the window the sizes it proposes, so its frames are drawn after the
    /// window takes a size: the user has the desktop show an outline while a window is dragged, or a
    /// proposal did not come, as where a program changes what the window is given.
    Refused,
}

impl NextSize {
    /// A drag starts, over a desktop that shows the window's contents meanwhile, or an outline:
    /// then the window has its next size once the drag ends.
    pub(super) const fn of_drag(shows_contents: bool) -> Self {
        if shows_contents {
            Self::Unknown
        } else {
            Self::Refused
        }
    }

    /// The drag proposes `next`.
    pub(super) const fn proposed(self, next: ComingSize) -> Self {
        match self {
            Self::Unknown => Self::Coming(next),
            Self::Coming(_) | Self::Refused => Self::Refused,
        }
    }

    /// The window took the client size `client`: what is known now, and whether the frame of that
    /// size is drawn already.
    pub(super) fn taken(self, client: Size<i32>) -> (Self, bool) {
        match self {
            Self::Coming(coming) if coming.client == client => (Self::Unknown, true),
            Self::Coming(_) | Self::Refused => (Self::Refused, false),
            Self::Unknown => (Self::Unknown, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: fn(u64) -> Duration = Duration::from_micros;

    fn wait(since: u64, until: u64) -> Option<Duration> {
        wait_on_a_display(since + until, since, until)
    }

    fn wait_on_a_display(period: u64, since: u64, until: u64) -> Option<Duration> {
        until_shown_with_size(RefreshTiming {
            since_refresh: US(since),
            until_refresh: US(until),
            period: US(period),
        })
    }

    /// A frame is presented where the desktop shows it and the window's size at one refresh: not
    /// right after a refresh, nor in the last moment before one.
    ///
    /// Red-check: leave out either end, and a frame there is shown without its size or the size
    /// without its frame.
    /// ```diff
    /// src/window/windows/resize_step.rs
    /// -    let wait = if since < after {
    /// +    let wait = if false {
    /// ```
    /// ```diff
    /// src/window/windows/resize_step.rs
    /// -    } else if until < before {
    /// +    } else if false {
    /// ```
    #[test]
    fn a_frame_and_its_size_fall_between_two_refreshes() {
        // 144 Hz: 6.94 ms.
        assert_eq!(wait(0, 6940), Some(US(1000)));
        assert_eq!(wait(400, 6540), Some(US(600)));
        assert_eq!(wait(1000, 5940), None);
        assert_eq!(wait(3940, 3000), None);
        assert_eq!(wait(3941, 2999), Some(US(3999)));
        assert_eq!(wait(6900, 40), Some(US(1040)));
    }

    /// A refresh too short for both ends leaves a part of it between them all the same: a
    /// frame that is done early in one is presented there, whatever the rate.
    ///
    /// Red-check: keep either end whole, and a step at 360 Hz waits for the next refresh each time,
    /// so the drag gets one size in two.
    /// ```diff
    /// src/window/windows/resize_step.rs
    /// -        BEFORE_REFRESH.min(eighth * 5),
    /// +        BEFORE_REFRESH,
    /// ```
    /// ```diff
    /// src/window/windows/resize_step.rs
    /// -        AFTER_REFRESH.min(eighth * 2),
    /// +        AFTER_REFRESH,
    /// ```
    #[test]
    fn a_fast_display_leaves_a_time_to_present_in_each_refresh() {
        // 240 Hz: 4.16 ms, where 1 ms after one and 2.6 ms before the next.
        assert_eq!(wait(900, 3260), Some(US(100)));
        assert_eq!(wait(1100, 3060), None);
        assert_eq!(wait(1560, 2600), None);
        assert_eq!(wait(1561, 2599), Some(US(3599)));
        // 360 and 500 Hz.
        for period in [2776, 2000] {
            let eighth = period / 8;
            assert_eq!(wait(0, period), Some(US(2 * eighth)), "{period}");
            assert_eq!(wait(2 * eighth, 6 * eighth), None, "{period}");
            assert_eq!(wait(3 * eighth, 5 * eighth), None, "{period}");
            let late = wait(4 * eighth, 4 * eighth);
            assert_eq!(late, Some(US(6 * eighth)), "{period}");
        }
    }

    /// The window's own display decides, and the desktop's clock where its chain told nothing.
    ///
    /// Red-check: ask the desktop first, and a window on a second display is presented by the
    /// refreshes of the first.
    /// ```diff
    /// src/window/windows/resize_step.rs
    /// -    own.or_else(desktop).and_then(until_shown_with_size)
    /// +    desktop().or(own).and_then(until_shown_with_size)
    /// ```
    #[test]
    fn the_windows_own_display_says_when_a_frame_is_shown() {
        let timing = |since| {
            Some(RefreshTiming {
                since_refresh: US(since),
                until_refresh: US(6940 - since),
                period: US(6940),
            })
        };
        let desktop = || timing(600);
        assert_eq!(time_to_show(timing(200), desktop), Some(US(800)));
        assert_eq!(time_to_show(timing(2000), desktop), None);
        assert_eq!(time_to_show(None, desktop), Some(US(400)));
        assert_eq!(time_to_show(None, || None), None, "nothing to wait for");
    }

    /// A display that has not refreshed for a while is presented to at once, up to the last moment
    /// before the refresh its grid has next.
    ///
    /// Red-check: take the time since its last refresh for a part of the period, and no moment
    /// of a fast one is early enough.
    /// ```diff
    /// src/window/windows/resize_step.rs
    ///      } = timing;
    /// -    let eighth = period / 8;
    /// +    let eighth = (since + until) / 8;
    /// ```
    #[test]
    fn a_silent_display_holds_a_frame_no_longer() {
        assert_eq!(wait_on_a_display(6940, 900_000, 4000), None);
        assert_eq!(wait_on_a_display(6940, 900_000, 1000), Some(US(2000)));
        assert_eq!(wait_on_a_display(2776, 900_000, 1735), None);
        assert_eq!(wait_on_a_display(2776, 900_000, 1000), Some(US(1694)));
    }

    fn coming(width: i32) -> ComingSize {
        ComingSize {
            window: Edges {
                left: 0,
                top: 0,
                right: width + 16,
                bottom: 340,
            },
            client: Size::new(width, 300),
        }
    }

    /// Each size a drag proposes and the window takes is drawn ahead.
    #[test]
    fn a_size_that_comes_is_drawn_once() {
        let mut next = NextSize::default();
        for width in [400, 410, 420] {
            next = next.proposed(coming(width));
            assert_eq!(next, NextSize::Coming(coming(width)));
            let drawn;
            (next, drawn) = next.taken(Size::new(width, 300));
            assert!(drawn);
            assert_eq!(next, NextSize::Unknown);
        }
        assert_eq!(
            next.taken(Size::new(500, 300)),
            (NextSize::Unknown, false),
            "a size nobody proposed"
        );
    }

    /// A drag that shows an outline proposes sizes the window does not take.
    #[test]
    fn a_drag_that_shows_an_outline_draws_no_size_ahead() {
        assert_eq!(NextSize::of_drag(true), NextSize::Unknown);
        let outline = NextSize::of_drag(false);
        assert_eq!(outline.proposed(coming(400)), NextSize::Refused);
    }

    /// A size that did not come, or came as another, ends the drawing ahead for the drag.
    ///
    /// Red-check: propose the next one all the same, and a window whose drag shows an outline is
    /// drawn for sizes it never has; each step of a drag that ends in other sizes is drawn twice.
    /// ```diff
    /// src/window/windows/resize_step.rs
    /// -            Self::Coming(_) | Self::Refused => Self::Refused,
    /// +            Self::Coming(_) | Self::Refused => Self::Coming(next),
    /// ```
    #[test]
    fn a_size_that_does_not_come_is_the_last_drawn_ahead() {
        let proposed = NextSize::Unknown.proposed(coming(400));
        let another = proposed.taken(Size::new(390, 300));
        assert_eq!(another, (NextSize::Refused, false));
        let refused = proposed.proposed(coming(410));
        assert_eq!(refused, NextSize::Refused);
        assert_eq!(refused.proposed(coming(420)), NextSize::Refused);
        assert_eq!(
            refused.taken(Size::new(420, 300)),
            (NextSize::Refused, false)
        );
    }
}
