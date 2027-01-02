//! Where a viewport's content stands while a run scrolls it, for layout and the raster side alike.

use flui_foundation::geometry::{DevicePixelRatio, snap_device};

use super::{PathTrack, TrackTime};

/// The ends of a viewport's scroll range. The end of the content is the one position laid out off
/// the device grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScrollRange {
    min: f64,
    max: f64,
}

impl ScrollRange {
    /// The range of a viewport that has published none: every position is within it.
    pub const UNKNOWN: Self = Self {
        min: f64::NEG_INFINITY,
        max: f64::INFINITY,
    };

    /// The range from `min` to `max`.
    #[must_use]
    pub const fn new(min: f64, max: f64) -> Self {
        Self { min, max }
    }

    /// The start of the content.
    #[must_use]
    pub const fn min(self) -> f64 {
        self.min
    }

    /// The end of the content.
    #[must_use]
    pub const fn max(self) -> f64 {
        self.max
    }

    /// Where a viewport lays out its content for an offset of `pixels`: at the nearest whole
    /// device pixel of `ratio`, so that content moves by whole device pixels while it scrolls
    /// (ADR-0425 §6). An offset at an end stays there, so that the last row meets the viewport's
    /// end, and no other crosses an end the snap would carry it over, from within or from past it.
    #[must_use]
    pub fn layout_pixels(self, pixels: f64, ratio: DevicePixelRatio) -> f64 {
        if pixels == self.min || pixels == self.max {
            return pixels;
        }
        let snapped = ratio.from_device_px(snap_device(ratio.to_device_px(pixels)));
        if pixels < self.min {
            snapped.min(self.min)
        } else if pixels > self.max {
            snapped.max(self.max)
        } else {
            snapped.max(self.min).min(self.max)
        }
    }
}

/// Where the content of a viewport stands along the path of a run (ADR-0639 §3): at each time where
/// a layout of that time would put it, as far as the rows are there to be shown.
///
/// Unlike another track it has no value it comes to rest at: past the end of the path the content
/// stays where the path led, and at [`TrackTime::REST`] it stands where it was laid out.
#[derive(Debug, Clone, PartialEq)]
pub struct ScrollTrack {
    path: PathTrack,
    offset: f64,
    laid_out: f64,
    range: ScrollRange,
    ratio: DevicePixelRatio,
    rows: (f64, f64),
}

impl ScrollTrack {
    /// Content laid out for `offset`, which goes on along `path` in a viewport of `range` and
    /// `ratio`. `rows` are the least and the greatest offset its rows are there for.
    #[must_use]
    pub fn new(
        path: PathTrack,
        offset: f64,
        range: ScrollRange,
        ratio: DevicePixelRatio,
        rows: (f64, f64),
    ) -> Self {
        Self {
            path,
            offset,
            laid_out: range.layout_pixels(offset, ratio),
            range,
            ratio,
            rows: (rows.0.min(offset), rows.1.max(offset)),
        }
    }

    /// The offset the content is shown for at `at`, before it is snapped.
    #[must_use]
    pub fn offset_at(&self, at: TrackTime) -> f64 {
        let (least, most) = self.rows;
        (self.offset + self.path.gone_at(at)).max(least).min(most)
    }

    /// How far the content stands at `at` from where it was laid out, along the scroll offset.
    #[must_use]
    pub fn moved_at(&self, at: TrackTime) -> f64 {
        if at == TrackTime::REST {
            return 0.0;
        }
        self.range.layout_pixels(self.offset_at(at), self.ratio) - self.laid_out
    }

    /// Whether the window has gone ahead of the tree at `at`, so that what starts from where the
    /// content is shown has to ask the path. Where the tree makes a frame at each interval, one may
    /// take as long as two in time; where it makes none yet, the window is ahead from its next refresh
    /// on.
    #[must_use]
    pub fn is_ahead_at(&self, at: TrackTime) -> bool {
        let (start, interval) = (self.path.start(), self.path.interval());
        let refresh = start.saturating_add(interval);
        let sleeps = (self.next_frame_at()).is_some_and(|wanted| wanted > refresh);
        let ahead_from = if sleeps {
            refresh
        } else {
            refresh.saturating_add(interval)
        };
        at != TrackTime::REST && at >= ahead_from
    }

    /// Whether the content stands at `at` elsewhere than the tree laid it out, since the window
    /// [is ahead](Self::is_ahead_at) of it.
    #[must_use]
    pub fn strays_at(&self, at: TrackTime) -> bool {
        self.is_ahead_at(at) && self.moved_at(at) != 0.0
    }

    /// When the tree is to make the next frame of a run that has its frames
    /// [on demand](PathTrack::with_frames_on_demand); `None` for one that has one at each interval.
    ///
    /// The window shows the content by itself until then, and a freeze of the UI thread for the spare
    /// time of the path, begun at the last moment before the frame, would not stop it: the time is that
    /// and an interval before the rows that are there end, or the path does. A path that comes to rest
    /// over its rows serves until it does. Where there is less time than that, it is the
    /// [start](PathTrack::start) of the path.
    #[must_use]
    pub fn next_frame_at(&self) -> Option<TrackTime> {
        let ahead = self.path.spare()?.saturating_add(self.path.interval());
        let (least, most) = self.rows;
        let ends = match (self.path).stays_until(least - self.offset, most - self.offset) {
            Some(held) => held,
            None if self.path.comes_to_rest() => return Some(self.path.settles_at()),
            None => self.path.settles_at(),
        };
        let ahead = u64::try_from(ahead.as_nanos()).unwrap_or(u64::MAX);
        Some(TrackTime(ends.0.saturating_sub(ahead)).max(self.path.start()))
    }

    /// The least and the greatest [`moved_at`](Self::moved_at) answers, and no less than they are.
    #[must_use]
    pub fn extent(&self) -> (f64, f64) {
        let ((back, on), (least, most)) = (self.path.extent(), self.rows);
        let pixel = self
            .ratio
            .from_device_px(flui_foundation::geometry::DeviceCoord::from_raw(1.0));
        (
            (self.offset + back).max(least) - self.laid_out - pixel,
            (self.offset + on).min(most) - self.laid_out + pixel,
        )
    }

    /// The way the content goes.
    #[must_use]
    pub const fn path(&self) -> &PathTrack {
        &self.path
    }

    /// The nearest whole device pixel to `length`.
    pub(crate) fn snapped(&self, length: f64) -> f64 {
        (self.ratio).from_device_px(snap_device(self.ratio.to_device_px(length)))
    }
}

/// How far the content may scroll, from where it is laid out, while something in it keeps its place
/// in the window; past either end it goes with the content (ADR-0639 §4).
///
/// A header held at the edge stays from as far back as its own place is, without an end ahead:
/// `StaysWithin::new(-scrolled_past, f64::INFINITY)`. One that is yet to come to the edge stays from
/// a distance above zero on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StaysWithin {
    /// Whether it has left its own place in the content to keep the one in the window.
    has_begun: bool,
    from: f64,
    to: f64,
}

impl StaysWithin {
    /// Stays wherever the content goes.
    pub const ALWAYS: Self = Self {
        has_begun: true,
        from: f64::NEG_INFINITY,
        to: f64::INFINITY,
    };

    /// Stays while the content is scrolled by `from` to `to` from where it is laid out. A `to`
    /// below `from` is `from`, and an end that is not a number is none.
    #[must_use]
    pub const fn new(from: f64, to: f64) -> Self {
        let from = if from.is_nan() {
            f64::NEG_INFINITY
        } else {
            from
        };
        let to = if to.is_nan() { f64::INFINITY } else { to };
        Self {
            from,
            has_begun: from < 0.0,
            to: if to < from { from } else { to },
        }
    }

    /// Whether it has left its own place in the content to keep the one in the window.
    #[must_use]
    pub const fn has_begun(self) -> bool {
        self.has_begun
    }

    /// The same for what is laid out at its own place in the content still.
    #[must_use]
    pub const fn from_its_own_place(mut self) -> Self {
        self.has_begun = false;
        self
    }

    /// The same for content that grows the other way, which a scroll forward takes toward its start.
    #[must_use]
    pub const fn mirrored(self) -> Self {
        Self {
            from: -self.to,
            to: -self.from,
            ..self
        }
    }

    /// How far back in the content what stays has gone once the content is scrolled by `moved`.
    pub(crate) fn kept_back(self, moved: f64) -> f64 {
        let within = |moved: f64| moved.max(self.from).min(self.to);
        let back = within(moved) - within(0.0);
        // One that is yet to come to the edge from past the cache has no distance to it.
        if back.is_nan() { 0.0 } else { back }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::super::TrackSample;
    use super::*;

    const STEP: Duration = Duration::from_millis(16);

    fn track(offset: f64, to: f64, range: ScrollRange, rows: (f64, f64)) -> ScrollTrack {
        let gone = [0.0, (to - offset) / 2.0, to - offset].map(TrackSample::resting);
        let path = PathTrack::try_new(TrackTime::ZERO, STEP, gone).expect("a path");
        ScrollTrack::new(path, offset, range, DevicePixelRatio::ONE, rows)
    }

    /// Red-check: move by the path alone, and a fraction of the offset is lost.
    /// ```diff
    /// src/track/scroll.rs
    /// -        (self.offset + self.path.gone_at(at)).max(least).min(most)
    /// +        (self.laid_out + self.path.gone_at(at)).max(least).min(most)
    /// ```
    #[test]
    fn stands_where_a_layout_of_the_time_would_put_it() {
        let range = ScrollRange::new(0.0, 1000.5);
        let all = (f64::NEG_INFINITY, f64::INFINITY);
        let track = track(100.4, 1000.5, range, all);
        for millis in 0..40 {
            let at = TrackTime::from_nanos(millis * 1_000_000);
            let stands = 100.0 + track.moved_at(at);
            let laid_out = range.layout_pixels(track.offset_at(at), DevicePixelRatio::ONE);
            assert!((stands - laid_out).abs() < 1e-9, "{stands} at {millis} ms");
            let (least, most) = track.extent();
            assert!((least..=most).contains(&track.moved_at(at)));
        }
        assert_eq!(100.0 + track.moved_at(track.path().settles_at()), 1000.5);
        assert_eq!(track.moved_at(TrackTime::REST), 0.0);
    }

    #[test]
    fn goes_no_farther_than_its_rows() {
        let ahead = track(100.0, 900.0, ScrollRange::UNKNOWN, (0.0, 350.0));
        assert_eq!(ahead.moved_at(ahead.path().settles_at()), 250.0);
        let back = track(100.0, -900.0, ScrollRange::UNKNOWN, (40.0, 350.0));
        assert_eq!(back.moved_at(back.path().settles_at()), -60.0);
        let past = track(100.0, 200.0, ScrollRange::UNKNOWN, (300.0, 50.0));
        assert_eq!(past.moved_at(past.path().settles_at()), 0.0);
    }

    /// Red-check: take a path that goes on for one that has come to rest.
    /// ```diff
    /// src/track/scroll.rs
    /// -            None if self.path.comes_to_rest() => return Some(self.path.settles_at()),
    /// +            None => return Some(self.path.settles_at()),
    /// ```
    #[test]
    fn wants_a_frame_before_its_rows_or_its_path_leave_no_time_to_spare() {
        let at = |millis: u64| TrackTime::from_nanos(millis * 1_000_000);
        let (interval, spare) = (Duration::from_millis(4), Duration::from_millis(16));
        // 100 px a step.
        let goes = |velocity: f64, rows: (f64, f64)| {
            let gone =
                [0.0, 100.0, 200.0, 300.0, 400.0].map(|value| TrackSample { value, velocity });
            let path = (PathTrack::try_new(TrackTime::ZERO, STEP, gone).expect("a path"))
                .with_frames_every(interval)
                .with_frames_on_demand(spare);
            ScrollTrack::new(
                path,
                50.0,
                ScrollRange::UNKNOWN,
                DevicePixelRatio::ONE,
                rows,
            )
            .next_frame_at()
        };
        assert_eq!(
            goes(6250.0, (0.0, 450.0)),
            Some(at(64 - 20)),
            "the path ends"
        );
        assert_eq!(
            goes(0.0, (0.0, 450.0)),
            Some(at(64)),
            "the run ends with it"
        );
        assert_eq!(goes(0.0, (0.0, 449.0)), Some(at(48 - 20)), "the rows end");
        assert_eq!(goes(0.0, (0.0, 100.0)), Some(at(0)), "they end at once");
    }

    /// Red-check: count the place from the offset, and content that only snapped strays.
    /// ```diff
    /// src/track/scroll.rs
    /// -        self.is_ahead_at(at) && self.moved_at(at) != 0.0
    /// +        self.is_ahead_at(at) && self.path.gone_at(at) != 0.0
    /// ```
    #[test]
    fn strays_once_it_is_elsewhere_two_frames_later() {
        let at = |millis: u64| TrackTime::from_nanos(millis * 1_000_000);
        let goes = track(100.0, 200.0, ScrollRange::UNKNOWN, (0.0, 1000.0));
        assert!(!goes.strays_at(at(33)), "a tree in time");
        assert!(goes.strays_at(at(34)));
        assert!(!goes.strays_at(TrackTime::REST));
        let stands = track(100.0, 100.4, ScrollRange::UNKNOWN, (0.0, 1000.0));
        assert!(!stands.strays_at(at(100)), "the same pixel");
        let held = track(100.0, 200.0, ScrollRange::UNKNOWN, (0.0, 100.0));
        assert!(!held.strays_at(at(100)), "no row past the edge");
    }

    /// Red-check: have a tree that sleeps two intervals of time too.
    /// ```diff
    /// src/track/scroll.rs
    /// -        let sleeps = (self.next_frame_at()).is_some_and(|wanted| wanted > refresh);
    /// +        let sleeps = false;
    /// ```
    #[test]
    fn strays_from_the_first_refresh_in_which_the_tree_sleeps() {
        let at = |millis: u64| TrackTime::from_nanos(millis * 1_000_000);
        let on_demand = |rows| {
            let goes = track(100.0, 200.0, ScrollRange::UNKNOWN, rows);
            let path = (goes.path().clone()).with_frames_on_demand(Duration::ZERO);
            ScrollTrack::new(path, 100.0, goes.range, goes.ratio, rows)
        };
        let sleeps = on_demand((0.0, 1000.0));
        assert!(!sleeps.strays_at(at(16)) && sleeps.strays_at(at(17)));
        let wakes = on_demand((0.0, 101.0));
        assert!(!wakes.strays_at(at(33)) && wakes.strays_at(at(34)));
    }

    #[test]
    fn what_stays_goes_with_the_content_past_its_ends() {
        let held = StaysWithin::new(-30.0, 50.0);
        assert_eq!(held.kept_back(20.0), 20.0);
        assert_eq!(held.kept_back(80.0), 50.0);
        assert_eq!(held.kept_back(-80.0), -30.0);
        let to_come = StaysWithin::new(40.0, f64::INFINITY);
        assert_eq!(to_come.kept_back(30.0), 0.0);
        assert_eq!(to_come.kept_back(100.0), 60.0);
        assert_eq!(StaysWithin::ALWAYS.kept_back(-7.0), -7.0);
        assert_eq!(to_come.mirrored().kept_back(-100.0), -60.0);
        assert!(!to_come.mirrored().has_begun() && held.mirrored().has_begun());
        assert_eq!(StaysWithin::new(10.0, -10.0).kept_back(20.0), 0.0);
        assert_eq!(StaysWithin::new(f64::NAN, f64::NAN), StaysWithin::ALWAYS);
    }
}
