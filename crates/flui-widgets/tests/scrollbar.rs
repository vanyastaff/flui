//! `Scrollbar`: the bar's geometry along both axes and both text directions,
//! its input (thumb drag, track paging, the wheel over it), its fade, and the
//! scroll observer scope that binds it to the scroll view nearest below.
//! Rows of the `scrollbar` table in `contracts.rs`.
//!
//! The rows run on the scenario `Tester`; a thumb's look is read from `Frame::draw_list`.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::{MotionOverride, SharedCurve, curves};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Rect};
use flui_painting::styling::Color;
use flui_painting::{DrawCommandBuf, DrawOp};
use flui_platform::{
    ScrollBarPreferences, ScrollBarVisibility, ScrollTrackClick, SystemPreferences,
};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::PointerDevice;
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::widgets::SharedSignal;
use flui_view::prelude::*;
use flui_view::{BoxedView, BuildContext, IntoView, ViewExt};
use flui_widgets::{
    Column, Directionality, ScrollBehavior, ScrollConfiguration, ScrollController, ScrollView,
    ScrollableDetails, Scrollbar, SingleChildScrollView, SizedBox,
};

use crate::nested_scroll::{framed, seq, show};
use flui_testing::scenario::HeldPointer;

const THUMB: Color = Color::rgba(200, 10, 10, 255);
const INNER_THUMB: Color = Color::rgba(10, 200, 10, 255);
const TRACK: Color = Color::rgba(10, 10, 200, 255);
/// The box every case lays out in.
const SIDE: f64 = 300.0;

fn same_rgb(a: Color, b: Color) -> bool {
    a.to_rgba8()[..3] == b.to_rgba8()[..3]
}

/// `view` in a window of [`SIDE`] by [`SIDE`].
fn mount(view: impl IntoView) -> Tester {
    show(SIDE, SIDE, view)
}

/// `view` as the root [`mount`] gives it, for a `replace_root` that rebuilds the mounted tree
/// in place: another root type would replace the tree and dispose its state.
fn root(view: impl IntoView) -> impl IntoView {
    framed(SIDE, SIDE, view)
}

fn at(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

/// Every rectangle of `commands` painted in `color`, in window coordinates, with its alpha.
fn painted_in<'a>(
    commands: impl Iterator<Item = &'a DrawCommandBuf>,
    color: Color,
) -> Vec<(Rect, u8)> {
    commands
        .filter_map(|command| {
            let (rect, paint) = match &command.op {
                DrawOp::Rect { rect, paint } => (*rect, paint),
                DrawOp::RRect { rrect, paint } => (command.payload(*rrect).rect, paint),
                _ => return None,
            };
            same_rgb(paint.color, color).then(|| {
                (
                    command.transform.transform_rect(&rect),
                    paint.color.to_rgba8()[3],
                )
            })
        })
        .collect()
}

/// Every rectangle painted in `color`, in window coordinates, with its alpha.
fn painted(t: &mut Tester, color: Color) -> Vec<(Rect, u8)> {
    painted_in(t.frame().draw_list().iter(), color)
}

/// The one thumb painted in `color`.
fn thumb(t: &mut Tester, color: Color) -> Rect {
    let thumbs = painted(t, color);
    assert_eq!(thumbs.len(), 1, "one thumb is painted: {thumbs:?}");
    thumbs[0].0
}

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{what}: {actual} != {expected}"
    );
}

/// A vertical scroll view of `extent` logical pixels of content.
fn column(controller: &ScrollController, extent: f64) -> SingleChildScrollView {
    SingleChildScrollView::new()
        .controller(controller.clone())
        .child(SizedBox::new(SIDE, extent))
}

/// A horizontal scroll view of `extent` logical pixels of content.
fn row(controller: &ScrollController, extent: f64, height: f64) -> SingleChildScrollView {
    SingleChildScrollView::new()
        .scroll_direction(Axis::Horizontal)
        .controller(controller.clone())
        .child(SizedBox::new(extent, height))
}

fn shown(child: impl IntoView) -> Scrollbar {
    Scrollbar::new(child)
        .thumb_visibility(true)
        .thumb_color(THUMB)
}

/// A finger's press and release at one point.
fn tap(t: &mut Tester, x: f64, y: f64) {
    t.perform(&tap_at(at(x, y)));
}

/// A wheel tick of one line at `(x, y)`.
fn wheel_line(t: &mut Tester, x: f64, y: f64) {
    t.perform(&seq::notch(
        flui_foundation::geometry::Offset::new(x, y),
        1.0,
    ));
}

/// The thumb's length is the visible share of the track, it travels the rest
/// of the track as the position goes from one end to the other, and it sits
/// on the trailing edge of a vertical list (the left one under RTL), the
/// bottom of a horizontal one, and starts from the far end when reversed.
pub(crate) fn the_thumb_follows_the_position_on_both_axes_and_directions() {
    fn vertical() {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 3000.0)));
        // 300 of 3000 show: a tenth of the track, at the right edge.
        let at_start = thumb(&mut t, THUMB);
        assert_eq!(
            at_start,
            Rect::from_ltwh(294.0, 0.0, 6.0, 30.0),
            "thumb at the start"
        );
        scroll.jump_to(1350.0).expect("no build is running");
        t.pump();
        assert_eq!(
            thumb(&mut t, THUMB),
            Rect::from_ltwh(294.0, 135.0, 6.0, 30.0),
            "halfway down, the thumb is halfway along its travel"
        );
        scroll.jump_to(2700.0).expect("no build is running");
        t.pump();
        assert_close(thumb(&mut t, THUMB).bottom(), SIDE, "thumb at the end");
        t.finish();
    }
    fn right_to_left() {
        let scroll = ScrollController::new();
        let mut t = mount(Directionality::new(
            TextDirection::Rtl,
            shown(column(&scroll, 3000.0)),
        ));
        assert_eq!(
            thumb(&mut t, THUMB),
            Rect::from_ltwh(0.0, 0.0, 6.0, 30.0),
            "a vertical bar trails on the left under RTL"
        );
        t.finish();
    }
    fn horizontal() {
        let scroll = ScrollController::new();
        let mut t = mount(shown(row(&scroll, 3000.0, SIDE)));
        assert_eq!(
            thumb(&mut t, THUMB),
            Rect::from_ltwh(0.0, 294.0, 30.0, 6.0),
            "a horizontal bar sits at the bottom"
        );
        scroll.jump_to(1350.0).expect("no build is running");
        t.pump();
        assert_eq!(
            thumb(&mut t, THUMB),
            Rect::from_ltwh(135.0, 294.0, 30.0, 6.0),
            "and travels along the width"
        );
        t.finish();
    }
    fn reversed() {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 3000.0).reverse(true)));
        assert_eq!(
            thumb(&mut t, THUMB),
            Rect::from_ltwh(294.0, 270.0, 6.0, 30.0),
            "a reversed list starts at the bottom of the track"
        );
        t.finish();
    }
    fn margins_and_track() {
        let scroll = ScrollController::new();
        let mut t = mount(
            shown(column(&scroll, 3000.0))
                .thickness(8.0)
                .main_axis_margin(10.0)
                .cross_axis_margin(2.0)
                .radius(4.0)
                .track_visibility(true)
                .track_color(TRACK),
        );
        let track = painted(&mut t, TRACK);
        assert_eq!(
            track.iter().map(|(rect, _)| *rect).collect::<Vec<_>>(),
            [Rect::from_ltwh(290.0, 10.0, 8.0, 280.0)],
            "the track keeps both margins"
        );
        assert_eq!(
            thumb(&mut t, THUMB),
            Rect::from_ltwh(290.0, 10.0, 8.0, 28.0),
            "the thumb is a tenth of the shortened track"
        );
        t.finish();
    }
    fn content_that_fits() {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 200.0)));
        assert!(
            painted(&mut t, THUMB).is_empty(),
            "no thumb while nothing scrolls"
        );
        t.finish();
    }
    /// A new direction alone repaints the bar: no view of the bar rebuilds,
    /// so the painter repaints only because the bar tells it to.
    fn direction_flips_under_a_kept_bar() {
        // The bar beside its list, handed back as the very same view while
        // only the direction around it changes: nothing rebuilds the bar's
        // view, only its dependency on the direction.
        let scroll = ScrollController::new();
        let rtl = SharedSignal::new(false);
        let kept: BoxedView = Scrollbar::new(SizedBox::new(SIDE, 100.0))
            .controller(
                scroll.clone(),
                flui_rendering::constraints::AxisDirection::TopToBottom,
            )
            .thumb_visibility(true)
            .thumb_color(THUMB)
            .boxed();
        let mut t = mount(Column::new(vec![
            SizedBox::new(SIDE, 200.0)
                .child(column(&scroll, 3000.0))
                .boxed(),
            Directed {
                rtl: rtl.clone(),
                child: kept,
            }
            .boxed(),
        ]));
        assert_eq!(thumb(&mut t, THUMB).left(), 294.0, "trailing on the right");
        rtl.update(|rtl| *rtl = true);
        t.pump();
        assert_eq!(
            thumb(&mut t, THUMB).left(),
            0.0,
            "the thumb moves to the left edge with the direction"
        );
        t.finish();
    }
    crate::common::cases::run_cases(
        "scrollbar geometry",
        &[
            ("vertical", vertical as fn()),
            ("right to left", right_to_left),
            ("horizontal", horizontal),
            ("reversed", reversed),
            ("margins and track", margins_and_track),
            ("content that fits", content_that_fits),
            (
                "direction flips under a kept bar",
                direction_flips_under_a_kept_bar,
            ),
        ],
    );
}

/// The thumb never leaves a track shorter than its minimum length, and past
/// either end it shrinks with the overscroll below that minimum.
pub(crate) fn the_thumb_stays_inside_short_tracks_and_shrinks_with_overscroll() {
    fn short_track() {
        let scroll = ScrollController::new();
        let mut t = show(
            100.0,
            10.0,
            shown(
                SingleChildScrollView::new()
                    .controller(scroll.clone())
                    .child(SizedBox::new(100.0, 900.0)),
            ),
        );
        assert_eq!(
            thumb(&mut t, THUMB),
            Rect::from_ltwh(94.0, 0.0, 6.0, 10.0),
            "the minimum gives way to a 10px track"
        );
        scroll.jump_to(890.0).expect("no build is running");
        t.pump();
        assert_close(
            thumb(&mut t, THUMB).bottom(),
            10.0,
            "thumb ends at the track",
        );
        // A full-track thumb has no travel to drag.
        let finger = HeldPointer::touch();
        finger.press(&mut t, at(97.0, 5.0));
        finger.move_to(&mut t, at(97.0, 25.0));
        finger.move_to(&mut t, at(97.0, 205.0));
        finger.release(&mut t);
        assert_eq!(scroll.pixels(), 890.0, "a full-track thumb has no travel");
        t.finish();
    }
    fn minimum_length() {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 30_000.0)));
        assert_close(thumb(&mut t, THUMB).height(), 18.0, "the minimum length");
        scroll.jump_to(29_700.0).expect("no build is running");
        t.pump();
        assert_close(
            thumb(&mut t, THUMB).bottom(),
            SIDE,
            "a long list ends at the track",
        );
        t.finish();
    }
    fn overscroll() {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 30_000.0)));
        // Half a viewport past the start: half of the viewport shows.
        scroll.place_for_test(-150.0);
        t.pump();
        let shrunk = thumb(&mut t, THUMB);
        assert_close(shrunk.top(), 0.0, "an overscrolled thumb stays at its end");
        assert_close(
            shrunk.height(),
            1.5,
            "the minimum is gone a fifth of a viewport past the end",
        );
        scroll.place_for_test(-30.0);
        t.pump();
        // 270 of 30 300 visible, and the minimum of 18 at half strength.
        assert_close(
            thumb(&mut t, THUMB).height(),
            9.0,
            "the minimum shrinks with the overscroll",
        );
        t.finish();
    }
    crate::common::cases::run_cases(
        "scrollbar track containment",
        &[
            ("short track", short_track as fn()),
            ("minimum length", minimum_length),
            ("overscroll", overscroll),
        ],
    );
}

/// A scroll frame repaints the bar and rebuilds nothing.
pub(crate) fn scrolling_repaints_the_bar_without_rebuilding() {
    let scroll = ScrollController::new();
    let mut t = mount(shown(column(&scroll, 3000.0)));
    let before = thumb(&mut t, THUMB);
    scroll.jump_to(1350.0).expect("no build is running");
    t.pump();
    let (built, painted_nodes) = {
        let frame = t.frame();
        let report = frame.report();
        (report.build.elements_built, report.pipeline.nodes_painted)
    };
    assert_eq!(built, 0, "a scroll frame builds no element");
    assert!(painted_nodes > 0, "the frame repainted");
    assert_ne!(thumb(&mut t, THUMB), before, "and the thumb moved");
    t.finish();
}

/// Dragging the thumb moves the position by the content the thumb's travel
/// stands for, with a mouse as with a finger, and takes the position from a
/// running animation before it moves.
pub(crate) fn dragging_the_thumb_moves_the_position_with_any_device() {
    fn drag(device: PointerDevice) {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 3000.0)));
        let finger = HeldPointer::named("thumb", device);
        finger.press(&mut t, at(297.0, 10.0));
        finger.move_to(&mut t, at(297.0, 60.0));
        let started = scroll.pixels();
        // 27 of the thumb's 270 px of travel: a tenth of the 2700 px extent.
        finger.move_to(&mut t, at(297.0, 87.0));
        assert_close(
            scroll.pixels(),
            started + 270.0,
            "the thumb maps to the extent",
        );
        finger.move_to(&mut t, at(297.0, 590.0));
        assert_eq!(
            scroll.pixels(),
            2700.0,
            "{device:?}: the drag stops at the end"
        );
        finger.release(&mut t);
        scroll.jump_to(0.0).expect("no build is running");
        t.pump();
        assert_eq!(scroll.pixels(), 0.0, "the next jump still works");
        t.finish();
    }
    fn mouse() {
        drag(PointerDevice::Mouse);
    }
    fn touch() {
        drag(PointerDevice::Touch);
    }
    fn over_an_animation() {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 5000.0)));
        scroll
            .animate_to(
                1000.0,
                Duration::from_millis(300),
                SharedCurve::new(curves::LINEAR),
            )
            .expect("no build is running");
        for _ in 0..3 {
            t.pump();
        }
        assert!(scroll.pixels() > 0.0 && scroll.pixels() < 1000.0);
        let top = thumb(&mut t, THUMB).top();
        let mouse = HeldPointer::mouse();
        mouse.press(&mut t, at(297.0, top + 5.0));
        mouse.move_to(&mut t, at(297.0, top + 25.0));
        mouse.move_to(&mut t, at(297.0, top + 45.0));
        let dragged = scroll.pixels();
        mouse.release(&mut t);
        for _ in 0..24 {
            t.pump();
        }
        assert_eq!(scroll.pixels(), dragged, "the old animation stays stopped");
        assert!(!scroll.position().is_scrolling());
        t.finish();
    }
    crate::common::cases::run_cases(
        "scrollbar thumb drag",
        &[
            ("mouse", mouse as fn()),
            ("touch", touch),
            ("over an animation", over_an_animation),
        ],
    );
}

/// A tap on the track pages toward it by most of a viewport; a tap on the
/// thumb does not page; a wheel over the bar scrolls what it follows.
pub(crate) fn the_track_pages_and_the_wheel_scrolls_over_the_bar() {
    let scroll = ScrollController::new();
    let mut t = mount(shown(column(&scroll, 3000.0)));
    tap(&mut t, 297.0, 200.0);
    t.pump_for(Duration::from_millis(200));
    assert_close(scroll.pixels(), 240.0, "a tap below the thumb pages down");
    let thumb_at = thumb(&mut t, THUMB);
    tap(&mut t, 297.0, thumb_at.top() + 1.0);
    t.pump_for(Duration::from_millis(200));
    assert_close(scroll.pixels(), 240.0, "a tap on the thumb does not page");
    tap(&mut t, 297.0, 1.0);
    t.pump_for(Duration::from_millis(200));
    assert_close(scroll.pixels(), 0.0, "a tap above the thumb pages up");
    wheel_line(&mut t, 297.0, 150.0);
    t.pump_for(Duration::from_millis(200));
    assert!(
        scroll.pixels() > 0.0,
        "a wheel over the bar scrolls the list"
    );
    t.finish();
}

/// The system's scroll-bar preferences, as a host reports them.
fn system_scroll_bars(preferences: ScrollBarPreferences) -> SystemPreferences {
    SystemPreferences::default().with_scroll_bars(preferences)
}

/// Where the system asks for it (macOS's "Jump to the spot that's
/// clicked"), a press on the track moves the thumb's middle to the spot at
/// once and moving on drags it from there; where it asks for paging, or says
/// nothing, a tap pages. Red-check: page whatever the system says, or jump on
/// the release.
pub(crate) fn a_track_tap_jumps_to_the_spot_where_the_system_asks() {
    for (track_click, after_tap) in [
        // 300 of 3000 show: a thumb of 30 travels 270; its middle at 150 is
        // halfway, 1350 of 2700.
        (Some(ScrollTrackClick::JumpToSpot), 1350.0),
        (Some(ScrollTrackClick::Page), 240.0),
        (None, 240.0),
    ] {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 3000.0)));
        let preferences = track_click.map_or_else(ScrollBarPreferences::default, |click| {
            ScrollBarPreferences::default().with_track_click(click)
        });
        t.platform()
            .set_system_preferences(system_scroll_bars(preferences));
        t.pump();
        tap(&mut t, 297.0, 150.0);
        t.pump_for(Duration::from_millis(200));
        assert_close(scroll.pixels(), after_tap, &format!("{track_click:?}"));
        t.finish();
    }
    // The jump happens on the press, and moving on drags the thumb from
    // there: 30 more pixels of the track's 270 are 300 of the list's 2700.
    let scroll = ScrollController::new();
    let mut t = mount(shown(column(&scroll, 3000.0)));
    t.platform().set_system_preferences(system_scroll_bars(
        ScrollBarPreferences::default().with_track_click(ScrollTrackClick::JumpToSpot),
    ));
    t.pump();
    let finger = HeldPointer::touch();
    finger.press(&mut t, at(297.0, 150.0));
    t.pump();
    assert_close(scroll.pixels(), 1350.0, "the press jumps");
    for y in [160.0, 170.0, 180.0] {
        finger.move_to(&mut t, at(297.0, y));
        t.pump();
    }
    finger.release(&mut t);
    t.pump_for(Duration::from_millis(200));
    assert!(
        scroll.pixels() > 1350.0 && scroll.pixels() <= 1650.0,
        "moving on drags the thumb from the spot: {}",
        scroll.pixels()
    );
    t.finish();
    // A reversed list measures the spot from its far end.
    let scroll = ScrollController::new();
    let mut t = mount(shown(
        SingleChildScrollView::new()
            .reverse(true)
            .controller(scroll.clone())
            .child(SizedBox::new(SIDE, 3000.0)),
    ));
    t.platform().set_system_preferences(system_scroll_bars(
        ScrollBarPreferences::default().with_track_click(ScrollTrackClick::JumpToSpot),
    ));
    t.pump();
    // Reversed, the thumb starts at the bottom; its middle at 60 is 1/6 of
    // the travel from the top, 5/6 of the way from the start.
    tap(&mut t, 297.0, 60.0);
    t.pump_for(Duration::from_millis(200));
    assert_close(scroll.pixels(), 2250.0, "reversed");
    t.finish();
}

/// A bar whose author did not choose shows its thumb at rest where the
/// system asks for scroll bars that always show, and only while scrolling
/// where it asks for overlay scroll bars or says nothing; an author's choice
/// wins over the system's either way. Red-check: ignore the system.
pub(crate) fn an_unset_thumb_follows_the_systems_scroll_bar_visibility() {
    let always = system_scroll_bars(
        ScrollBarPreferences::default().with_visibility(ScrollBarVisibility::Always),
    );
    let when_scrolling = system_scroll_bars(
        ScrollBarPreferences::default().with_visibility(ScrollBarVisibility::WhenScrolling),
    );
    let scroll = ScrollController::new();
    let mut t = mount(Scrollbar::new(column(&scroll, 3000.0)).thumb_color(THUMB));
    assert!(
        painted(&mut t, THUMB).is_empty(),
        "no observation: hidden at rest"
    );
    t.platform().set_system_preferences(always.clone());
    t.pump();
    assert_eq!(
        painted(&mut t, THUMB),
        [(Rect::from_ltwh(294.0, 0.0, 6.0, 30.0), 255)],
        "the system asks for scroll bars that always show"
    );
    t.platform().set_system_preferences(when_scrolling.clone());
    t.pump();
    assert!(
        painted(&mut t, THUMB).is_empty(),
        "overlay scroll bars hide at rest"
    );
    t.finish();
    // The author's choice wins.
    let mut hidden = mount(
        Scrollbar::new(column(&ScrollController::new(), 3000.0))
            .thumb_visibility(false)
            .thumb_color(THUMB),
    );
    hidden.platform().set_system_preferences(always);
    hidden.pump();
    assert!(
        painted(&mut hidden, THUMB).is_empty(),
        "authored hidden at rest"
    );
    hidden.finish();
    let mut kept = mount(shown(column(&ScrollController::new(), 3000.0)));
    kept.platform().set_system_preferences(when_scrolling);
    kept.pump();
    assert_eq!(painted(&mut kept, THUMB).len(), 1, "authored shown at rest");
    kept.finish();
}

/// The bar shows while its scroll view scrolls or jumps, stays for the time
/// to fade, then fades out; under reduced motion it appears and goes at once.
pub(crate) fn the_bar_fades_in_while_scrolling_and_out_after_it_stops() {
    fn faded(reduced: bool) {
        let scroll = ScrollController::new();
        let mut t = mount(Scrollbar::new(column(&scroll, 3000.0)).thumb_color(THUMB));
        if reduced {
            t.platform().set_motion(MotionOverride::Reduce);
            t.pump();
        }
        assert!(
            painted(&mut t, THUMB).is_empty(),
            "hidden before any scroll"
        );
        // A finger drags the content.
        let finger = HeldPointer::touch();
        finger.press(&mut t, at(150.0, 200.0));
        finger.move_to(&mut t, at(150.0, 150.0));
        finger.move_to(&mut t, at(150.0, 100.0));
        if !reduced {
            t.pump_for(Duration::from_millis(400));
        }
        let shown = painted(&mut t, THUMB);
        assert_eq!(shown.len(), 1, "shown while scrolling");
        assert_eq!(shown[0].1, 255, "fully shown");
        finger.release(&mut t);
        // Any fling the release starts runs out first.
        let mut frames = 0;
        while scroll.position().is_scrolling() {
            t.pump();
            frames += 1;
            assert!(frames < 300, "the scroll settles");
        }
        t.pump();
        if reduced {
            assert!(
                painted(&mut t, THUMB).is_empty(),
                "gone once the scroll stops"
            );
            t.finish();
            return;
        }
        let stopped = painted(&mut t, THUMB);
        assert_eq!(stopped.len(), 1, "shown when the scroll stops");
        assert_eq!(stopped[0].1, 255, "fully shown when the scroll stops");
        t.pump_for(Duration::from_millis(400));
        let waiting = painted(&mut t, THUMB);
        assert_eq!(waiting.len(), 1, "still shown before the time to fade");
        assert_eq!(waiting[0].1, 255, "and not yet fading");
        t.pump_for(Duration::from_millis(1000));
        assert!(painted(&mut t, THUMB).is_empty(), "faded out");
        // A jump shows the bar again.
        scroll.jump_to(1000.0).expect("no build is running");
        t.pump();
        assert_eq!(painted(&mut t, THUMB).len(), 1, "a jump shows the bar");
        t.pump_for(Duration::from_millis(1200));
        assert!(painted(&mut t, THUMB).is_empty(), "and it fades again");
        t.finish();
    }
    fn full() {
        faded(false);
    }
    fn reduced() {
        faded(true);
    }
    crate::common::cases::run_cases(
        "scrollbar fade",
        &[("full motion", full as fn()), ("reduced motion", reduced)],
    );
}

/// A bar follows the scroll view at depth zero below it: a list nested inside
/// that one neither replaces nor moves the outer bar, and a bar over the
/// nested list follows it alone.
pub(crate) fn a_bar_follows_the_nearest_scroll_view_and_ignores_nested_ones() {
    let outer = ScrollController::new();
    let inner = ScrollController::new();
    let nested = |inner_bar: bool| {
        // A strip of a fixed size: a horizontal scroll view in a column.
        let strip = SizedBox::new(SIDE, 100.0).child(if inner_bar {
            Scrollbar::new(row(&inner, 3000.0, 100.0))
                .thumb_visibility(true)
                .thumb_color(INNER_THUMB)
                .boxed()
        } else {
            row(&inner, 3000.0, 100.0).boxed()
        });
        shown(
            SingleChildScrollView::new()
                .controller(outer.clone())
                .child(Column::new(vec![
                    strip.boxed(),
                    SizedBox::new(SIDE, 2900.0).boxed(),
                ])),
        )
    };
    let mut t = mount(nested(false));
    assert_eq!(
        thumb(&mut t, THUMB),
        Rect::from_ltwh(294.0, 0.0, 6.0, 30.0),
        "the outer bar follows the outer list"
    );
    inner.jump_to(1000.0).expect("no build is running");
    t.pump();
    assert_eq!(
        thumb(&mut t, THUMB),
        Rect::from_ltwh(294.0, 0.0, 6.0, 30.0),
        "the inner list neither captures nor moves the outer bar"
    );
    t.replace_root(root(nested(true)));
    outer.jump_to(1350.0).expect("no build is running");
    t.pump();
    assert_eq!(
        thumb(&mut t, THUMB),
        Rect::from_ltwh(294.0, 135.0, 6.0, 30.0),
        "the outer bar keeps following the outer list"
    );
    outer.jump_to(0.0).expect("no build is running");
    t.pump();
    // The inner strip is 300 wide over 3000 at 1000: a tenth of the width,
    // 1000 of 2700 along its 270 px of travel, at the strip's bottom.
    assert_eq!(
        thumb(&mut t, INNER_THUMB),
        Rect::from_ltwh(100.0, 94.0, 30.0, 6.0),
        "the inner bar follows the inner list"
    );
    t.finish();
}

/// A bar follows the scroll view that replaces the one it followed, and a
/// controller handed to the same scroll view.
pub(crate) fn a_bar_follows_a_replaced_scroll_view_or_controller() {
    let first = ScrollController::new();
    let second = ScrollController::new();
    second.jump_to(0.0).expect("no build is running");
    let mut t = mount(shown(column(&first, 3000.0)));
    t.replace_root(root(shown(column(&second, 3000.0))));
    second.jump_to(1350.0).expect("no build is running");
    t.pump();
    assert_eq!(
        thumb(&mut t, THUMB).top(),
        135.0,
        "the bar follows the swapped controller"
    );
    // Another tree shape: the old scroll view unmounts, a new one mounts.
    let third = ScrollController::new();
    t.replace_root(root(shown(
        SizedBox::new(SIDE, SIDE).child(column(&third, 6000.0)),
    )));
    assert_eq!(
        thumb(&mut t, THUMB),
        Rect::from_ltwh(294.0, 0.0, 6.0, 18.0),
        "the bar follows the scroll view that replaced the old one"
    );
    second.jump_to(0.0).expect("no build is running");
    third.jump_to(5700.0).expect("no build is running");
    t.pump();
    assert_close(thumb(&mut t, THUMB).bottom(), SIDE, "and only that one");
    t.finish();
}

/// A `ScrollBehavior` adds its bar to every scroll view under it, except one
/// a bar above already follows.
pub(crate) fn a_scroll_behavior_builds_the_bar_of_its_scroll_views() {
    #[derive(Debug)]
    struct Bars;
    impl ScrollBehavior for Bars {
        fn build_scrollbar(
            &self,
            _ctx: &dyn BuildContext,
            child: BoxedView,
            details: &ScrollableDetails,
        ) -> BoxedView {
            Scrollbar::for_scrollable(details, child)
                .thumb_visibility(true)
                .thumb_color(INNER_THUMB)
                .boxed()
        }
    }
    let behavior: Rc<dyn ScrollBehavior> = Rc::new(Bars);
    let scroll = ScrollController::new();
    let mut t = mount(ScrollConfiguration::new(
        Rc::clone(&behavior),
        column(&scroll, 3000.0),
    ));
    assert_eq!(
        thumb(&mut t, INNER_THUMB),
        Rect::from_ltwh(294.0, 0.0, 6.0, 30.0),
        "the behavior's bar"
    );
    scroll.jump_to(1350.0).expect("no build is running");
    t.pump();
    assert_eq!(
        thumb(&mut t, INNER_THUMB).top(),
        135.0,
        "follows its scroll view"
    );
    t.replace_root(root(ScrollConfiguration::new(
        Rc::clone(&behavior),
        shown(column(&scroll, 3000.0)),
    )));
    assert_eq!(thumb(&mut t, THUMB).top(), 135.0, "the explicit bar shows");
    assert!(
        painted(&mut t, INNER_THUMB).is_empty(),
        "and the behavior adds no second one"
    );
    // A listener between the explicit bar and its list is one more observer of the list, not
    // a wall: the bar still paints the list's position and the behavior still adds none.
    t.replace_root(root(ScrollConfiguration::new(
        Rc::clone(&behavior),
        shown(flui_widgets::ScrollListener::new(column(&scroll, 3000.0))),
    )));
    assert_eq!(
        thumb(&mut t, THUMB).top(),
        135.0,
        "the explicit bar shows over a listener"
    );
    assert!(
        painted(&mut t, INNER_THUMB).is_empty(),
        "and the behavior adds no second one under the listener"
    );
    // A listener that absorbs keeps its list from the explicit bar above it: that bar has
    // nothing to paint, and the behavior adds the list's own.
    t.replace_root(root(ScrollConfiguration::new(
        Rc::clone(&behavior),
        Scrollbar::new(flui_widgets::ScrollListener::new(column(&scroll, 3000.0)).absorb(true))
            .thumb_color(THUMB),
    )));
    assert!(
        painted(&mut t, THUMB).is_empty(),
        "a bar above an absorbing listener paints no thumb"
    );
    assert_eq!(
        thumb(&mut t, INNER_THUMB).top(),
        135.0,
        "and the behavior adds the bar of the scroll view under that listener"
    );
    // A listener alone is no bar: the scroll view under it keeps the one its behavior gives.
    t.replace_root(root(ScrollConfiguration::new(
        Rc::clone(&behavior),
        flui_widgets::ScrollListener::new(column(&scroll, 3000.0)),
    )));
    assert_eq!(
        thumb(&mut t, INNER_THUMB).top(),
        135.0,
        "the scroll view under a listener keeps its behavior's bar"
    );
    // A bar that follows another controller is not the bar of the scroll
    // view under it, which keeps the one its behavior gives it.
    let elsewhere = ScrollController::new();
    t.replace_root(root(ScrollConfiguration::new(
        Rc::clone(&behavior),
        shown(column(&scroll, 3000.0)).controller(
            elsewhere,
            flui_rendering::constraints::AxisDirection::TopToBottom,
        ),
    )));
    assert_eq!(
        thumb(&mut t, INNER_THUMB).top(),
        135.0,
        "the scroll view under a bar of another controller keeps its own bar"
    );
    t.finish();
}

/// Two scroll views under one `Scrollbar`: only the one the bar actually
/// follows (the latest attached) suppresses its `ScrollBehavior` bar; the
/// earlier one keeps its behavior bar, and drops it again if the later scroll
/// view unmounts so the outer bar takes over.
#[test]
fn a_scrollbar_over_two_scroll_views_leaves_the_earlier_one_its_behavior_bar() {
    #[derive(Debug)]
    struct Bars;
    impl ScrollBehavior for Bars {
        fn build_scrollbar(
            &self,
            _ctx: &dyn BuildContext,
            child: BoxedView,
            details: &ScrollableDetails,
        ) -> BoxedView {
            Scrollbar::for_scrollable(details, child)
                .thumb_visibility(true)
                .thumb_color(INNER_THUMB)
                .boxed()
        }
    }
    let behavior: Rc<dyn ScrollBehavior> = Rc::new(Bars);
    let first = ScrollController::new();
    let second = ScrollController::new();
    let mut t = mount(ScrollConfiguration::new(
        Rc::clone(&behavior),
        shown(flui_widgets::Row::new((
            SizedBox::new(150.0, 300.0).child(column(&first, 3000.0)),
            SizedBox::new(150.0, 300.0).child(column(&second, 3000.0)),
        ))),
    ));
    t.pump();

    // The outer bar follows `second` (right edge x=300), and `first` keeps its
    // behavior bar (right edge x=150).
    let inner = thumb(&mut t, INNER_THUMB);
    assert_close(
        inner.right(),
        150.0,
        "behavior bar is on the earlier scroll view",
    );
    assert_eq!(
        painted(&mut t, INNER_THUMB).len(),
        1,
        "only the unobserved scroll view gets a behavior bar"
    );
    let outer = thumb(&mut t, THUMB);
    assert_close(outer.right(), 300.0, "outer bar paints on the outer edge");

    first.jump_to(1350.0).expect("no build is running");
    t.pump();
    assert_close(
        thumb(&mut t, INNER_THUMB).top(),
        135.0,
        "behavior bar follows the earlier scroll view",
    );
    assert_close(
        thumb(&mut t, THUMB).top(),
        0.0,
        "outer bar still follows the later scroll view",
    );

    second.jump_to(1350.0).expect("no build is running");
    t.pump();
    assert_close(
        thumb(&mut t, THUMB).top(),
        135.0,
        "outer bar follows the later scroll view",
    );

    // Unmount `second`: the outer bar now follows `first`, so `first` drops
    // its behavior bar.
    t.replace_root(root(ScrollConfiguration::new(
        Rc::clone(&behavior),
        shown(flui_widgets::Row::new((
            SizedBox::new(150.0, 300.0).child(column(&first, 3000.0)),
        ))),
    )));
    t.pump();
    assert!(
        painted(&mut t, INNER_THUMB).is_empty(),
        "once the later scroll view unmounts, the earlier one drops its behavior bar"
    );
    assert_close(
        thumb(&mut t, THUMB).top(),
        135.0,
        "the outer bar now follows the remaining scroll view",
    );
    t.finish();
}

/// A bar told to show its thumb with no scroll view under it is a mistake
/// debug builds report: its painter panics, and the frame reports that paint
/// panic (ADR-0478).
#[cfg(debug_assertions)]
pub(crate) fn a_shown_thumb_without_a_scroll_view_fails_loudly() {
    // A bar that only shows while scrolling has nothing to report.
    mount(Scrollbar::new(SizedBox::new(SIDE, SIDE))).finish();
    let mut t = mount(shown(SizedBox::new(SIDE, SIDE)));
    let taken = t.take_paint_panics();
    let [panic] = taken.as_slice() else {
        panic!("the bar with nothing to follow panics in paint once, got {taken:?}");
    };
    assert_eq!(
        panic.render_object, "RenderCustomPaint",
        "the bar's painter reports it"
    );
    assert!(
        panic.message.contains("found no scroll view"),
        "with the mistake: {}",
        panic.message
    );
    t.finish();
}

/// A line of the wheel over the bar moves the list as far as over its
/// content, by the distances the scroll view names.
pub(crate) fn a_wheel_over_the_bar_keeps_the_scroll_views_line_distance() {
    // Each tick goes to a fresh tree, so no latch from the first carries
    // the second to the content.
    let line_at = |x: f64| {
        let scroll = ScrollController::new();
        let distances = flui_widgets::WheelScrollDistances::try_new(70.0, 10.0).expect("positive");
        let mut t = mount(shown(column(&scroll, 3000.0).wheel_distances(distances)));
        wheel_line(&mut t, x, 150.0);
        t.pump_for(Duration::from_millis(300));
        let moved = scroll.pixels();
        t.finish();
        moved
    };
    assert_close(line_at(150.0), 70.0, "a line over the content");
    assert_close(line_at(297.0), 70.0, "a line over the bar moves as far");
}

/// A bar that starts following a scroll view already under way shows for
/// that run, though no change of activity follows.
pub(crate) fn a_bar_attached_mid_scroll_shows_for_the_run_under_way() {
    let scroll = ScrollController::new();
    let layout = |with_bar: bool| {
        let beside: BoxedView = if with_bar {
            Scrollbar::new(SizedBox::new(SIDE, 100.0))
                .controller(
                    scroll.clone(),
                    flui_rendering::constraints::AxisDirection::TopToBottom,
                )
                .thumb_color(THUMB)
                .boxed()
        } else {
            SizedBox::new(SIDE, 100.0).boxed()
        };
        Column::new(vec![
            SizedBox::new(SIDE, 200.0)
                .child(column(&scroll, 3000.0))
                .boxed(),
            beside,
        ])
    };
    let mut t = mount(layout(false));
    scroll
        .animate_to(
            2000.0,
            Duration::from_secs(2),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(Duration::from_millis(100));
    assert!(scroll.position().is_scrolling(), "the run is under way");
    t.replace_root(root(layout(true)));
    t.pump_for(Duration::from_millis(400));
    assert!(scroll.position().is_scrolling(), "still under way");
    assert_eq!(painted(&mut t, THUMB).len(), 1, "the bar shows for it");
    t.finish();
}

/// A second finger that lands on the content or the track while the first
/// holds the thumb leaves the first finger's drag of the thumb as it was.
pub(crate) fn a_second_finger_leaves_the_thumb_drag_to_the_first() {
    for (name, second) in [("content", at(150.0, 150.0)), ("track", at(297.0, 250.0))] {
        let scroll = ScrollController::new();
        let mut t = mount(shown(column(&scroll, 3000.0)));
        let first_finger = HeldPointer::named("first", PointerDevice::Touch);
        let second_finger = HeldPointer::named("second", PointerDevice::Touch);
        first_finger.press(&mut t, at(297.0, 10.0));
        second_finger.press(&mut t, second);
        first_finger.move_to(&mut t, at(297.0, 60.0));
        first_finger.move_to(&mut t, at(297.0, 87.0));
        first_finger.release(&mut t);
        second_finger.release(&mut t);
        assert!(
            scroll.pixels() > 200.0,
            "{name}: the first finger dragged the thumb, to {}",
            scroll.pixels()
        );
        t.finish();
    }
}

/// `child` under the direction `rtl` names, the very same child view after
/// every change of it.
#[derive(Clone, StatefulView)]
struct Directed {
    rtl: SharedSignal<bool>,
    child: BoxedView,
}

struct DirectedState {
    rtl: Signal<bool>,
}

impl StatefulView for Directed {
    type State = DirectedState;

    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        DirectedState {
            rtl: self.rtl.bind(ctx),
        }
    }
}

impl ViewState<Directed> for DirectedState {
    fn build(&self, view: &Directed, ctx: &dyn BuildContext) -> impl IntoView {
        let direction = if self.rtl.get(ctx) {
            TextDirection::Rtl
        } else {
            TextDirection::Ltr
        };
        Directionality::new(direction, view.child.clone())
    }
}

impl std::fmt::Debug for Directed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Directed")
    }
}

impl std::fmt::Debug for DirectedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DirectedState")
    }
}

/// An explicit bar over a scroll view built once, which follows that scroll view or, while
/// `elsewhere` says so, another controller.
#[derive(Clone, StatefulView)]
struct Following {
    elsewhere: SharedSignal<bool>,
    other: ScrollController,
    child: BoxedView,
}

struct FollowingState {
    elsewhere: Signal<bool>,
}

impl StatefulView for Following {
    type State = FollowingState;

    fn create_state(&self, ctx: &dyn flui_view::LifecycleContext) -> Self::State {
        FollowingState {
            elsewhere: self.elsewhere.bind(ctx),
        }
    }
}

impl flui_view::ViewState<Following> for FollowingState {
    fn build(&self, view: &Following, ctx: &dyn BuildContext) -> impl IntoView {
        let bar = shown(view.child.clone());
        if self.elsewhere.get(ctx) {
            bar.controller(
                view.other.clone(),
                flui_rendering::constraints::AxisDirection::TopToBottom,
            )
        } else {
            bar
        }
    }
}

impl std::fmt::Debug for Following {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Following")
    }
}

impl std::fmt::Debug for FollowingState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FollowingState")
    }
}

/// A bar that turns to another controller tells the scroll view under it, though nothing
/// else of that scroll view changed: its behavior gives it a bar of its own, and takes the
/// bar away again when the explicit one comes back.
pub(crate) fn a_bar_that_turns_to_another_controller_gives_the_scroll_view_back_its_bar() {
    #[derive(Debug)]
    struct Bars;
    impl ScrollBehavior for Bars {
        fn build_scrollbar(
            &self,
            _ctx: &dyn BuildContext,
            child: BoxedView,
            details: &ScrollableDetails,
        ) -> BoxedView {
            Scrollbar::for_scrollable(details, child)
                .thumb_visibility(true)
                .thumb_color(INNER_THUMB)
                .boxed()
        }
    }
    let behavior: Rc<dyn ScrollBehavior> = Rc::new(Bars);
    let scroll = ScrollController::new();
    let elsewhere = SharedSignal::new(false);
    let mut t = mount(ScrollConfiguration::new(
        behavior,
        Following {
            elsewhere: elsewhere.clone(),
            other: ScrollController::new(),
            child: column(&scroll, 3000.0).boxed(),
        },
    ));
    assert!(
        painted(&mut t, INNER_THUMB).is_empty(),
        "the explicit bar is the scroll view's bar"
    );
    elsewhere.update(|elsewhere| *elsewhere = true);
    t.pump();
    assert_eq!(
        thumb(&mut t, INNER_THUMB),
        Rect::from_ltwh(294.0, 0.0, 6.0, 30.0),
        "the scroll view under a bar that left it has its behavior's bar"
    );
    elsewhere.update(|elsewhere| *elsewhere = false);
    t.pump();
    assert!(
        painted(&mut t, INNER_THUMB).is_empty(),
        "and loses it when the explicit bar follows it again"
    );
    t.finish();
}

/// Hovering the thumb or track, or dragging the thumb across the content,
/// shows the basic arrow cursor even when an ancestor or descendant sets
/// `CursorIcon::Text`; over the content itself, the text cursor stays.
pub(crate) fn hovering_or_dragging_the_scrollbar_uses_the_basic_cursor() {
    use flui_foundation::geometry::Offset;
    use flui_interaction::events::{
        Cursor, CursorIcon, PointerButton, PointerButtons, PointerEvent, PointerKind,
        make_down_event_for_id, make_move_event_for_id, make_up_event_for_id,
    };
    use flui_interaction::ids::PointerId;
    use flui_platform::PlatformInput;
    use flui_testing::host::{HeadlessHost, HeadlessWindow};
    use flui_widgets::MouseRegion;

    let mouse = PointerId::try_from(1).expect("nonzero pointer id");
    let hover = |host: &mut HeadlessHost, x: f64, y: f64, buttons: PointerButtons| {
        let mut event = make_move_event_for_id(mouse, Offset::new(x, y), PointerKind::Mouse)
            .expect("finite position");
        if let PointerEvent::Move(update) = &mut event {
            update.buttons = buttons;
        }
        host.dispatch(PlatformInput::Pointer(event));
    };

    // Case 1: ancestor cursor (like a multiline TextField wrapping a Scrollbar).
    let scroll = ScrollController::new();
    let mut host = HeadlessHost::new(HeadlessWindow::new(300, 300));
    host.attach(
        &root(
            MouseRegion::new()
                .cursor(CursorIcon::Text)
                .child(shown(column(&scroll, 3000.0))),
        )
        .into_view()
        .boxed(),
    )
    .expect("attaches");
    let _ = host.pump(Duration::from_millis(16));

    hover(&mut host, 100.0, 100.0, PointerButtons::NONE);
    assert_eq!(
        host.window().cursor(),
        Cursor::Icon(CursorIcon::Text),
        "content area keeps ancestor text cursor"
    );

    hover(&mut host, 297.0, 15.0, PointerButtons::NONE);
    assert_eq!(
        host.window().cursor(),
        Cursor::Icon(CursorIcon::Default),
        "hovering the thumb uses the basic cursor"
    );

    hover(&mut host, 297.0, 150.0, PointerButtons::NONE);
    assert_eq!(
        host.window().cursor(),
        Cursor::Icon(CursorIcon::Default),
        "hovering the track uses the basic cursor"
    );

    // Drag the thumb sideways across the text area: cursor stays basic while dragging.
    let down = make_down_event_for_id(mouse, Offset::new(297.0, 15.0), PointerKind::Mouse)
        .expect("finite position");
    host.dispatch(PlatformInput::Pointer(down));
    let primary = PointerButtons::only(PointerButton::PRIMARY);
    hover(&mut host, 297.0, 35.0, primary);
    hover(&mut host, 100.0, 60.0, primary);
    assert_eq!(
        host.window().cursor(),
        Cursor::Icon(CursorIcon::Default),
        "dragging the thumb keeps the basic cursor even over the content area"
    );
    let up = make_up_event_for_id(mouse, Offset::new(100.0, 60.0), PointerKind::Mouse)
        .expect("finite position");
    host.dispatch(PlatformInput::Pointer(up));
    hover(&mut host, 100.0, 60.0, PointerButtons::NONE);
    assert_eq!(
        host.window().cursor(),
        Cursor::Icon(CursorIcon::Text),
        "after release over content, ancestor text cursor returns"
    );

    // Case 2: descendant cursor (like a SelectionArea inside a Scrollbar).
    let scroll2 = ScrollController::new();
    let mut host2 = HeadlessHost::new(HeadlessWindow::new(300, 300));
    host2
        .attach(
            &root(shown(
                MouseRegion::new()
                    .cursor(CursorIcon::Text)
                    .child(column(&scroll2, 3000.0)),
            ))
            .into_view()
            .boxed(),
        )
        .expect("attaches");
    let _ = host2.pump(Duration::from_millis(16));

    hover(&mut host2, 100.0, 100.0, PointerButtons::NONE);
    assert_eq!(
        host2.window().cursor(),
        Cursor::Icon(CursorIcon::Text),
        "content area keeps descendant text cursor"
    );
    hover(&mut host2, 297.0, 15.0, PointerButtons::NONE);
    assert_eq!(
        host2.window().cursor(),
        Cursor::Icon(CursorIcon::Default),
        "hovering the thumb overrides descendant text cursor with basic cursor"
    );
}
