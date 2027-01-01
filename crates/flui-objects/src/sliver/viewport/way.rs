//! What a viewport lays out past its edges along the path of a run, and where its content stands
//! meanwhile (ADR-0637 §2).

use std::sync::Arc;

use flui_foundation::geometry::DevicePixelRatio;
use flui_layer::{PathTrack, ScrollRange, ScrollTrack, TrackTime};

/// How much farther a pass lays rows out along a path than the one before it did, in logical
/// pixels: a whole way laid out at once would be one long frame at the start of a run.
const STEP: f64 = 120.0;

/// How far past each edge of the viewport a pass lays rows out, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CacheExtents {
    pub(super) before: f64,
    pub(super) after: f64,
}

/// The rows a viewport has for the way ahead of it, and the track its content follows over them.
#[derive(Debug, Default)]
pub(super) struct WayAhead {
    /// The least and the greatest offset the last pass laid rows out for, while a path leads on.
    rows: Option<(f64, f64)>,
    /// When that path starts: a frame that lays out more than once goes one step farther, not several.
    since: Option<TrackTime>,
    track: Option<Arc<ScrollTrack>>,
}

impl WayAhead {
    /// How far the pass that begins at `pixels` lays rows out: `cache` past both edges, and along
    /// `path` up to its end, [`STEP`] farther than the last pass at most.
    pub(super) fn begin(&self, path: Option<&PathTrack>, pixels: f64, cache: f64) -> CacheExtents {
        let Some(path) = path else {
            return CacheExtents {
                before: cache,
                after: cache,
            };
        };
        let (back, on) = path.extent();
        let step = if self.since == Some(path.start()) {
            0.0
        } else {
            STEP
        };
        let (had_before, had_after) = self.rows.map_or((cache, cache), |(least, most)| {
            (pixels - least, most - pixels)
        });
        let reserve = |had: f64, way: f64| (had.max(cache) + step).min(way).max(cache);
        CacheExtents {
            before: reserve(had_before, -back),
            after: reserve(had_after, on),
        }
    }

    /// Keeps what the pass that ended at `pixels` laid out, `laid_out` past the edges, and answers
    /// the track its content follows along `path` until the next one.
    pub(super) fn commit(
        &mut self,
        path: Option<PathTrack>,
        pixels: f64,
        laid_out: CacheExtents,
        range: ScrollRange,
        ratio: DevicePixelRatio,
    ) -> Option<Arc<ScrollTrack>> {
        let rows = (pixels - laid_out.before, pixels + laid_out.after);
        self.rows = path.is_some().then_some(rows);
        self.since = path.as_ref().map(PathTrack::start);
        // Past the content's own ends there are no more rows to wait for.
        let least = if rows.0 <= range.min() {
            f64::NEG_INFINITY
        } else {
            rows.0
        };
        let most = if rows.1 >= range.max() {
            f64::INFINITY
        } else {
            rows.1
        };
        self.track =
            path.map(|path| Arc::new(ScrollTrack::new(path, pixels, range, ratio, (least, most))));
        self.track.clone()
    }

    /// Has the content stand: a pass that was not accepted says nothing of where it goes. What was
    /// laid out ahead before is where the next pass goes on from.
    pub(super) fn stand(&mut self) {
        self.track = None;
    }

    /// The track the content follows.
    pub(super) const fn track(&self) -> Option<&Arc<ScrollTrack>> {
        self.track.as_ref()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use flui_layer::{TrackSample, TrackTime};

    use super::*;

    fn path(start: u64, to: f64) -> PathTrack {
        let gone = [0.0, to / 2.0, to].map(TrackSample::resting);
        PathTrack::try_new(
            TrackTime::from_nanos(start),
            Duration::from_millis(100),
            gone,
        )
        .expect("a path")
    }

    /// Red-check: lay the whole way out at once.
    /// ```diff
    /// src/sliver/viewport/way.rs
    /// -        let reserve = |had: f64, way: f64| (had.max(cache) + step).min(way).max(cache);
    /// +        let reserve = |_: f64, way: f64| way.max(cache);
    /// ```
    #[test]
    fn rows_ahead_grow_by_a_step_a_pass_up_to_the_end_of_the_path() {
        let (mut way, cache) = (WayAhead::default(), 250.0);
        let range = ScrollRange::new(0.0, 100_000.0);
        let mut pixels = 1000.0;
        let mut laid_out = Vec::new();
        for (frame, left) in (0..).zip([600.0, 560.0, 520.0, 480.0]) {
            let path = path(frame, left);
            let extents = way.begin(Some(&path), pixels, cache);
            assert_eq!(extents.before, cache);
            laid_out.push(pixels + extents.after);
            let _ = way.commit(
                Some(path.clone()),
                pixels,
                extents,
                range,
                DevicePixelRatio::ONE,
            );
            assert_eq!(
                way.begin(Some(&path), pixels, cache),
                extents,
                "the same frame"
            );
            pixels += 40.0;
        }
        assert_eq!(laid_out, [1370.0, 1490.0, 1600.0, 1600.0]);
        assert_eq!(way.begin(None, pixels, cache).after, cache);
    }

    #[test]
    fn content_laid_out_to_its_end_goes_on_past_it() {
        let mut way = WayAhead::default();
        let extents = CacheExtents {
            before: 250.0,
            after: 250.0,
        };
        let goes_on = |way: &mut WayAhead, end: f64| {
            let range = ScrollRange::new(0.0, end);
            let track = way.commit(
                Some(path(0, 400.0)),
                1000.0,
                extents,
                range,
                DevicePixelRatio::ONE,
            );
            let track = track.expect("a path is followed");
            track.moved_at(track.path().settles_at())
        };
        assert_eq!(goes_on(&mut way, 1200.0), 400.0);
        assert_eq!(goes_on(&mut way, 5000.0), 250.0);
    }
}
