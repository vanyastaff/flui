//! What a viewport lays out past its edges along the path of a run, and where its content stands
//! meanwhile (ADR-0639 §3).

use std::sync::Arc;

use flui_foundation::geometry::DevicePixelRatio;
use flui_layer::{PathTrack, ScrollRange, ScrollTrack, TrackTime};
use flui_rendering::constraints::{GrowthDirection, MovesAlong};

/// How much farther than the one before it a frame lays rows out along a path, in logical pixels,
/// where the content went on by `travel` since and goes by `pace` a frame along the path: half as much
/// again as the faster of the two. What it went is made good, so what is laid out ahead grows, and a
/// run that is yet to speed up has its rows before it does. A whole way laid out at once would be one
/// long frame at the start of a run.
fn step_after(travel: f64, pace: f64) -> f64 {
    const MOST: f64 = 120.0;
    const LEAST_ADDED: f64 = 30.0;
    let [travel, pace] = [travel, pace].map(|by| by.clamp(0.0, MOST));
    (travel.max(pace) * 1.5).max(travel + LEAST_ADDED)
}

/// How much one frame lays out anew along a path at most, in logical pixels: the longest frame of a run is
/// the one that builds the most rows.
const MOST_BUILT: f64 = 200.0;

/// The refresh of a 60 Hz display, for a path with no frame before it.
const FRAME: f64 = 1.0 / 60.0;

/// The farthest offset content may be moved to that has rows up to `row` and ends at `end`, for a run
/// that knew its end as `known`. Past its own end there are no more rows to wait for; but a run that
/// took the content for longer than it is leads past the end by mistake, and is held there.
fn reach_of(row: f64, end: f64, known: f64) -> f64 {
    if row < end {
        row
    } else if end < known {
        end
    } else {
        f64::INFINITY
    }
}

/// How far past each edge of the viewport a pass lays rows out, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct CacheExtents {
    pub(super) before: f64,
    pub(super) after: f64,
}

impl CacheExtents {
    /// Those of content laid out whole.
    pub(super) const WHOLE: Self = Self {
        before: f64::INFINITY,
        after: f64::INFINITY,
    };
}

/// What the last pass along a path laid out.
#[derive(Debug, Clone, Copy)]
struct LaidOut {
    pixels: f64,
    /// The least and the greatest offset there are rows for.
    rows: (f64, f64),
    /// When the path starts.
    since: TrackTime,
    /// The ends of the content the run knew when it stated the path.
    ends: ScrollRange,
}

/// The rows a viewport has for the way ahead of it, and the track its content follows over them.
#[derive(Debug)]
pub(super) struct WayAhead {
    last: Option<LaidOut>,
    /// The ends of the content as the last pass left them, which a run reads before the next one.
    ends: ScrollRange,
    /// How far every sliver of the pass moves along with the content, back and on in the direction the
    /// offset grows.
    moves: MovesAlong,
    track: Option<Arc<ScrollTrack>>,
}

impl WayAhead {
    pub(super) const fn new() -> Self {
        Self {
            last: None,
            ends: ScrollRange::UNKNOWN,
            moves: MovesAlong::FREELY,
            track: None,
        }
    }

    /// How far the layout that begins at `pixels` lays rows out: `cache` past both edges, and along
    /// `path` up to its end, a [step](step_after) farther than the last one at most.
    pub(super) fn begin(
        &mut self,
        path: Option<&PathTrack>,
        pixels: f64,
        cache: f64,
    ) -> CacheExtents {
        // A frame alone moves content that does not move along: it needs no rows ahead.
        let moves = std::mem::replace(&mut self.moves, MovesAlong::FREELY);
        let Some(path) = path.filter(|_| moves != MovesAlong::NOT) else {
            return CacheExtents {
                before: cache,
                after: cache,
            };
        };
        let (back, on) = path.extent();
        let lasts = (path.settles_at().saturating_duration_since(path.start())).as_secs_f64();
        let pace = |way: f64, since: f64| {
            if since > 0.0 {
                way * (since / lasts).min(1.0)
            } else {
                0.0
            }
        };
        let (rows, travel, since) = match &self.last {
            // The frame before had the cache around where the run came from.
            None => {
                let (back, on) = (pace(back, FRAME), pace(on, FRAME));
                ((pixels - cache - back, pixels + cache - on), 0.0, FRAME)
            }
            Some(last) => (
                last.rows,
                pixels - last.pixels,
                path.start()
                    .saturating_duration_since(last.since)
                    .as_secs_f64(),
            ),
        };
        // A frame that lays out more than once goes one step farther, not several.
        let steps = (since > 0.0).then(|| {
            (
                step_after(-travel, pace(-back, since)),
                step_after(travel, pace(on, since)),
            )
        });
        let (step_back, step_on) = steps.unwrap_or_default();
        let (had_before, had_after) = (pixels - rows.0, rows.1 - pixels);
        let reserve = |had: f64, step: f64, way: f64| {
            (had.max(cache) + step)
                .min(had + MOST_BUILT)
                .min(way)
                .max(cache)
        };
        CacheExtents {
            before: reserve(had_before, step_back, -back),
            after: reserve(had_after, step_on, on),
        }
    }

    /// The layout under way starts over at a corrected offset: what it met before is at another place.
    pub(super) const fn start_over(&mut self) {
        self.moves = MovesAlong::FREELY;
    }

    /// Takes note of how far a sliver that the layout under way has laid out moves along, in the
    /// direction it grows.
    pub(super) fn meet(&mut self, sliver: MovesAlong, growth: GrowthDirection) {
        self.moves = self.moves.and(match growth {
            GrowthDirection::Forward => sliver,
            GrowthDirection::Reverse => sliver.mirrored(),
        });
    }

    /// Keeps what the layout that ended at `pixels` laid out, `laid_out` past the edges, and answers
    /// the track its content follows along `path` until the next one.
    pub(super) fn commit(
        &mut self,
        path: Option<PathTrack>,
        pixels: f64,
        laid_out: CacheExtents,
        range: ScrollRange,
        ratio: DevicePixelRatio,
    ) -> Option<Arc<ScrollTrack>> {
        let before = std::mem::replace(&mut self.ends, range);
        let Some(path) = path.filter(|_| !self.is_posed()) else {
            self.last = None;
            self.track = None;
            return None;
        };
        let ends = (self.last)
            .filter(|last| last.since == path.start())
            .map_or(before, |last| last.ends);
        let rows = (pixels - laid_out.before, pixels + laid_out.after);
        self.last = Some(LaidOut {
            pixels,
            rows,
            since: path.start(),
            ends,
        });
        // A sliver knows where it stands on the device grid. It takes no run off where it is laid out.
        let shown = range.layout_pixels(pixels, ratio);
        let rows = (
            (-reach_of(-rows.0, -range.min(), -ends.min()))
                .max(pixels.min(shown - self.moves.back())),
            reach_of(rows.1, range.max(), ends.max()).min(pixels.max(shown + self.moves.on())),
        );
        self.track = Some(Arc::new(ScrollTrack::new(path, pixels, range, ratio, rows)));
        self.track.clone()
    }

    /// Has the content stand: a layout that was not accepted says nothing of where it goes. What was
    /// laid out ahead before is where the next one goes on from.
    pub(super) fn stand(&mut self) {
        self.track = None;
    }

    /// Whether the last pass met a sliver that [does not move along](MovesAlong::NOT).
    pub(super) fn is_posed(&self) -> bool {
        self.moves == MovesAlong::NOT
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

    /// In nanoseconds.
    const REFRESH: u64 = 16_666_667;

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
    /// -            (had.max(cache) + step)
    /// +            (had + step * 0.0 + way)
    /// ```
    #[test]
    fn rows_ahead_grow_by_a_step_a_frame_up_to_the_end_of_the_path() {
        let (mut way, cache) = (WayAhead::new(), 250.0);
        let range = ScrollRange::new(0.0, 100_000.0);
        let mut pixels = 1000.0;
        let mut laid_out = Vec::new();
        for (frame, left) in (0..).zip([450.0, 410.0, 370.0, 330.0]) {
            let path = path(frame * REFRESH, left);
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
        assert_eq!(laid_out, [1306.25, 1376.25, 1446.25, 1450.0]);
        assert_eq!(way.begin(None, pixels, cache).after, cache);
    }

    /// A run at 4000 px/s, a frame every 60th of a second.
    #[test]
    fn rows_ahead_grow_under_a_fast_run() {
        let (mut way, cache) = (WayAhead::new(), 250.0);
        let (mut pixels, mut ahead) = (0.0, 0.0);
        for frame in 0..8 {
            let path = path(frame * REFRESH, 1000.0);
            let extents = way.begin(Some(&path), pixels, cache);
            assert!(extents.after > ahead, "{} after {ahead}", extents.after);
            ahead = extents.after;
            let range = ScrollRange::new(0.0, 100_000.0);
            let _ = way.commit(Some(path), pixels, extents, range, DevicePixelRatio::ONE);
            pixels += 67.0;
        }
        assert!(ahead > 450.0, "{ahead}");
    }

    /// Where the content comes to along a path of 400 that the run states at 1000, for a content that
    /// ended at `known` when it did and ends at `end` now.
    fn comes_to(known: f64, end: f64, laid_out: CacheExtents) -> f64 {
        let mut way = WayAhead::new();
        let range = |end| ScrollRange::new(0.0, end);
        let ratio = DevicePixelRatio::ONE;
        assert!(
            way.commit(None, 960.0, laid_out, range(known), ratio)
                .is_none()
        );
        let stated = path(0, 400.0);
        let mut track = None;
        // A frame may lay out twice, and the run states its path once.
        for _ in 0..2 {
            track = way.commit(Some(stated.clone()), 1000.0, laid_out, range(end), ratio);
        }
        let track = track.expect("a path is followed");
        1000.0 + track.moved_at(stated.settles_at())
    }

    #[test]
    fn content_goes_past_its_end_where_the_run_meant_it_to() {
        let laid_out = CacheExtents {
            before: 250.0,
            after: 250.0,
        };
        assert_eq!(comes_to(5000.0, 5000.0, laid_out), 1250.0, "the last row");
        assert_eq!(comes_to(1200.0, 1200.0, laid_out), 1400.0, "a bounce");
        assert_eq!(comes_to(5000.0, 1200.0, laid_out), 1200.0, "cut short");
        assert_eq!(comes_to(5000.0, 1200.0, CacheExtents::WHOLE), 1200.0);
        assert_eq!(comes_to(5000.0, 5000.0, CacheExtents::WHOLE), 1400.0);
    }

    /// Red-check: take no note of it.
    /// ```diff
    /// src/sliver/viewport/way.rs
    /// -        self.moves = self.moves.and(match growth {
    /// +        let _ = self.moves.and(match growth {
    /// ```
    #[test]
    fn content_goes_no_farther_than_its_slivers_move_along() {
        let (mut way, cache) = (WayAhead::new(), 250.0);
        let (path, range) = (path(0, 400.0), ScrollRange::new(0.0, 5000.0));
        let mut track = |moves, growth| {
            let laid_out = way.begin(Some(&path), 1000.0, cache);
            way.meet(moves, growth);
            let track = way.commit(
                Some(path.clone()),
                1000.0,
                laid_out,
                range,
                DevicePixelRatio::ONE,
            );
            (
                laid_out.after,
                track.map(|track| track.moved_at(path.settles_at())),
            )
        };
        let (on, back) = (GrowthDirection::Forward, GrowthDirection::Reverse);
        let (_, far) = track(MovesAlong::FREELY, on);
        assert!(far.is_some_and(|far| far > 100.0), "{far:?}");
        let shrinks = MovesAlong::outside(40.0, 90.0);
        assert_eq!(track(shrinks, on).1, Some(40.0));
        assert_eq!(track(shrinks, back).1, far);
        assert_eq!(track(shrinks.mirrored(), back).1, Some(40.0));
        assert_eq!(track(MovesAlong::NOT, on).1, None);
        assert_eq!(track(MovesAlong::NOT, on), (cache, None), "no rows ahead");
    }
}
