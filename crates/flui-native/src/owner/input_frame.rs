//! When the frame an input asks for runs, on a host whose vsync source stops while no frame is
//! asked for (iOS's `CADisplayLink`, Android's choreographer): at once, in the input's turn, unless
//! a frame started less than one refresh period ago, so the touch is shown by the next refresh
//! and no second frame aims at a refresh another frame already aims at (ADR-0426).
//!
//! All times are on the host's own monotonic clock, as offsets from its origin.

#![forbid(unsafe_code)]

use std::time::Duration;

/// Where the frame an input asked for runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum InputFrame {
    /// Now, in the input's turn, requested with the reading (`frame_request_now`).
    Now,
    /// At the vsync source's next tick, as any other frame.
    NextVsync,
}

impl InputFrame {
    /// The frame an input asks for at `now`, after the window's last frame started at
    /// `last_frame`, on a display refreshing every `period`. An unknown period (no tick seen
    /// yet) leaves the frame to the tick; a window that delivered no frame yet runs it now.
    #[must_use]
    pub(crate) fn decide(
        last_frame: Option<Duration>,
        period: Option<Duration>,
        now: Duration,
    ) -> Self {
        let Some(period) = period.filter(|period| !period.is_zero()) else {
            return Self::NextVsync;
        };
        match last_frame {
            Some(last) if now.saturating_sub(last) < period => Self::NextVsync,
            _ => Self::Now,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::InputFrame;

    #[test]
    fn an_input_frame_runs_now_unless_a_frame_ran_within_a_period() {
        let ms = Duration::from_millis;
        let period = Some(ms(16));
        // (case, last frame, period, now, answer)
        type Row = (
            &'static str,
            Option<Duration>,
            Option<Duration>,
            Duration,
            InputFrame,
        );
        let rows: &[Row] = &[
            ("no frame yet", None, period, ms(5), InputFrame::Now),
            (
                "a frame a period ago",
                Some(ms(100)),
                period,
                ms(116),
                InputFrame::Now,
            ),
            (
                "a frame long ago",
                Some(ms(100)),
                period,
                ms(900),
                InputFrame::Now,
            ),
            (
                "a frame just under a period ago",
                Some(ms(100)),
                period,
                ms(115),
                InputFrame::NextVsync,
            ),
            (
                "a frame this instant",
                Some(ms(100)),
                period,
                ms(100),
                InputFrame::NextVsync,
            ),
            (
                "a frame stamped after the reading",
                Some(ms(120)),
                period,
                ms(100),
                InputFrame::NextVsync,
            ),
            (
                "no period known",
                Some(ms(100)),
                None,
                ms(900),
                InputFrame::NextVsync,
            ),
            (
                "no period known, no frame yet",
                None,
                None,
                ms(900),
                InputFrame::NextVsync,
            ),
            (
                "a zero period",
                None,
                Some(Duration::ZERO),
                ms(900),
                InputFrame::NextVsync,
            ),
        ];
        for &(case, last_frame, period, now, answer) in rows {
            assert_eq!(
                InputFrame::decide(last_frame, period, now),
                answer,
                "{case}"
            );
        }
    }
}
