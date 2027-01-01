//! What a viewport lays out past its edges along the path of a run, and where its content stands
//! meanwhile (ADR-0638 §3).

use std::sync::Arc;

use flui_foundation::geometry::DevicePixelRatio;
use flui_layer::{PathTrack, ScrollRange, ScrollTrack, TrackTime};
use flui_rendering::constraints::SliverGeometry;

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
    /// Whether a sliver of the pass is [posed by the offset](SliverGeometry::posed_by_offset).
    is_posed: bool,
    track: Option<Arc<ScrollTrack>>,
}

impl WayAhead {
    pub(super) const fn new() -> Self {
        Self {
            last: None,
            ends: ScrollRange::UNKNOWN,
            is_posed: false,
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
        // A frame alone moves content that is posed by the offset: it needs no rows ahead.
        let is_posed = std::mem::take(&mut self.is_posed);
        let Some(path) = path.filter(|_| !is_posed) else {
            return CacheExtents {
                before: cache,
                after: cache,
            };
        };
        let (back, on) = path.extent();
        let (rows, travel, since) = match &self.last {
            None => ((pixels - cache, pixels + cache), 0.0, FRAME),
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
            let lasts = path.settles_at().saturating_duration_since(path.start());
            let pace = |way: f64| way * (since / lasts.as_secs_f64()).min(1.0);
            (
                step_after(-travel, pace(-back)),
                step_after(travel, pace(on)),
            )
        });
        let (step_back, step_on) = steps.unwrap_or_default();
        let (had_before, had_after) = (pixels - rows.0, rows.1 - pixels);
        let reserve = |had: f64, step: f64, way: f64| (had.max(cache) + step).min(way).max(cache);
        CacheExtents {
            before: reserve(had_before, step_back, -back),
            after: reserve(had_after, step_on, on),
        }
    }

    /// Takes note of a sliver the layout under way has laid out.
    pub(super) fn meet(&mut self, sliver: &SliverGeometry) {
        self.is_posed |= sliver.posed_by_offset;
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
        let Some(path) = path.filter(|_| !self.is_posed) else {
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
        let rows = (
            -reach_of(-rows.0, -range.min(), -ends.min()),
            reach_of(rows.1, range.max(), ends.max()),
        );
        self.track = Some(Arc::new(ScrollTrack::new(path, pixels, range, ratio, rows)));
        self.track.clone()
    }

    /// Has the content stand: a layout that was not accepted says nothing of where it goes. What was
    /// laid out ahead before is where the next one goes on from.
    pub(super) fn stand(&mut self) {
        self.track = None;
    }

    /// Whether the last pass met a sliver [posed by the offset](SliverGeometry::posed_by_offset).
    pub(super) const fn is_posed(&self) -> bool {
        self.is_posed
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
    /// -            |had: f64, step: f64, way: f64| (had.max(cache) + step).min(way).max(cache);
    /// +            |_: f64, _: f64, way: f64| way.max(cache);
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
    /// -        self.is_posed |= sliver.posed_by_offset;
    /// +        let _ = sliver;
    /// ```
    #[test]
    fn content_posed_by_the_offset_stands_until_a_frame() {
        let (mut way, cache) = (WayAhead::new(), 250.0);
        let (path, range) = (path(0, 400.0), ScrollRange::new(0.0, 5000.0));
        let posed = SliverGeometry::new(5000.0, 400.0, 0.0).with_pose_by_offset(true);
        for layout in 0..2 {
            let laid_out = way.begin(Some(&path), 1000.0, cache);
            assert_eq!(laid_out.after == cache, layout == 1, "no rows ahead");
            way.meet(&posed);
            let track = way.commit(
                Some(path.clone()),
                1000.0,
                laid_out,
                range,
                DevicePixelRatio::ONE,
            );
            assert!(track.is_none());
        }
    }
}
