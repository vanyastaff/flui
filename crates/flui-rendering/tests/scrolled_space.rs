//! A space the raster side scrolls by itself shows at each time what a frame of that time would
//! (ADR-0639).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{DevicePixelRatio, Offset, Rect};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitTestResult;
use flui_layer::{PathTrack, ScrollRange, ScrollTrack, TrackSample, TrackTime};
use flui_rendering::pipeline::HitQuery;
use flui_rendering::view::{OffsetWriteCause, ScrollPosition, ViewportOffset};

use crate::moved_space::{Scrolls, paints_of, stage};
use crate::own_moves::apart;

/// From this scroll the rows go on by 20 px in the 100 ms after [`STATED`].
const SCROLL: f64 = 5.0;
const STATED: TrackTime = TrackTime::from_nanos(1_000_000);

fn after(millis: u64) -> TrackTime {
    STATED.saturating_add(Duration::from_millis(millis))
}

fn goes_on_by(way: f64) -> ScrollTrack {
    let gone = [0.0, way].map(|value| TrackSample {
        value,
        velocity: way * 10.0,
    });
    let path = PathTrack::try_new(STATED, Duration::from_millis(100), gone).expect("a path");
    let all = (f64::NEG_INFINITY, f64::INFINITY);
    ScrollTrack::new(
        path,
        SCROLL,
        ScrollRange::UNKNOWN,
        DevicePixelRatio::ONE,
        all,
    )
}

fn going(way: f64, pinned: Option<(usize, f64)>) -> Scrolls {
    Scrolls {
        pinned,
        way: Some(goes_on_by(way)),
        ..Scrolls::to(SCROLL)
    }
}

/// The rows that come in are painted with the others, and the one that stays in the window stays,
/// whether each is a repaint boundary or none is: at each time the picture is the one of a frame
/// painted for that scroll, and at rest the one of the frame that stated the way.
///
/// Red-check: paint only what the clip shows now, and the row that comes in is missing.
/// ```diff
/// src/context/paint.rs
/// -        let stood = self.rec.push_move(by, Some(track));
/// +        let _ = track;
/// +        let stood = self.rec.push_move(by, None);
/// ```
#[test]
fn shows_at_each_time_what_a_frame_of_that_time_shows() {
    for row in [|strip| strip, apart] {
        for pinned in [None, Some((4, 0.0))] {
            for way in [20.0, -5.0] {
                let mut list = stage(going(way, pinned), row);
                let _ = list.frame();
                for (at, scroll) in [
                    (STATED, SCROLL),
                    (after(50), SCROLL + way / 2.0),
                    (after(100), SCROLL + way),
                    (after(900), SCROLL + way),
                    (TrackTime::REST, SCROLL),
                ] {
                    let scroll = ScrollRange::UNKNOWN.layout_pixels(scroll, DevicePixelRatio::ONE);
                    let mut fresh = stage(
                        Scrolls {
                            pinned,
                            ..Scrolls::to(scroll)
                        },
                        row,
                    );
                    let _ = fresh.frame();
                    // The lines the window itself draws in the space go with it.
                    let rows = |mut shown: Vec<Rect>| {
                        shown.retain(|rect| rect.height() > 1.0);
                        shown
                    };
                    assert_eq!(
                        rows(list.shown_at(at)),
                        rows(fresh.shown_at(TrackTime::REST)),
                        "scrolled to {scroll} of {way}, pinned {pinned:?}"
                    );
                }
            }
        }
    }
}

/// A frame that states another way paints nothing that stood, and not what stays in the window.
#[test]
fn another_way_paints_only_the_rows_it_brings_in() {
    let mut list = stage(going(20.0, Some((3, 0.0))), |strip| strip);
    let _ = list.frame();
    let painted = paints_of(&mut list, |window| window.way = Some(goes_on_by(21.0)));
    assert_eq!(painted[1], 0, "the row that is whole all the way");
    assert_eq!(painted[4], 0, "the row that no way reaches");
    assert_eq!(painted[3], 0, "the row that stays");
}

/// A window whose rows went on by themselves keeps a hit to itself, and asks the row under it about one
/// in time and at rest.
///
/// Red-check: ask no node.
/// ```diff
/// src/pipeline/owner/hit_test.rs
/// -                && render_object.keeps_hits_at(at);
/// +                && render_object.keeps_hits_at(TrackTime::REST);
/// ```
#[test]
fn keeps_a_hit_from_rows_that_went_on_by_themselves() {
    let mut list = stage(going(20.0, None), |strip| strip);
    let _ = list.frame();
    let hit_at = |at| {
        let mut result = HitTestResult::new();
        let query = HitQuery::at(PointerKind::Mouse, at);
        let is_hit = list
            .owner
            .hit_test(Offset::new(50.0, 25.0), query, &mut result);
        (is_hit, result.len())
    };
    assert_eq!(
        hit_at(after(20)),
        (false, 0),
        "the rows are asked, and take none"
    );
    assert_eq!(hit_at(TrackTime::REST), (false, 0));
    assert_eq!(hit_at(after(50)), (true, 1), "the window alone");
}

/// The way a run stated lasts to the next write of the offset, whoever makes it, and to its
/// withdrawal; who listens to the offset hears of both.
///
/// Red-check: leave the way to a write that states none.
/// ```diff
/// src/view/scroll_position.rs
/// -        if path.is_none() || !pixels.is_finite() {
/// +        if !pixels.is_finite() {
/// ```
#[test]
fn a_position_follows_a_way_to_the_next_write() {
    let (mut position, writer) = ScrollPosition::with_writer(0.0);
    let heard = Rc::new(Cell::new(0));
    let counted = Rc::clone(&heard);
    let _listening = position.listen_offset(Rc::new(move || counted.set(counted.get() + 1)));
    let way = goes_on_by(20.0);
    let run = OffsetWriteCause::Programmatic;
    let follow = |position: &mut ScrollPosition| {
        writer.set_pixels_along(position.pixels() + 1.0, Some(way.path().clone()), run);
        position.commit_track(Some(Arc::new(way.clone())));
    };

    follow(&mut position);
    assert_eq!(position.track().as_deref(), Some(&way));
    writer.set_pixels_along(7.0, None, run);
    assert_eq!(position.track(), None, "a step that states no way");
    follow(&mut position);
    writer.set_pixels(9.0, run);
    assert_eq!(position.track(), None, "a jump");
    follow(&mut position);
    let before = heard.get();
    writer.withdraw_path();
    assert_eq!(position.track(), None, "the end of the run");
    assert_eq!(position.pixels(), 10.0);
    assert!(heard.get() > before, "the content is somewhere else now");
    assert_eq!(
        position.track_shown().as_deref(),
        Some(&way),
        "the window moves it until the next layout"
    );
    position.commit_track(None);
    assert_eq!(position.track_shown(), None);
    follow(&mut position);
    writer.set_pixels(20.0, run);
    assert_eq!(position.track_shown(), None, "an offset no window shows");
    let before = heard.get();
    writer.set_pixels_along(20.0, Some(way.path().clone()), run);
    assert!(
        heard.get() > before,
        "a run that begins has rows to lay out"
    );
    assert_eq!(position.path_ahead().as_ref(), Some(way.path()));
}
