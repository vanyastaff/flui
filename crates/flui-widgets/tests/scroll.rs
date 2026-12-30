//! Scroll-path tests:
//!
//! 1. `SingleChildScrollView` viewport geometry.
//! 2. `ScrollController` thumb geometry helpers.
//! 3. `Scrollable` interactive drag integration (gesture → offset change).
//! 4. `ClampingScrollPhysics` hard-boundary enforcement.
//! 5. `ScrollController::animate_to` (ADR-0037) — curve-driven animation,
//!    grab-to-cancel, and jump_to-cancels-in-flight.
//!
//! The tests run on the scenario `Tester` (`show`, `stroke`, `HeldPointer`) except the ones whose
//! read or verb it lacks, which keep the widget harness (`LaidOut`; the `lay_out` entry of
//! `docs/gaps.md` lists the reads):
//!
//! - the node a platform reads, with its scroll range, its hidden flag and the actions it
//!   offers: `scrollable_accessibility_ranges_follow_the_actual_axis`,
//!   `scroll_offsets_reach_platforms_from_the_top_or_left_edge`, the five `show_on_screen_*`,
//!   `a_reader_reaches_the_row_past_a_lists_edge_and_scrolls_it_in` and
//!   `content_painted_in_view_from_a_row_past_the_edge_stays_in_reach`;
//! - a `Vsync` the test replaces or reads, and a frame at the time of the one before it:
//!   `an_active_fling_migrates_between_registries`,
//!   `replacing_vsync_releases_old_seats_and_drives_fresh_contacts`,
//!   `a_notched_wheel_run_migrates_with_its_accepted_destination` and
//!   `a_repeated_frame_does_not_cancel_viewer_inertia`;
//! - a second input device, and the removal of one (every source the tester plays is one
//!   device): `scroll_latches_are_source_local_and_device_removal_releases`;
//! - a wheel that counts detents or pages (the tester's wheel scrolls in pixels or lines): the two
//!   `wheel_*`;
//! - fingers that rest on a trackpad and lift without moving, which the tester cannot play:
//!   `resting_fingers_catch_a_fling_and_leave_wheel_easing`;
//! - the build owner's signal graph: `a_command_queued_before_mount_is_serviced_outside_build`.
//!
//! The tester reports a pointer once a frame, so a stroke whose release speed a test reads is
//! played in one step ([`HeldPointer::sweep`], [`HeldPointer::flick`]) through points a constant
//! distance apart: moves played a step each are not evenly spaced in time.

use flui_animation::__runtime::VsyncDriver;
use flui_view::LifecycleContext;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, DevicePixelRatio, Size, Vec2};

use crate::common::{LaidOut, lay_out, tight};
use crate::nested_scroll::{Device, at, line, seq, show};
use flui_animation::{Interval, SharedCurve, Vsync, curves};
use flui_objects::{
    RenderSliverConstrainedCrossAxis, RenderSliverCrossAxisGroup, RenderSliverToBoxAdapter,
};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{ActionSequence, PointerDevice, ScrollPhase, ScrollPrecision};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::Mounted;
use flui_rendering::view::{ScrollDirection, ViewportOffset};
use flui_semantics::SemanticsRole;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Keys, Wheel, tap_at};
use flui_testing::scenario::{FRAME, HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::environment::VsyncScope;
use flui_view::{IntoView, SignalWriteExt, ViewExt};
use flui_widgets::{
    BouncingScrollPhysics, ClampingScrollPhysics, Directionality, DragSlot, GestureDetector,
    NestedScroll, ScrollController, ScrollView, SharedScrollPhysics, SingleChildScrollView,
    SizedBox, Text, Transform, Wrap,
};

/// The point `(x, y)` of the window.
fn pt(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

/// A finger that goes down at the first of `points`, moves through the rest a frame each, and
/// lifts at the last while it still moves: a release that flings.
fn stroke(t: &mut Tester, points: &[(f64, f64)]) {
    let (first, rest) = points.split_first().expect("a stroke starts somewhere");
    let finger = HeldPointer::touch();
    finger.press(t, pt(first.0, first.1));
    finger.flick(t, &path(rest));
}

/// The points of a stroke.
fn path(points: &[(f64, f64)]) -> Vec<LogicalPoint> {
    points.iter().map(|&(x, y)| pt(x, y)).collect()
}

/// `steps` evenly spaced points after `(x, from)`, ending at `(x, to)`: a stroke at one speed.
fn even(x: f64, from: f64, to: f64, steps: u32) -> Vec<LogicalPoint> {
    (1..=steps)
        .map(|step| pt(x, from + (to - from) * f64::from(step) / f64::from(steps)))
        .collect()
}

/// A touch stroke up the list from 250 to 100, lifted while it moves at 3125 px/s.
fn fast_fling() -> ActionSequence {
    seq::drag(
        Device::Touch,
        &line(at(150.0, 250.0), at(150.0, 100.0), 3),
        FRAME,
        Duration::ZERO,
    )
}

/// [`stroke`] that rests at its last point before it lifts, long enough for the release to
/// carry no speed: the content stays where the drag left it.
fn drag_to_rest(t: &mut Tester, points: &[(f64, f64)]) {
    let finger = HeldPointer::touch();
    let (first, rest) = points.split_first().expect("a drag starts somewhere");
    finger.press(t, pt(first.0, first.1));
    finger.sweep(t, &path(rest));
    t.pump_for(Duration::from_millis(300));
    finger.release(t);
}

/// One wheel packet of `(dx, dy)` logical pixels with the pointer at `(x, y)`.
fn wheel(x: f64, y: f64, dx: f64, dy: f64) -> ActionSequence {
    Gesture::new()
        .wheel(Wheel::at(pt(x, y)).scroll(dx, dy))
        .build()
}

/// The key named `key` going down (`true`) or up, held by the window's input between steps.
fn key(key: &str, down: bool) -> ActionSequence {
    let keys = if down {
        Keys::new().down(key)
    } else {
        Keys::new().up(key)
    };
    Gesture::new().keys(keys).build()
}

#[derive(Clone, flui_view::prelude::StatelessView)]
pub(crate) struct FlingProfile {
    pub(crate) provider: flui_interaction::gesture::GestureSettingsProvider,
    pub(crate) child: flui_view::BoxedView,
}

impl flui_view::StatelessView for FlingProfile {
    fn build(&self, ctx: &dyn flui_view::BuildContext) -> impl IntoView {
        flui_view::environment::GestureArenaScope::new(
            flui_view::environment::GestureArenaScope::of(ctx),
            self.child.clone(),
        )
        .settings(self.provider.clone())
    }
}

/// A mouse resting over a list a finger scrolls enters nothing while the
/// scroll owns the finger, though the rows move under it every frame; once
/// the finger lifts, the next frame's refresh catches up (ADR-0208 rule 6).
pub(crate) fn hover_holds_while_a_touch_scroll_is_latched() {
    use flui_widgets::{Column, MouseRegion};

    let entered = Rc::new(RefCell::new(Vec::new()));
    let rows: Vec<_> = (0..10)
        .map(|row| {
            let entered = Rc::clone(&entered);
            MouseRegion::new()
                .on_enter(move |_, _, _| entered.borrow_mut().push(row))
                .child(SizedBox::new(300.0, 100.0))
                .boxed()
        })
        .collect();
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new().child(Column::new(rows)),
    );
    HeldPointer::mouse().move_to(&mut t, pt(150.0, 50.0));
    t.pump();
    assert_eq!(*entered.borrow(), [0], "the mouse rests over the first row");

    let mut latched = Vec::new();
    seq::drag_stepped(
        &mut t,
        Device::Touch,
        &[
            at(150.0, 280.0),
            at(150.0, 230.0),
            at(150.0, 160.0),
            at(150.0, 100.0),
        ],
        FRAME,
        FRAME * 3,
        |_| latched.clone_from(&entered.borrow()),
    );
    assert_eq!(latched, [0], "no row entered while the scroll was latched");
    t.settle();
    assert_ne!(
        *entered.borrow(),
        [0],
        "the refresh after the latch enters the row now under the mouse"
    );
    t.finish();
}

pub(crate) fn cross_axis_sliver_tracks_reconcile_weights_and_publish_child_semantics() {
    use flui_widgets::{
        Semantics, SliverConstrainedCrossAxis, SliverCrossAxisGroup, SliverCrossAxisItem,
        SliverToBoxAdapter, Viewport,
    };
    let child = |label: &str, height| {
        SliverToBoxAdapter::new().child(
            Semantics::new()
                .container(true)
                .label(label)
                .child(SizedBox::new(200.0, height)),
        )
    };
    let content = |weight, limit| {
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(0.0),
            (SliverCrossAxisGroup::new((
                SliverCrossAxisItem::content(
                    SliverConstrainedCrossAxis::try_new(limit, child("fixed", 30.0))
                        .expect("valid limit"),
                ),
                child("one share", 60.0),
                SliverCrossAxisItem::flex(
                    std::num::NonZeroU32::new(weight).expect("positive weight"),
                    child("weighted", 90.0),
                ),
            )),),
        )
    };
    // The group, and its three tracks in tree order: the limited one's adapter comes first.
    let tracks = |t: &mut Tester| {
        let group = t
            .frame()
            .only::<RenderSliverCrossAxisGroup>()
            .expect("one group");
        let limit = t
            .frame()
            .only::<RenderSliverConstrainedCrossAxis>()
            .expect("one limited track");
        let adapters = t.frame().render_all::<RenderSliverToBoxAdapter>();
        assert_eq!(adapters.len(), 3, "one adapter a track");
        (group, limit, adapters[1], adapters[2])
    };
    let mut t = show(160.0, 100.0, content(2, 40.0));
    let (group, fixed, equal, weighted) = tracks(&mut t);
    for (weight, limit, expected) in [
        (2, 40.0, (40.0, 40.0, 80.0)),
        (3, 20.0, (20.0, 35.0, 105.0)),
        (1, 200.0, (160.0, 0.0, 0.0)),
        (2, 40.0, (40.0, 40.0, 80.0)),
    ] {
        t.replace_root(crate::nested_scroll::framed(
            160.0,
            100.0,
            content(weight, limit),
        ));
        let (now_group, now_fixed, now_equal, now_weighted) = tracks(&mut t);
        assert_eq!(now_group.render, group.render);
        assert_eq!(now_fixed.render, fixed.render);
        assert_eq!(now_equal.render, equal.render);
        assert_eq!(now_weighted.render, weighted.render);
        assert_eq!(now_equal.offset.dx, expected.0);
        assert_eq!(now_weighted.offset.dx, expected.0 + expected.1);
        for (label, width) in [
            ("fixed", expected.0),
            ("one share", expected.1),
            ("weighted", expected.2),
        ] {
            assert_eq!(t.rect(&find::text(label)).width, width, "{label}");
        }
        assert_eq!(
            now_group.sliver.expect("a laid-out sliver").scroll_extent,
            90.0
        );
    }
    t.finish();
}

pub(crate) fn constrained_sliver_updates_layout_without_replacing_the_child() {
    use flui_objects::RenderConstrainedBox;
    use flui_widgets::{SliverConstrainedCrossAxis, SliverToBoxAdapter, Viewport};
    let content = |extent| {
        Viewport::new(
            flui_rendering::view::ScrollPosition::fixed(0.0),
            (SliverConstrainedCrossAxis::try_new(
                extent,
                SliverToBoxAdapter::new().child(SizedBox::new(200.0, 30.0)),
            )
            .expect("valid extent"),),
        )
    };
    // The limit and the box under its adapter: the last constrained box of the frame, the
    // first being the fixture's.
    let limited = |t: &mut Tester| {
        let limit = t
            .frame()
            .only::<RenderSliverConstrainedCrossAxis>()
            .expect("one limit");
        let child = *t
            .frame()
            .render_all::<Mounted<RenderConstrainedBox>>()
            .last()
            .expect("the sized box under the adapter");
        (limit, child)
    };
    let mut t = show(100.0, 100.0, content(40.0));
    let (limit, child) = limited(&mut t);
    for extent in [40.0, 15.5, 0.0, 200.0] {
        t.replace_root(crate::nested_scroll::framed(100.0, 100.0, content(extent)));
        let (now_limit, now_child) = limited(&mut t);
        assert_eq!(now_limit.render, limit.render);
        assert_eq!(now_child.render, child.render);
        assert_eq!(
            now_child.size.expect("a laid-out box").width,
            extent.min(100.0)
        );
        assert_eq!(
            now_limit.sliver.expect("a laid-out sliver").scroll_extent,
            30.0
        );
    }
    t.finish();
}

pub(crate) fn scrollable_accessibility_ranges_follow_the_actual_axis() {
    use flui_foundation::geometry::Axis;

    for axis in [Axis::Vertical, Axis::Horizontal] {
        let controller = ScrollController::new();
        let mut laid = lay_out(
            SingleChildScrollView::new()
                .scroll_direction(axis)
                .controller(controller.clone())
                .child(SizedBox::new(1000.0, 1000.0)),
            tight(200.0, 200.0),
        );
        laid.enable_semantics();
        laid.tick();
        assert_eq!(controller.max_scroll_extent(), 800.0, "measured viewport");
        controller.jump_to(120.0).expect("no build is running");
        laid.tick();
        let tree = laid
            .a11y_tree()
            .expect("mounted scrollable publishes actual AccessKit tree");
        let sources: Vec<_> = tree
            .raw()
            .nodes
            .iter()
            .filter(|(_, node)| node.scroll_x().is_some() || node.scroll_y().is_some())
            .collect();
        assert!(
            !sources.is_empty(),
            "native accessibility receives scroll range"
        );
        for (_, node) in sources {
            let (position, min, max, other_position, other_min, other_max) = match axis {
                Axis::Vertical => (
                    node.scroll_y(),
                    node.scroll_y_min(),
                    node.scroll_y_max(),
                    node.scroll_x(),
                    node.scroll_x_min(),
                    node.scroll_x_max(),
                ),
                Axis::Horizontal => (
                    node.scroll_x(),
                    node.scroll_x_min(),
                    node.scroll_x_max(),
                    node.scroll_y(),
                    node.scroll_y_min(),
                    node.scroll_y_max(),
                ),
            };
            assert_eq!(
                position,
                Some(120.0),
                "{axis:?}: native offset follows actual axis"
            );
            assert_eq!(min, Some(0.0), "{axis:?}: native minimum");
            assert_eq!(max, Some(800.0), "{axis:?}: native maximum");
            assert_eq!(
                (other_position, other_min, other_max),
                (None, None, None),
                "{axis:?}: orthogonal axis has no invented scroll range"
            );
        }
        controller.jump_to(240.0).expect("no build is running");
        laid.tick();
        let tree = laid.a11y_tree().expect("changed native offset republished");
        assert!(
            tree.raw().nodes.iter().any(|(_, node)| match axis {
                Axis::Vertical => node.scroll_y() == Some(240.0),
                Axis::Horizontal => node.scroll_x() == Some(240.0),
            }),
            "{axis:?}: later scrolling remains observable on the same native axis"
        );
    }
}

/// A platform reads a scroll position from the top or left edge: a
/// scrollable growing up or to the left publishes its pixels mirrored inside
/// its extent, and a platform's offset in that order is mirrored back.
pub(crate) fn scroll_offsets_reach_platforms_from_the_top_or_left_edge() {
    use flui_foundation::geometry::Axis;
    use flui_testing::a11y::{A11yPoint as Point, Action, ActionData, ActionRequest, Role, TreeId};

    for (axis, reverse) in [
        (Axis::Vertical, false),
        (Axis::Vertical, true),
        (Axis::Horizontal, false),
        (Axis::Horizontal, true),
    ] {
        let case = format!("{axis:?}, reversed {reverse}");
        let controller = ScrollController::new();
        let scrollable = SingleChildScrollView::new()
            .scroll_direction(axis)
            .reverse(reverse)
            .controller(controller.clone())
            .child(SizedBox::new(1000.0, 1000.0));
        let mut laid = lay_out(scrollable, tight(200.0, 200.0));
        laid.enable_semantics();
        laid.tick();
        controller.jump_to(120.0).expect("no build is running");
        laid.tick();
        let tree = laid.a11y_tree().expect("mounted scrollable publishes");
        let (id, view) = tree
            .raw()
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::ScrollView)
            .expect("the viewport is a scroll view");
        let published = match axis {
            Axis::Vertical => view.scroll_y(),
            Axis::Horizontal => view.scroll_x(),
        };
        let edge = if reverse { 680.0 } else { 120.0 };
        assert_eq!(published, Some(edge), "{case}: published from the edge");
        assert!(
            view.supports_action(Action::SetScrollOffset),
            "{case}: a platform can scroll to an offset"
        );
        let target = match axis {
            Axis::Vertical => Point::new(0.0, 300.0),
            Axis::Horizontal => Point::new(300.0, 0.0),
        };
        laid.invoke_semantics_action(ActionRequest {
            action: Action::SetScrollOffset,
            target_tree: TreeId::ROOT,
            target_node: *id,
            data: Some(ActionData::SetScrollOffset(target)),
        })
        .expect("the scroll view takes an offset");
        laid.tick();
        let pixels = if reverse { 500.0 } else { 300.0 };
        assert_eq!(controller.pixels(), pixels, "{case}: mirrored back");
    }
}

pub(crate) fn terminal_scroll_motion_uses_the_admitted_fling_profile() {
    let profile = |min, max| {
        flui_interaction::gesture::GestureSettings::default()
            .try_with_fling_velocity(min, max)
            .expect("valid fling range")
    };
    let source = flui_interaction::gesture::GestureSettingsSource::new(profile(50.0, 300.0));
    let controller = ScrollController::new();
    let child = SingleChildScrollView::new()
        .controller(controller.clone())
        .child(SizedBox::new(300.0, 5000.0))
        .boxed();
    let mut t = show(
        300.0,
        300.0,
        FlingProfile {
            provider: source.provider(),
            child,
        },
    );
    controller.jump_to(500.0).expect("no build is running");
    let finger = HeldPointer::touch();
    for attempt in 0..4 {
        finger.press(&mut t, pt(150.0, 250.0));
        // A sample a frame: 2500 px/s, and 25 000 px/s on the last attempt.
        let step = if attempt == 3 { 400.0 } else { 40.0 };
        finger.sweep(&mut t, &even(150.0, 250.0, 250.0 - 5.0 * step, 5));
        if attempt == 0 {
            source.replace(profile(5000.0, 5000.0));
        }
        let lifted = controller.pixels();
        finger.release(&mut t);
        t.pump();
        let coast = controller.pixels() - lifted;
        if attempt == 1 {
            assert_eq!(
                coast, 0.0,
                "next contact below its admitted minimum does not coast"
            );
            source.replace(profile(50.0, 600.0));
        } else if attempt == 3 {
            // The run coasts for 31 ms at the capped speed: 465 px at the admitted 15 000 px/s,
            // 248 at the default cap of 8000 and 775 at the stroke's own 25 000.
            assert!(
                coast > 440.0 && coast < 490.0,
                "admitted max15000 determines the coasting distance, coast {coast}"
            );
        } else {
            let bound = if attempt == 0 { 10.0 } else { 20.0 };
            assert!(
                coast > 0.0 && coast < bound,
                "attempt {attempt} uses its captured maximum, coast {coast}"
            );
            if attempt == 2 {
                source.replace(profile(50.0, 15000.0));
            }
        }
        // The run ends before the next contact, which would catch it otherwise.
        controller
            .jump_to(controller.pixels())
            .expect("no build is running");
    }
    t.finish();
}

// ============================================================================
// Viewport — Position/Fixed mode switching
// ============================================================================

// ============================================================================
// ListView / GridView — `.position()` passthrough
// ============================================================================

// ============================================================================
// ScrollController — thumb geometry helpers
// ============================================================================

// ============================================================================
// ScrollPhysics — clamping boundary enforcement
// ============================================================================

// ============================================================================
// Scrollable — drag gesture integration
// ============================================================================

/// A scroll view rebuilt along another axis, reversed or under another text direction measures its
/// content from the new edge in the render object it had, and one rebuilt as it was lays nothing
/// out.
pub(crate) fn a_rebuilt_scroll_view_measures_from_its_new_edge() {
    let view = |axis: Axis, reverse: bool, text: TextDirection| {
        Constrain::tight(Size::new(200.0, 200.0)).child(Directionality::new(
            text,
            SingleChildScrollView::new()
                .scroll_direction(axis)
                .reverse(reverse)
                .child(SizedBox::new(50.0, 30.0).child(Text::new("card"))),
        ))
    };
    let viewport = |t: &mut Tester| {
        t.frame()
            .only::<flui_objects::RenderSingleChildViewport>()
            .expect("one scroll view")
            .render
    };
    let mut t = Tester::mount(view(Axis::Vertical, false, TextDirection::Ltr));
    let mounted = viewport(&mut t);
    for (axis, reverse, text, edge) in [
        (Axis::Vertical, true, TextDirection::Ltr, (0.0, 170.0)),
        (Axis::Vertical, false, TextDirection::Rtl, (0.0, 0.0)),
        (Axis::Horizontal, false, TextDirection::Rtl, (150.0, 0.0)),
        (Axis::Horizontal, false, TextDirection::Ltr, (0.0, 0.0)),
        (Axis::Horizontal, true, TextDirection::Ltr, (150.0, 0.0)),
    ] {
        t.replace_root(view(axis, reverse, text));
        let card = t.rect(&find::text("card"));
        assert_eq!(
            (card.x, card.y),
            edge,
            "{axis:?}, reversed: {reverse}, {text:?}"
        );
        assert_eq!(viewport(&mut t), mounted, "the viewport is not remounted");
        t.replace_root(view(axis, reverse, text));
        assert_eq!(
            t.frame().report().pipeline.nodes_laid_out,
            0,
            "{axis:?}, reversed: {reverse}, {text:?}: an equal rebuild lays nothing out"
        );
    }
    t.finish();
}

/// A scroll view whose controller is seeded with a value that is not finite shows its content:
/// from the start for a NaN, which names no place, and from the end nearest to an infinite one.
pub(crate) fn a_scroll_view_shows_its_content_from_a_seed_that_is_not_finite() {
    use flui_view::BoxedView;
    use flui_widgets::{Column, ListView};

    // Ten rows of 40 in a window of 100: 300 left to scroll.
    fn row(index: usize) -> BoxedView {
        SizedBox::new(100.0, 40.0)
            .child(Text::new(format!("row {index}")))
            .boxed()
    }
    type Build = fn(ScrollController) -> BoxedView;
    let of_one_box: Build = |controller| {
        SingleChildScrollView::new()
            .controller(controller)
            .child(Column::new((0..10).map(row).collect::<Vec<_>>()))
            .boxed()
    };
    let of_a_list: Build = |controller| {
        ListView::new(40.0, (0..10).map(row).collect::<Vec<_>>())
            .controller(controller)
            .boxed()
    };
    for (what, build, seed, row, pixels) in [
        ("a scroll view", of_one_box, f64::NAN, "row 0", 0.0),
        ("a list", of_a_list, f64::NAN, "row 0", 0.0),
        ("a scroll view", of_one_box, f64::INFINITY, "row 9", 300.0),
        ("a scroll view", of_one_box, f64::NEG_INFINITY, "row 0", 0.0),
    ] {
        let controller = ScrollController::with_initial_scroll_offset(seed);
        let mut t = Tester::mount(
            Constrain::tight(Size::new(100.0, 100.0)).child(build(controller.clone())),
        );
        assert_eq!(controller.pixels(), pixels, "{what} seeded with {seed}");
        let shown = t.rect(&find::text(row));
        assert!(
            (0.0..100.0).contains(&shown.y),
            "{what} seeded with {seed}: {row} is in the window, at {shown:?}"
        );
        t.finish();
    }
}

/// Every standard scroll view scrolls itself: a drag and a wheel tick move
/// the controller it is given with no `Scrollable` around it, and `reverse`
/// turns which way a drag moves it.
pub(crate) fn standard_scroll_views_scroll_themselves() {
    use flui_rendering::delegates::SliverGridDelegateWithFixedCrossAxisCount;
    use flui_view::BoxedView;
    use flui_widgets::{AnimatedList, CustomScrollView, GridView, ListView, SliverFixedExtentList};

    fn row(index: usize) -> BoxedView {
        SizedBox::new(300.0, 50.0)
            .child(flui_widgets::Text::new(format!("row {index}")))
            .boxed()
    }
    fn rows() -> Vec<BoxedView> {
        (0..40).map(row).collect()
    }
    type Case = (
        &'static str,
        Box<dyn Fn(&ScrollController, bool) -> BoxedView>,
    );
    let cases: Vec<Case> = vec![
        (
            "ListView::builder",
            Box::new(|c, reverse| {
                ListView::builder(40, 50.0, |i| (i < 40).then(|| row(i)))
                    .controller(c.clone())
                    .reverse(reverse)
                    .boxed()
            }),
        ),
        (
            "ListView::new",
            Box::new(|c, reverse| {
                ListView::new(50.0, rows())
                    .controller(c.clone())
                    .reverse(reverse)
                    .boxed()
            }),
        ),
        (
            "GridView::builder",
            Box::new(|c, reverse| {
                GridView::builder(SliverGridDelegateWithFixedCrossAxisCount::new(1), 40, |i| {
                    (i < 40).then(|| row(i))
                })
                .controller(c.clone())
                .reverse(reverse)
                .boxed()
            }),
        ),
        (
            "CustomScrollView",
            Box::new(|c, reverse| {
                CustomScrollView::new((SliverFixedExtentList::new(50.0, rows()),))
                    .controller(c.clone())
                    .reverse(reverse)
                    .boxed()
            }),
        ),
        (
            "SingleChildScrollView",
            Box::new(|c, reverse| {
                SingleChildScrollView::new()
                    .controller(c.clone())
                    .reverse(reverse)
                    .child(SizedBox::new(300.0, 2000.0))
                    .boxed()
            }),
        ),
        (
            "AnimatedList",
            Box::new(|c, reverse| {
                AnimatedList::new(
                    0..40_usize,
                    |i| *i,
                    |i| {
                        SizedBox::new(300.0, 50.0)
                            .child(flui_widgets::Text::new(format!("row {i}")))
                    },
                )
                .item_extent_estimate(50.0)
                .controller(c.clone())
                .reverse(reverse)
                .boxed()
            }),
        ),
    ];
    for (name, build) in &cases {
        for reverse in [false, true] {
            let controller = ScrollController::new();
            let mut t = show(300.0, 300.0, build(&controller, reverse));
            assert!(
                controller.max_scroll_extent() > 0.0,
                "{name}, reverse {reverse}: the view's viewport reports its extent"
            );
            // A reversed view grows from the bottom, so a finger moving
            // down reveals more of it.
            let (from, to) = if reverse {
                (100.0, 150.0)
            } else {
                (200.0, 150.0)
            };
            drag_to_rest(&mut t, &[(150.0, from), (150.0, to)]);
            assert_eq!(
                controller.pixels(),
                50.0,
                "{name}, reverse {reverse}: a 50 px drag scrolls the view 50 px"
            );
            t.perform(&wheel(
                150.0,
                150.0,
                0.0,
                if reverse { -53.0 } else { 53.0 },
            ));
            assert_eq!(
                controller.pixels(),
                103.0,
                "{name}, reverse {reverse}: a wheel line scrolls the view"
            );
            t.finish();
        }
    }
}

/// A drag upward (finger moves toward smaller y-values, delta.dy < 0) must
/// increase the scroll offset because upward drag reveals content below the
/// current viewport position. This test FAILS if the pan callback is not
/// wired: `controller.pixels()` stays 0.0 when no gesture fires.
pub(crate) fn scrollable_drag_up_increases_scroll_offset() {
    let controller = ScrollController::new();
    let physics: SharedScrollPhysics = Rc::new(ClampingScrollPhysics::default());
    // 300px viewport, 800px content → 500px scroll extent.
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(controller.clone())
            .physics(physics)
            .child(SizedBox::new(300.0, 800.0)),
    );

    // Starting position: top of content.
    assert_eq!(controller.pixels(), 0.0, "initial scroll offset must be 0");

    // With no competing recognizer, the arena awards the drag after Down.
    // The first 50px upward move is therefore delivered in full.
    drag_to_rest(&mut t, &[(150.0, 200.0), (150.0, 150.0)]);

    assert_eq!(
        controller.pixels(),
        50.0,
        "an upward 50px finger move must increase the scroll offset by exactly 50px"
    );
    t.finish();
}

pub(crate) fn a_remaining_touch_continues_scroll_without_an_intermediate_fling() {
    // The stroke the first touch ends with flings when it is the only touch down, so the
    // stillness below is the remaining touch's doing and not a stroke too slow to fling.
    let alone = ScrollController::new();
    let mut control = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(alone.clone())
            .child(SizedBox::new(300.0, 5000.0)),
    );
    let only = HeldPointer::touch();
    only.press(&mut control, pt(150.0, 250.0));
    only.move_to(&mut control, pt(150.0, 200.0));
    only.move_to(&mut control, pt(150.0, 150.0));
    only.flick(&mut control, &even(150.0, 150.0, 90.0, 3));
    control.pump();
    control.pump();
    assert!(
        alone.pixels() > 160.0,
        "the first touch's last stroke flings when no other touch is down: {}",
        alone.pixels()
    );
    control.finish();

    let controller = ScrollController::new();
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(controller.clone())
            .child(SizedBox::new(300.0, 5000.0)),
    );
    let first = HeldPointer::named("first-touch", PointerDevice::Touch);
    let second = HeldPointer::named("second-touch", PointerDevice::Touch);
    first.press(&mut t, pt(150.0, 250.0));
    first.move_to(&mut t, pt(150.0, 200.0));
    first.move_to(&mut t, pt(150.0, 150.0));
    second.press(&mut t, pt(150.0, 60.0));
    second.move_to(&mut t, pt(150.0, 70.0));
    second.move_to(&mut t, pt(150.0, 80.0));
    assert_eq!(
        controller.pixels(),
        100.0,
        "passive touch motion does not move the active drag"
    );
    // The first touch lifts a frame after the last of three evenly spaced samples: a release
    // that flings unless another touch remains.
    first.flick(&mut t, &even(150.0, 150.0, 90.0, 3));
    t.pump();
    t.pump();
    assert_eq!(
        controller.pixels(),
        160.0,
        "first touch release must not start a ballistic run while another touch remains"
    );

    second.move_to(&mut t, pt(150.0, 90.0));
    assert_eq!(
        controller.pixels(),
        150.0,
        "handoff rebases to the successor: only its next 10px delta scrolls"
    );
    // Three more samples a frame apart: the speed the release reads is the successor's own.
    second.sweep(&mut t, &even(150.0, 90.0, 120.0, 3));
    assert_eq!(controller.pixels(), 120.0);
    second.release(&mut t);
    t.pump();
    t.pump();
    assert!(
        controller.pixels() < 120.0,
        "final fling uses the successor's downward measured history, not the first touch's upward velocity: {}",
        controller.pixels()
    );

    controller.jump_to(200.0).expect("no build is running");
    first.press(&mut t, pt(150.0, 200.0));
    // Past the slop: the drag starts from Down and applies all 30px.
    first.move_to(&mut t, pt(150.0, 170.0));
    assert_eq!(
        controller.pixels(),
        230.0,
        "reused touch identity starts a fresh drag after completion"
    );
    t.pump_for(Duration::from_millis(300));
    first.release(&mut t);
    t.finish();
}

// ============================================================================
// Scrollable — fling ballistic simulation integration
// ============================================================================

/// Wrap `widget` in a [`VsyncScope`] so its `ScrollableState::init_state` can
/// register the fling controller, then lay it out under `constraints` with a
/// gesture arena. Adopts the same vsync in the tree binding so
/// [`LaidOut::pump_for`] ticks the fling animation deterministically.
fn fling_scoped(
    widget: impl flui_view::View,
    vsync: Vsync,
    constraints: BoxConstraints,
) -> LaidOut {
    let wrapped = VsyncScope::new(vsync.clone(), widget);
    let mut scoped = lay_out(wrapped, constraints);
    scoped.adopt_vsync(vsync).expect("clock admission");
    scoped
}

/// A 300 px viewport over 5000 px of content that `controller` scrolls.
fn long_list(controller: &ScrollController) -> SingleChildScrollView {
    SingleChildScrollView::new()
        .controller(controller.clone())
        .child(SizedBox::new(300.0, 5000.0))
}

/// After a pan gesture ends with sufficient velocity the scroll offset must
/// continue to advance beyond the release position when the binding pumps
/// animation frames — confirming that the fling animation controller is wired
/// to the scroll controller and the vsync is driving it.
pub(crate) fn scrollable_fling_advances_offset_past_release() {
    let controller = ScrollController::new();
    // A long extent keeps the fling off the boundary: the test observes forward motion, not
    // clamping.
    let mut t = show(300.0, 300.0, long_list(&controller));

    // An upward drag well past the slop, lifted while it moves: the release starts the fling.
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    finger.sweep(&mut t, &even(150.0, 250.0, 150.0, 4));
    let pixels_at_release = controller.pixels();
    assert!(
        pixels_at_release > 0.0,
        "pan drag must advance the offset before release; got {pixels_at_release}"
    );
    finger.release(&mut t);
    t.pump();
    t.pump();

    assert!(
        controller.pixels() > pixels_at_release,
        "scroll offset must continue past the release position after two fling frames; \
         release={pixels_at_release:.1}, now={:.1}",
        controller.pixels()
    );
    t.finish();
}

/// A page the finger throws goes on in the first frame after the finger lifts: no frame of the
/// fling shows the page where the one before it did.
///
/// Red-check:
/// ```diff
/// src/scroll/scroll_owner.rs
/// -                self.fling.animate_with_at_once(simulation)
/// +                self.fling.animate_with(simulation)
/// ```
pub(crate) fn a_fling_goes_on_in_the_first_frame_after_the_finger_lifts() {
    let controller = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&controller));
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    let mut shown = vec![controller.pixels()];
    for to in even(150.0, 250.0, 150.0, 4) {
        finger.sweep(&mut t, &[to]);
        shown.push(controller.pixels());
    }
    let lifted = shown.len();
    finger.release(&mut t);
    shown.push(controller.pixels());
    for _ in 0..4 {
        t.pump();
        shown.push(controller.pixels());
    }
    let steps: Vec<f64> = shown.windows(2).map(|pair| pair[1] - pair[0]).collect();
    let flung = &steps[lifted - 1..];
    assert!(flung.iter().all(|step| *step > 0.0), "{steps:?}");
    // It slows down from the start and never catches up a frame that was lost.
    assert!(flung.is_sorted_by(|one, next| one >= next), "{steps:?}");
    t.finish();
}

/// A finger that moves and lifts between two frames, as a fast touch panel tells it: the next frame
/// shows the move alone, and the fling goes on from there without a leap.
///
/// Red-check:
/// ```diff
/// src/scroll/scroll_owner.rs
/// -            if is_moved {
/// +            if false && is_moved {
///                  self.fling.animate_with(simulation)
/// ```
pub(crate) fn a_finger_that_moves_and_lifts_in_one_frame_adds_no_step() {
    use flui_testing::host::{HeadlessHost, HeadlessWindow};
    use flui_testing::replay::TouchScript;

    let controller = ScrollController::new();
    let mut host = HeadlessHost::new(HeadlessWindow::new(300, 300));
    host.attach(&long_list(&controller)).expect("a fresh host");
    let _ = host.pump(FRAME);
    let height = |step: u32| at(150.0, 250.0 - 20.0 * f64::from(step));
    let mut drag = TouchScript::new("a drag").down(1, height(0));
    for step in 1..=5 {
        drag = drag.wait(FRAME).move_to(1, height(step)).frame();
    }
    let lift = drag.wait(FRAME).move_to(1, height(6)).up(1);
    host.run_script(&lift.build().expect("a script"));
    let dragged = controller.pixels();
    let mut shown = Vec::new();
    for passed in [Duration::ZERO, FRAME, FRAME, FRAME] {
        let _ = host.pump(passed);
        shown.push(controller.pixels());
    }
    assert_eq!(shown[0], dragged, "the finger's own step alone");
    let steps: Vec<f64> = shown.windows(2).map(|pair| pair[1] - pair[0]).collect();
    // The finger went 20 a frame.
    assert!(
        steps.iter().all(|step| *step > 10.0 && *step < 21.0),
        "{steps:?}"
    );
}

/// A fling whose list measures itself anew under it goes on at its speed: a run rebuilt for other
/// extents neither stands for a frame nor runs ahead.
///
/// Red-check:
/// ```diff
/// src/scroll/scroll_owner.rs
/// -                self.fling.animate_with_at_once(simulation)
/// +                self.fling.animate_with(simulation)
/// ```
pub(crate) fn a_fling_rebuilt_every_frame_keeps_its_speed() {
    use crate::nested_scroll::framed;
    let flung = |growth: f64| {
        let controller = ScrollController::new();
        let list = |extent: f64| {
            SingleChildScrollView::new()
                .controller(controller.clone())
                .child(SizedBox::new(300.0, extent))
        };
        let mut t = show(300.0, 300.0, list(5000.0));
        let finger = HeldPointer::touch();
        finger.press(&mut t, pt(150.0, 250.0));
        finger.sweep(&mut t, &even(150.0, 250.0, 150.0, 5));
        finger.release(&mut t);
        let mut shown = vec![controller.pixels()];
        for frame in 1..=6 {
            let extent = 5000.0 + growth * f64::from(frame);
            t.replace_root(framed(300.0, 300.0, list(extent)));
            t.pump();
            shown.push(controller.pixels());
        }
        t.finish();
        shown
    };
    let (kept, rebuilt) = (flung(0.0), flung(10.0));
    for (kept, rebuilt) in kept.iter().zip(&rebuilt) {
        assert!((kept - rebuilt).abs() < 1.0, "{kept} and {rebuilt}");
    }
}

/// A fling whose scrollable moves to another frame registry goes on under it, and stops
/// publishing once the scrollable is removed.
pub(crate) fn an_active_fling_migrates_between_registries() {
    let controller = ScrollController::new();
    // Large extent prevents the fling from hitting the boundary on the first
    // frame — we want to observe forward motion, not clamping.
    controller
        .update_dimensions(300.0, 0.0, 4700.0)
        .expect("ordered extents");

    let vsync = Vsync::new();
    let widget = long_list(&controller);

    let mut scoped = fling_scoped(widget.clone(), vsync.clone(), tight(300.0, 300.0));

    // Upward drag well past the 18 px slop to establish a recognizable fling
    // velocity. The first move crosses slop (drag on_start). The second fires
    // drag on_update, advancing the offset. The pointer_up triggers drag on_end
    // which calls animate_with on the fling controller.
    scoped.dispatch_pointer_down(150.0, 250.0);
    scoped.dispatch_pointer_move(150.0, 180.0); // 70 px upward: slop-crossing
    scoped.dispatch_pointer_move(150.0, 150.0); // 30 px more: drag on_update
    scoped.dispatch_pointer_up(150.0, 150.0);

    let pixels_at_release = controller.pixels();
    // First pump: vsync detects the new run generation from `animate_with` and
    // anchors the run start at t=0. The controller ticks at elapsed=0, which
    // gives x(0) = start (the release position). No net advance yet.
    scoped.pump_for(Duration::from_millis(16));
    // Second pump: advances to t=16 ms. The ballistic simulation gives
    // x(0.016) > start (friction deceleration carries the position forward).
    scoped.pump_for(Duration::from_millis(16));
    assert!(
        controller.pixels() > pixels_at_release,
        "the fling runs before its registry is replaced"
    );

    let before = controller.pixels();
    assert!(vsync.has_running());
    let next = Vsync::new();
    scoped.pump_widget(VsyncScope::new(next.clone(), widget));
    assert!(
        vsync.is_empty(),
        "fling owner withdraws its old registry seat"
    );
    scoped
        .adopt_vsync(next.clone())
        .expect("replacement clock admission");
    scoped.pump_for(Duration::ZERO);
    assert!((controller.pixels() - before).abs() < 1e-8);
    scoped.pump_for(Duration::from_millis(16));
    assert!(
        controller.pixels() > before,
        "the transferred fling continues scrolling"
    );
    assert!(next.has_running());
    scoped.pump_widget(SizedBox::shrink());
    assert!(next.is_empty());
    let retired = controller.pixels();
    scoped.pump_for(Duration::from_secs(1));
    assert_eq!(
        controller.pixels(),
        retired,
        "removed fling stops publishing scroll offsets"
    );
}

/// Bouncing physics allows the drag to carry the scroll position past
/// `max_scroll_extent` with spring damping. On release, a
/// spring springs the position back to the boundary. After
/// enough frames the position must be within 1 px of `max_scroll_extent`.
pub(crate) fn bouncing_physics_fling_springs_back_after_overscroll() {
    let controller = ScrollController::new();
    let max_extent = 500.0_f64;
    let physics: SharedScrollPhysics = Rc::new(BouncingScrollPhysics::new());
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(controller.clone())
            .physics(physics)
            .child(SizedBox::new(300.0, 800.0)),
    );

    // Pre-position the scroll just below max_extent so a moderate in-bounds
    // upward drag pushes it past the boundary under bouncing physics.
    controller.jump_to(480.0).expect("no build is running");

    // Upward drag past slop, then a further in-bounds move that applies
    // `apply_boundary_conditions` and lets pixels exceed max_extent, damped
    // by the overscroll resistance. The release sees pixels past max_extent
    // and returns a spring simulation that springs the position back to it.
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    finger.move_to(&mut t, pt(150.0, 180.0));
    finger.move_to(&mut t, pt(150.0, 120.0));
    assert!(
        controller.pixels() > max_extent,
        "the drag carries the offset past the edge: {}",
        controller.pixels()
    );
    finger.release(&mut t);

    // 1.6 s is enough for the critically damped spring to settle.
    t.pump_for(Duration::from_millis(1600));

    let final_pixels = controller.pixels();
    assert!(
        final_pixels <= max_extent + 1.0,
        "bouncing spring-back must return scroll to within 1 px of max_extent ({max_extent}); \
         got {final_pixels:.3}"
    );
    t.finish();
}

// ============================================================================
// Scrollable — animate_to (ADR-0037)
// ============================================================================

pub(crate) fn scrollable_retarget_preserves_the_position_velocity() {
    assert_scroll_retarget_preserves_velocity(|_| 100.0);
}

pub(crate) fn scrollable_retarget_at_the_current_position_brakes_continuously() {
    assert_scroll_retarget_preserves_velocity(std::convert::identity);
}

fn assert_scroll_retarget_preserves_velocity(target: fn(f64) -> f64) {
    let controller = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&controller));
    controller
        .animate_to(
            1000.0,
            Duration::from_secs(1),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(Duration::from_millis(1));
    t.pump_for(Duration::from_millis(250));
    let h = Duration::from_micros(100);
    let previous = controller.pixels();
    t.pump_for(h);
    let seam = controller.pixels();
    let arriving = (seam - previous) / h.as_secs_f64();
    assert!(arriving > 100.0, "the mounted position was moving");
    let target = target(seam);
    controller
        .animate_to(
            target,
            Duration::from_secs(1),
            SharedCurve::new(curves::EASE_IN),
        )
        .expect("no build is running");
    assert!((controller.pixels() - seam).abs() < 1e-12);
    assert!(controller.position().is_scrolling());
    t.pump_for(h);
    let departing = (controller.pixels() - seam) / h.as_secs_f64();
    assert!(
        (departing - arriving).abs() < 1.0,
        "scroll retarget must inherit velocity: before {arriving}, after {departing}"
    );
    t.pump_for(Duration::from_secs(2));
    assert_eq!(controller.pixels(), target);
    assert!(!controller.position().is_scrolling());
    t.finish();
}

/// Jumping cancels before another frame can publish the displaced run's value.
pub(crate) fn scrollable_jump_to_during_animate_to_cancels_it_synchronously() {
    let controller = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&controller));

    controller
        .animate_to(
            1000.0,
            Duration::from_millis(300),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build is running");
    // `animate_to` queues a command: the first frame's rebuild services it, the second
    // anchors the new run at `t = 0`, and the third is the first tick that advances the value.
    t.pump_for(FRAME * 3);
    assert!(
        controller.pixels() > 0.0 && controller.pixels() < 1000.0,
        "sanity: the animation must be in flight before jump_to"
    );

    controller.jump_to(42.0).expect("no build is running");
    assert_eq!(
        controller.pixels(),
        42.0,
        "jump_to must move to its own target immediately"
    );

    // The very next frame tick must NOT resume the old animation — if the
    // cancellation were only queued (not synchronous), this frame's tick step
    // (which runs BEFORE the rebuild that would service the queued Cancel)
    // would advance the still-running fling controller once more, stomping
    // the 42.0 this assertion checks.
    t.pump();
    assert_eq!(
        controller.pixels(),
        42.0,
        "the frame immediately after jump_to must not have resumed the \
         canceled animate_to even transiently; got {:.2}",
        controller.pixels()
    );

    t.pump_for(FRAME * 10);
    assert_eq!(
        controller.pixels(),
        42.0,
        "a jump_to mid-animate_to must cancel the run for good — later frames \
         must not resume driving toward the original 1000.0 target; got {:.2}",
        controller.pixels()
    );
    t.finish();
}

// ============================================================================
// Scrollbar — thumb drag
// ============================================================================

pub(crate) fn replacing_pending_scroll_motion_delivers_and_recovers_after_user_failure() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct RetiringCurve {
        drops: Arc<AtomicUsize>,
        fails: bool,
    }

    impl flui_animation::Curve for RetiringCurve {
        fn transform(&self, progress: f64) -> f64 {
            curves::LINEAR.transform(progress)
        }
    }

    impl Drop for RetiringCurve {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
            assert!(!self.fails, "pending scroll curve retirement failure");
        }
    }

    struct RetiringObserver(Arc<AtomicUsize>);
    impl RetiringObserver {
        fn observe(&self) {
            assert_eq!(self.0.load(Ordering::SeqCst), 0);
        }
    }
    impl Drop for RetiringObserver {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    for jumps in [false, true] {
        for (retirement_fails, notification_fails) in
            [(false, false), (true, false), (false, true), (true, true)]
        {
            let controller = ScrollController::new();
            controller
                .update_dimensions(300.0, 0.0, 4700.0)
                .expect("ordered extents");
            let drops = Arc::new(AtomicUsize::new(0));
            controller
                .animate_to(
                    100.0,
                    Duration::from_secs(1),
                    SharedCurve::new(RetiringCurve {
                        drops: Arc::clone(&drops),
                        fails: retirement_fails,
                    }),
                )
                .expect("no build is running");
            let attempts = Rc::new(Cell::new(0));
            let calls = Rc::clone(&attempts);
            let listenable = controller.listenable();
            let listener = listenable.listen(Rc::new(move || {
                calls.set(calls.get() + 1);
                assert!(!notification_fails, "pending scroll notification failure");
            }));
            let observer_drops = Arc::new(AtomicUsize::new(0));
            let observer = RetiringObserver(Arc::clone(&observer_drops));
            let identity = Rc::new(RefCell::new(None::<flui_foundation::Subscription>));
            let owned_identity = Rc::clone(&identity);
            let self_removing = listenable.listen(Rc::new(move || {
                observer.observe();
                // The withdrawal detaches through the subscription's own
                // channel, so the retired callback destroys at the tail.
                drop(owned_identity.borrow_mut().take());
            }));
            *identity.borrow_mut() = Some(self_removing);
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if jumps {
                    controller.jump_to(200.0).expect("no build is running");
                } else {
                    controller
                        .animate_to(
                            200.0,
                            Duration::from_secs(1),
                            SharedCurve::new(curves::LINEAR),
                        )
                        .expect("no build is running");
                }
            }));
            assert_eq!(
                drops.load(Ordering::SeqCst),
                1,
                "the outgoing curve is dropped whatever failure the replacement reports"
            );
            assert_eq!(attempts.get(), 1, "accepted replacement is delivered");
            assert_eq!(
                observer_drops.load(Ordering::SeqCst),
                1,
                "the withdrawn observer is dropped whatever failure the replacement reports"
            );
            if retirement_fails || notification_fails {
                assert_scroll_failure(
                    &outcome.expect_err("authored failure propagates after delivery"),
                    if retirement_fails && !(jumps && notification_fails) {
                        "pending scroll curve retirement failure"
                    } else {
                        "pending scroll notification failure"
                    },
                );
            } else {
                assert!(outcome.is_ok(), "healthy replacement completes");
            }
            listener.detach();
            let mut t = show(300.0, 300.0, long_list(&controller));
            t.pump_for(Duration::from_secs(2));
            assert_eq!(
                controller.pixels(),
                200.0,
                "mounted consumer keeps accepted command"
            );
            controller.jump_to(75.0).expect("no build is running");
            controller
                .animate_to(
                    280.0,
                    Duration::from_secs(1),
                    SharedCurve::new(curves::LINEAR),
                )
                .expect("no build is running");
            t.pump_for(Duration::from_millis(400));
            assert!(
                controller.pixels() > 75.0 && controller.pixels() < 280.0,
                "a fresh mounted run advances after containment"
            );
            t.pump_for(Duration::from_secs(2));
            assert_eq!(controller.pixels(), 280.0, "fresh motion completes");
            t.finish();
        }
    }
}

pub(crate) fn stopping_scroll_motion_preserves_commands_admitted_by_activity_observers() {
    for newer_jumps in [false, true] {
        let controller = ScrollController::new();
        let mut t = show(300.0, 300.0, long_list(&controller));
        controller
            .animate_to(
                1000.0,
                Duration::from_secs(1),
                SharedCurve::new(curves::LINEAR),
            )
            .expect("no build is running");
        t.pump_for(Duration::from_millis(200));
        assert!(
            controller.pixels() > 0.0 && controller.position().is_scrolling(),
            "mounted driver is active before cancellation"
        );
        let armed = Rc::new(Cell::new(true));
        let once = Rc::clone(&armed);
        let reentry = controller.clone();
        let listener = controller
            .position()
            .add_activity_listener(Rc::new(move || {
                if !reentry.position().is_scrolling() && once.replace(false) {
                    if newer_jumps {
                        reentry.jump_to(325.0).expect("no build is running");
                    } else {
                        reentry
                            .animate_to(
                                275.0,
                                Duration::from_secs(1),
                                SharedCurve::new(curves::LINEAR),
                            )
                            .expect("no build is running");
                    }
                }
            }));
        controller.jump_to(200.0).expect("no build is running");
        assert!(
            !armed.get(),
            "actual cancellation delivered the activity callback"
        );
        if newer_jumps {
            assert_eq!(
                controller.pixels(),
                325.0,
                "newer jump survives outer cancellation"
            );
        }
        t.pump_for(Duration::from_secs(2));
        assert_eq!(
            controller.pixels(),
            if newer_jumps { 325.0 } else { 275.0 },
            "newer mounted command survives the older cancellation tail"
        );
        listener.detach();
        t.finish();
    }
}

pub(crate) fn retiring_scroll_curves_preserves_newer_reentrant_commands() {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicUsize, Ordering};

    thread_local! {
        #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
        static REENTRY: RefCell<Option<(ScrollController, bool)>> = const { RefCell::new(None) };
    }
    struct ReentrantCurve(Arc<AtomicUsize>);
    impl flui_animation::Curve for ReentrantCurve {
        fn transform(&self, progress: f64) -> f64 {
            curves::LINEAR.transform(progress)
        }
    }
    impl Drop for ReentrantCurve {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
            let (controller, jumps) = REENTRY
                .with(|slot| slot.borrow_mut().take())
                .expect("armed owner-local curve retirement");
            if jumps {
                controller.jump_to(325.0).expect("no build is running");
            } else {
                controller
                    .animate_to(
                        275.0,
                        Duration::from_secs(1),
                        SharedCurve::new(curves::LINEAR),
                    )
                    .expect("no build is running");
            }
        }
    }
    for mounted in [false, true] {
        for outer_jumps in [false, true] {
            for newer_jumps in [false, true] {
                let controller = ScrollController::new();
                controller
                    .update_dimensions(300.0, 0.0, 4700.0)
                    .expect("ordered extents");
                let drops = Arc::new(AtomicUsize::new(0));
                let mut mounted_scene = mounted.then(|| show(300.0, 300.0, long_list(&controller)));
                controller
                    .animate_to(
                        100.0,
                        Duration::from_secs(1),
                        SharedCurve::new(ReentrantCurve(Arc::clone(&drops))),
                    )
                    .expect("no build is running");
                if let Some(t) = &mut mounted_scene {
                    t.pump_for(Duration::from_millis(200));
                    assert!(
                        controller.position().is_scrolling(),
                        "custom curve drives mounted motion"
                    );
                }
                REENTRY.with(|slot| *slot.borrow_mut() = Some((controller.clone(), newer_jumps)));
                if outer_jumps {
                    controller.jump_to(200.0).expect("no build is running");
                } else {
                    controller
                        .animate_to(
                            200.0,
                            Duration::from_secs(1),
                            SharedCurve::new(curves::LINEAR),
                        )
                        .expect("no build is running");
                }
                assert_eq!(
                    drops.load(Ordering::SeqCst),
                    1,
                    "outgoing destruction actually reenters"
                );
                assert!(REENTRY.with(|slot| slot.borrow().is_none()));
                let mut t =
                    mounted_scene.unwrap_or_else(|| show(300.0, 300.0, long_list(&controller)));
                t.pump_for(Duration::from_secs(2));
                let expected = if newer_jumps { 325.0 } else { 275.0 };
                assert_eq!(
                    controller.pixels(),
                    expected,
                    "mounted consumer retains the newest command"
                );
                t.pump_for(Duration::from_secs(2));
                assert_eq!(controller.pixels(), expected, "older command cannot resume");
                t.finish();
            }
        }
    }
}

// ============================================================================
// Hit-test transform-stack composition through the sliver hit-test walk
// ============================================================================
//
// `PipelineOwner::hit_test_sliver_subtree` computes each child's position and
// recurses into it, but (before the fix this section pins down) never pushed
// the paint offset it consumed onto the `HitTestResult` transform stack --
// unlike the box-side walk, which does for `RenderBox` ancestors
// (`crates/flui-rendering/src/pipeline/owner/hit_test.rs`). A `Listener`
// living anywhere below a sliver therefore received the raw, un-localized
// GLOBAL dispatch position instead of one local to its own box -- wrong for
// any sliver whose child paints at a nonzero offset, the common case for a
// scrolled list.
//
// The invariant is that a tap's `localPosition` stays scroll-correct through
// nested slivers. FLUI has no `SliverMainAxisGroup` yet, so these regression
// tests reproduce the class of defect through the sliver widgets FLUI
// does have: `ListView` (the sliver->box leg, under a real scroll offset,
// vertical and horizontal), `SliverPadding` wrapping a `SliverToBoxAdapter`
// (the sliver->sliver leg), and a reversed `AxisDirection` (the sliver->box
// leg's sign, not just its axis).

// ============================================================================
// Scrollable — scroll-activity signal
// ============================================================================

/// The scroll-activity signal across a full gesture: idle before, live
/// from the grab with the user's direction recorded, live through the
/// ballistic run past the release, and idle again — direction reset — once
/// the run settles. The signal a floating header's snap trigger keys on.
pub(crate) fn scroll_activity_tracks_the_whole_gesture_lifecycle() {
    let controller = ScrollController::new();
    let position = controller.position();
    let mut t = show(300.0, 300.0, long_list(&controller));

    assert!(!position.is_scrolling(), "idle before any gesture");
    assert_eq!(position.user_scroll_direction(), ScrollDirection::Idle);

    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    finger.move_to(&mut t, pt(150.0, 180.0)); // slop-crossing: drag on_start
    assert!(
        position.is_scrolling(),
        "the grab begins the scroll activity"
    );
    finger.move_to(&mut t, pt(150.0, 150.0)); // drag on_update
    assert_eq!(
        position.user_scroll_direction(),
        ScrollDirection::Reverse,
        "an upward finger drag increases the offset — Reverse"
    );
    finger.release(&mut t);

    // Whether the release produced a ballistic run (fast release) or not,
    // the signal must return to idle once everything settles; the bounded
    // pump keeps a stuck-true regression a loud failure, not a hang.
    let mut frames = 0;
    while position.is_scrolling() && frames < 2_000 {
        t.pump();
        frames += 1;
    }
    assert!(
        !position.is_scrolling(),
        "the activity must end after the release settles (still scrolling \
         after {frames} frames)"
    );
    assert_eq!(
        position.user_scroll_direction(),
        ScrollDirection::Idle,
        "ending the scroll resets the direction"
    );
    t.finish();
}

// ============================================================================
// Scrollable — arbitrated pointer-signal (wheel) routing
// ============================================================================

/// Two vertically nested scrollables: the outer's 300×300 viewport holds a
/// 300×200 inner scrollable at the top of its content.
///
/// outer content = Column[SizedBox(300×200){inner Scrollable}, 300×4800
/// filler], inner content = 300×1000, so the inner can travel 0..=800 and
/// the outer 0..=4700.
fn nested_scroll_views(
    outer: &ScrollController,
    inner: &ScrollController,
) -> SingleChildScrollView {
    let inner_scrollable = SingleChildScrollView::new()
        .controller(inner.clone())
        .child(SizedBox::new(300.0, 1000.0));
    SingleChildScrollView::new()
        .controller(outer.clone())
        .child(flui_widgets::Column::new(vec![
            SizedBox::new(300.0, 200.0)
                .child(inner_scrollable)
                .into_view()
                .boxed(),
            SizedBox::new(300.0, 4800.0).into_view().boxed(),
        ]))
}

/// [`nested_scroll_views`] on the widget harness, for the wheel events the tester cannot send.
fn nested_scrollables(outer: &ScrollController, inner: &ScrollController, vsync: Vsync) -> LaidOut {
    outer
        .update_dimensions(300.0, 0.0, 4700.0)
        .expect("ordered extents");
    inner
        .update_dimensions(200.0, 0.0, 800.0)
        .expect("ordered extents");
    let wrapped = VsyncScope::new(vsync.clone(), nested_scroll_views(outer, inner));
    let mut scoped = lay_out(wrapped, tight(300.0, 300.0));
    scoped.adopt_vsync(vsync).expect("clock admission");
    scoped
}

/// One wheel tick over nested scrollables moves ONLY the innermost one that
/// can move — the pointer-signal arbitration contract: every scrollable
/// on the hit path registers interest, the first (leaf-most) registrant wins,
/// and the rest never act. Without arbitration
/// the same tick advances BOTH controllers (issue #717's double-scroll).
pub(crate) fn a_wheel_tick_over_nested_scrollables_moves_only_the_inner() {
    let outer = ScrollController::new();
    let inner = ScrollController::new();
    let mut t = show(300.0, 300.0, nested_scroll_views(&outer, &inner));

    // Over the inner scrollable (its region is 0..200 in root coordinates).
    t.perform(&wheel(150.0, 100.0, 0.0, 53.0));

    assert_eq!(
        inner.pixels(),
        53.0,
        "the inner scrollable claims the tick and scrolls"
    );
    assert_eq!(
        outer.pixels(),
        0.0,
        "the outer scrollable must NOT also scroll — the inner claimed the tick"
    );
    t.finish();
}

fn phased_scroll(
    y: f64,
    dy: f64,
    phase: Option<flui_interaction::events::pointer::ScrollPhase>,
    device: u64,
) -> flui_interaction::events::PointerEvent {
    use flui_interaction::events::pointer::*;
    let pointer = PointerSource::new(
        PointerId::try_from(1_u64).expect("pointer"),
        PointerKind::Mouse,
    )
    .with_device(DeviceId::try_from(device).expect("actual source"));
    let mut event = ScrollEvent::new(
        pointer,
        flui_platform::EventTime::from_nanos(0),
        PointerPosition::try_new(flui_foundation::geometry::Point::new(150.0, y))
            .expect("finite focal point"),
        ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, dy).expect("finite scroll"),
    );
    event.phase = phase;
    PointerEvent::Scroll(event)
}

/// One step of a scroll gesture, the pointer at `(150, y)`: `dy` logical pixels in `phase`.
fn phased(y: f64, dy: f64, phase: ScrollPhase) -> ActionSequence {
    Gesture::new()
        .wheel(Wheel::at(pt(150.0, y)).in_phase(phase, 0.0, dy))
        .build()
}

/// The same native gesture cannot jump into an ancestor at the child's edge.
pub(crate) fn nested_scroll_sequence_keeps_its_first_consumptive_target() {
    let outer = ScrollController::new();
    let inner = ScrollController::new();
    let mut t = show(300.0, 300.0, nested_scroll_views(&outer, &inner));
    inner
        .jump_to(inner.max_scroll_extent() - 20.0)
        .expect("no build is running");
    t.perform(&phased(100.0, 20.0, ScrollPhase::Began));
    assert_eq!(inner.pixels(), inner.max_scroll_extent());
    t.perform(&phased(100.0, 30.0, ScrollPhase::Changed));
    assert_eq!(
        outer.pixels(),
        0.0,
        "reaching the edge does not chain the same gesture into the ancestor"
    );
    t.perform(&phased(100.0, 0.0, ScrollPhase::Ended));
    t.perform(&phased(100.0, 30.0, ScrollPhase::Began));
    assert_eq!(
        outer.pixels(),
        30.0,
        "the next gesture selects the first target that can actually move"
    );
    inner.jump_to(0.0).expect("no build is running");
    t.perform(&phased(100.0, 30.0, ScrollPhase::Changed));
    assert_eq!(
        inner.pixels(),
        0.0,
        "a newly eligible descendant cannot steal an already claimed stream"
    );
    assert_eq!(outer.pixels(), 60.0);
    t.finish();
}

pub(crate) fn scroll_latch_survives_focal_motion_and_releases_on_cancel() {
    let outer = ScrollController::new();
    let inner = ScrollController::new();
    let mut t = show(300.0, 300.0, nested_scroll_views(&outer, &inner));
    t.perform(&phased(100.0, 53.0, ScrollPhase::Began));
    t.perform(&phased(250.0, 30.0, ScrollPhase::Changed));
    assert_eq!(
        inner.pixels(),
        83.0,
        "the exact first claimant receives later focal motion outside its viewport"
    );
    assert_eq!(outer.pixels(), 0.0);
    t.perform(&phased(250.0, 0.0, ScrollPhase::Cancelled));
    t.perform(&phased(250.0, 30.0, ScrollPhase::Began));
    assert_eq!(
        outer.pixels(),
        30.0,
        "cancellation releases the next fresh claim"
    );
    t.finish();
}

/// A wheel burst ends after the preset's contactless idle time on the owner
/// clock; a phased source that began and never ended (Wayland) after the
/// longer phased time (ADR-0209 §5).
pub(crate) fn phase_less_scroll_latch_expires_on_owner_clock_inactivity() {
    let settings = flui_interaction::gesture::GestureSettings::default();
    let millisecond = Duration::from_millis(1);
    let packet = |y: f64, dy: f64, phase: Option<ScrollPhase>| {
        let wheel = Wheel::at(pt(150.0, y));
        let wheel = match phase {
            Some(phase) => wheel.in_phase(phase, 0.0, dy),
            None => wheel.scroll(0.0, dy),
        };
        Gesture::new().wheel(wheel).build()
    };
    for (phase, idle) in [
        (None, settings.contactless_latch_idle()),
        (Some(ScrollPhase::Changed), settings.phased_latch_idle()),
    ] {
        let outer = ScrollController::new();
        let inner = ScrollController::new();
        let mut t = show(300.0, 300.0, nested_scroll_views(&outer, &inner));
        let first = phase.map(|_| ScrollPhase::Began);
        // A packet plays one frame after the call that sends it, so a pause of `idle - FRAME`
        // puts two packets exactly `idle` apart.
        t.perform(&packet(100.0, 53.0, first));
        t.pump_for(idle.saturating_sub(FRAME + millisecond));
        t.perform(&packet(250.0, 30.0, phase));
        assert_eq!(
            inner.pixels(),
            83.0,
            "{phase:?}: a burst remains latched just before the inactivity boundary"
        );
        assert_eq!(outer.pixels(), 0.0);
        t.pump_for(idle.saturating_sub(FRAME));
        t.perform(&packet(250.0, 30.0, phase));
        assert_eq!(
            outer.pixels(),
            30.0,
            "{phase:?}: {idle:?} of owner-clock inactivity releases the burst without sleeping"
        );
        t.finish();
    }
}

pub(crate) fn scroll_latches_are_source_local_and_device_removal_releases() {
    use flui_interaction::events::pointer::*;
    let outer = ScrollController::new();
    let inner = ScrollController::new();
    let scoped = nested_scrollables(&outer, &inner, Vsync::new());
    scoped.dispatch_pointer_event(&phased_scroll(100.0, 53.0, Some(ScrollPhase::Began), 1));
    scoped.dispatch_pointer_event(&phased_scroll(250.0, 30.0, Some(ScrollPhase::Began), 2));
    assert_eq!(
        outer.pixels(),
        30.0,
        "another source owns its independent claim"
    );
    scoped.dispatch_pointer_event(&phased_scroll(250.0, 30.0, Some(ScrollPhase::Changed), 1));
    assert_eq!(inner.pixels(), 83.0);
    assert_eq!(outer.pixels(), 30.0);
    scoped.dispatch_pointer_event(&PointerEvent::DeviceRemoved(PointerDeviceChange::new(
        DeviceId::try_from(1_u64).expect("device"),
        PointerKind::Mouse,
        flui_platform::EventTime::from_nanos(0),
    )));
    scoped.dispatch_pointer_event(&phased_scroll(250.0, 30.0, Some(ScrollPhase::Changed), 1));
    assert_eq!(
        outer.pixels(),
        60.0,
        "a removed source cannot retain its stale claim"
    );
}

/// Shift turns a plain vertical wheel tick into horizontal scrolling: a
/// horizontal list takes it, a vertical list does not, and a device that
/// already reports horizontal motion is passed through unchanged.
pub(crate) fn shift_wheel_scrolls_the_horizontal_axis() {
    use flui_foundation::geometry::Axis;

    let shown = |axis: Axis, scroll: &ScrollController| {
        show(
            300.0,
            300.0,
            SingleChildScrollView::new()
                .scroll_direction(axis)
                .controller(scroll.clone())
                .child(SizedBox::new(1000.0, 1000.0)),
        )
    };

    let horizontal = ScrollController::new();
    let mut h = shown(Axis::Horizontal, &horizontal);
    h.perform(&wheel(150.0, 150.0, 0.0, 53.0));
    assert_eq!(horizontal.pixels(), 0.0, "a plain wheel tick is vertical");
    h.perform(&key("Shift", true));
    h.perform(&wheel(150.0, 150.0, 0.0, 53.0));
    assert_eq!(
        horizontal.pixels(),
        53.0,
        "shift+wheel scrolls a horizontal list"
    );
    h.perform(&wheel(150.0, 150.0, 20.0, 53.0));
    assert_eq!(
        horizontal.pixels(),
        73.0,
        "reported horizontal motion is kept"
    );
    h.perform(&key("Shift", false));
    h.finish();

    let vertical = ScrollController::new();
    let mut v = shown(Axis::Vertical, &vertical);
    v.perform(&key("Shift", true));
    v.perform(&wheel(150.0, 150.0, 0.0, 53.0));
    assert_eq!(
        vertical.pixels(),
        0.0,
        "shift+wheel does not scroll a vertical list"
    );
    v.perform(&key("Shift", false));
    v.finish();
}

fn assert_bounce(current: f64, proposed: f64, expected: f64) {
    use flui_widgets::{ScrollMetrics, ScrollPhysics};
    let actual = BouncingScrollPhysics::new()
        .apply_boundary_conditions(&ScrollMetrics::new(current, 0.0, 100.0, 300.0), proposed);
    assert!(
        (actual - expected).abs() < 1e-10,
        "current={current}, proposed={proposed}: expected={expected}, actual={actual}"
    );
}

// Expected values integrate the resistance `0.52 · (1 − overscroll / 300)²`
// over the pull: `0.52·p·s² / (1 + 0.52·p·s / 300)`, `s = 1 − overscroll / 300`.

pub(crate) fn bouncing_lower_edge_preserves_outward_direction() {
    assert_bounce(0.0, -100.0, -44.318_181_818_181_82);
    assert_bounce(-52.0, -62.0, -55.503_365_114_974_76);
}

pub(crate) fn bouncing_upper_edge_preserves_outward_direction() {
    assert_bounce(100.0, 200.0, 144.318_181_818_181_8);
    assert_bounce(152.0, 162.0, 155.503_365_114_974_8);
}

/// The rubber band stiffens as the overscroll grows: a 1200 px pull from
/// the edge of a 600 px viewport moves the content about 306 px out, not
/// 624, no pull however long carries it a viewport's length out, and a pull
/// split over many events lands where one event carrying it all does.
pub(crate) fn bouncing_resistance_stiffens_toward_the_viewport_length() {
    use flui_widgets::{ScrollMetrics, ScrollPhysics};
    let physics = BouncingScrollPhysics::new();
    let pull = |from: f64, by: f64| {
        physics.apply_boundary_conditions(&ScrollMetrics::new(from, 0.0, 1000.0, 600.0), from - by)
    };
    let whole = pull(0.0, 1200.0);
    assert!(
        (whole + 305.882_352_941_176_5).abs() < 1e-9,
        "one 1200 px pull: {whole}"
    );
    let split = (0..12).fold(0.0, |at, _| pull(at, 100.0));
    assert!(
        (split - whole).abs() < 1e-9,
        "twelve 100 px pulls {split} land where one 1200 px pull {whole} does"
    );
    let far = pull(0.0, 1e12);
    assert!(
        far > -600.0 && far < -599.0,
        "an endless pull nears the viewport's length: {far}"
    );
    let past =
        physics.apply_boundary_conditions(&ScrollMetrics::new(1000.0, 0.0, 1000.0, 600.0), 2200.0);
    assert!(
        (past - 1_305.882_352_941_177).abs() < 1e-9,
        "the upper edge resists alike: {past}"
    );
}

pub(crate) fn bouncing_stationary_input_preserves_overscroll() {
    assert_bounce(-52.0, -52.0, -52.0);
    assert_bounce(152.0, 152.0, 152.0);
}

pub(crate) fn bouncing_inward_motion_and_crossing_respect_the_new_edge() {
    assert_bounce(-52.0, -42.0, -42.0);
    assert_bounce(152.0, 142.0, 142.0);
    assert_bounce(-52.0, 120.0, 110.051_546_391_752_6);
    assert_bounce(152.0, -20.0, -10.051_546_391_752_58);
}

fn animated_scroll_content(scroll: &ScrollController, vsync: &Vsync) -> impl flui_view::View {
    VsyncScope::new(
        vsync.clone(),
        SingleChildScrollView::new()
            .controller(scroll.clone())
            .child(SizedBox::new(300.0, 5000.0)),
    )
}

fn advance_scroll_run(laid: &mut LaidOut) {
    for _ in 0..3 {
        laid.pump_for(Duration::from_millis(16));
    }
}

pub(crate) fn replacing_vsync_releases_old_seats_and_drives_fresh_contacts() {
    use flui_foundation::geometry::EdgeInsets;
    use flui_widgets::{InteractiveViewer, TransformationController};

    let mut failures = Vec::new();
    for (family, fail_stop) in [
        ("scrollable", false),
        ("scrollable", true),
        ("viewer", false),
    ] {
        let scroll = ScrollController::new();
        let transform = TransformationController::new();
        let child = match family {
            "scrollable" => SingleChildScrollView::new()
                .controller(scroll.clone())
                .child(SizedBox::new(300.0, 5000.0))
                .boxed(),
            _ => InteractiveViewer::new(
                crate::common::viewer_alternatives(),
                SizedBox::new(300.0, 300.0),
            )
            .controller(transform.clone())
            .boundary_margin(EdgeInsets::all(1000.0))
            .scale_enabled(false)
            .boxed(),
        };
        let pixels = || {
            if family == "viewer" {
                -transform.value().to_col_major_array()[13]
            } else {
                scroll.pixels()
            }
        };
        let first = Vsync::new();
        let driver = VsyncDriver::new();
        let second = driver.vsync().clone();
        let mut laid = crate::common::lay_out_animated(
            VsyncScope::new(first.clone(), child.clone()),
            tight(300.0, 300.0),
            first.clone(),
        );
        let fling = |laid: &LaidOut| {
            laid.dispatch_pointer_down(150.0, 250.0);
            for y in [230.0, 210.0, 190.0, 170.0, 150.0] {
                laid.dispatch_pointer_move_after(150.0, y, Duration::from_millis(10));
            }
            laid.dispatch_pointer_up(150.0, 150.0);
        };
        fling(&laid);
        let released = pixels();
        advance_scroll_run(&mut laid);
        assert!(
            pixels() > released,
            "{family}: initial owner drives real inertia"
        );
        let before_same = pixels();
        laid.pump_widget(VsyncScope::new(first, child.clone()));
        laid.pump_for(Duration::from_millis(16));
        if pixels() <= before_same {
            failures.push(format!("{family}: same owner rebuild stopped real inertia"));
        }
        // A fresh, not-yet-ticked release independently exercises clock
        // replacement even if the preceding same-owner control fails.
        fling(&laid);

        let armed = Rc::new(Cell::new(fail_stop));
        let attempted = Rc::new(Cell::new(0_usize));
        let position = scroll.position();
        let (watched, fail, seen) = (position.clone(), armed, attempted.clone());
        let activity_listener = position.add_activity_listener(Rc::new(move || {
            if !watched.is_scrolling() && fail.replace(false) {
                seen.set(seen.get() + 1);
                panic!("clock replacement activity failure");
            }
        }));
        let replacement = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            laid.pump_widget(VsyncScope::new(second.clone(), child.clone()));
            if family == "scrollable" && fail_stop {
                // Clock transfer preserves scrolling. Explicit cancellation
                // still exercises the one-shot activity failure and recovery.
                scroll.jump_to(pixels()).expect("no build is running");
            }
        }));
        if let Err(payload) = replacement {
            assert!(fail_stop, "healthy clock replacement must not unwind");
            assert_eq!(
                flui_foundation::panic::payload_text(payload.as_ref()),
                Some("clock replacement activity failure"),
                "clock replacement preserves the first callback failure"
            );
        }
        assert_eq!(
            attempted.get(),
            usize::from(fail_stop),
            "{family}: retirement reaches the one-shot activity failure"
        );
        let replaced = pixels();
        // Repeating the accepted new registry cannot hide a seat left on the
        // old clock after cancellation notified a failing activity observer.
        laid.pump_widget(VsyncScope::new(second.clone(), child));
        assert_eq!(
            pixels(),
            replaced,
            "{family}: retry on the same new clock preserves sampled pixels"
        );
        laid.pump_for(Duration::from_millis(16));
        if pixels() != replaced {
            failures.push(format!("{family}: retired Vsync still advances content"));
        }
        fling(&laid);
        let fresh_release = pixels();
        let mut clock = flui_animation::MotionClock::new();
        driver.tick_all(&clock.frame(Duration::from_secs(1)));
        driver.tick_all(&clock.frame(Duration::from_millis(1032)));
        if pixels() <= fresh_release {
            failures.push(format!(
                "{family}: replacement Vsync cannot drive fresh inertia"
            ));
        }
        activity_listener.detach();
    }
    assert!(failures.is_empty(), "{}", failures.join("; "));
}

pub(crate) fn a_repeated_frame_does_not_cancel_viewer_inertia() {
    use flui_foundation::geometry::EdgeInsets;
    use flui_widgets::{InteractiveViewer, TransformationController};

    let controller = TransformationController::new();
    let vsync = Vsync::new();
    let content = VsyncScope::new(
        vsync.clone(),
        InteractiveViewer::new(
            crate::common::viewer_alternatives(),
            SizedBox::new(300.0, 300.0),
        )
        .controller(controller.clone())
        .boundary_margin(EdgeInsets::all(1000.0))
        .scale_enabled(false),
    );
    let mut laid = crate::common::lay_out_animated(content, tight(300.0, 300.0), vsync);
    let fling = |laid: &LaidOut| {
        laid.dispatch_pointer_down(150.0, 250.0);
        for y in [230.0, 210.0, 190.0, 170.0, 150.0] {
            laid.dispatch_pointer_move_after(150.0, y, Duration::from_millis(10));
        }
        laid.dispatch_pointer_up(150.0, 150.0);
    };
    let pixels = || -controller.value().to_col_major_array()[13];
    fling(&laid);
    let released = pixels();
    advance_scroll_run(&mut laid);
    assert!(pixels() > released, "real viewer inertia was admitted");
    let before_repeat = pixels();
    laid.pump_for(Duration::ZERO);
    assert_eq!(
        pixels(),
        before_repeat,
        "an equal-time frame publishes no extra motion"
    );
    laid.pump_for(Duration::from_millis(16));
    let continued = pixels() > before_repeat;
    fling(&laid);
    let fresh_release = pixels();
    advance_scroll_run(&mut laid);
    assert!(
        pixels() > fresh_release,
        "fresh contact recovers real inertia"
    );
    assert!(
        continued,
        "an equal-time frame cancelled the accepted viewer trajectory"
    );
}

pub(crate) fn replacing_a_scroll_position_cancels_its_contact_and_recovers() {
    use crate::nested_scroll::framed;

    let mut failures = Vec::new();
    for (family, cancelled) in [("scrollable", false), ("scrollable", true)] {
        let old = ScrollController::new();
        let new = ScrollController::new();
        let incoming = new.position();
        let observed = Rc::new(RefCell::new(Vec::new()));
        let sink = Rc::clone(&observed);
        let watched = incoming.clone();
        let subscription = incoming.add_activity_listener(std::rc::Rc::new(move || {
            sink.borrow_mut()
                .push((watched.is_scrolling(), watched.user_scroll_direction()));
        }));
        let mut t = show(300.0, 300.0, long_list(&old));
        let finger = HeldPointer::touch();
        finger.press(&mut t, pt(150.0, 250.0));
        finger.move_to(&mut t, pt(150.0, 200.0));
        finger.move_to(&mut t, pt(150.0, 180.0));
        assert!(old.pixels() > 0.0);
        assert!(old.position().is_scrolling());
        let same = old.pixels();
        t.replace_root(framed(300.0, 300.0, long_list(&old)));
        finger.move_to(&mut t, pt(150.0, 160.0));
        assert!(
            old.pixels() > same,
            "same position preserves the admitted contact"
        );

        t.replace_root(framed(300.0, 300.0, long_list(&new)));
        let retired = old.pixels();
        let before = new.pixels();
        finger.move_to(&mut t, pt(150.0, 140.0));
        if new.pixels() != before {
            failures.push(format!(
                "{family}: replacement position consumed the retired contact"
            ));
        }
        assert_eq!(old.pixels(), retired);
        assert!(!old.position().is_scrolling());
        if cancelled {
            finger.cancel(&mut t);
        } else {
            finger.release(&mut t);
        }
        t.pump_for(FRAME * 3);
        if new.pixels() != before || incoming.is_scrolling() {
            failures.push(format!(
                "{family}: retired terminal started replacement motion or activity"
            ));
        }
        observed.borrow_mut().clear();
        let fresh = new.pixels();
        finger.press(&mut t, pt(150.0, 250.0));
        finger.move_to(&mut t, pt(150.0, 200.0));
        finger.move_to(&mut t, pt(150.0, 180.0));
        assert!(
            new.pixels() > fresh,
            "fresh contact drives replacement content"
        );
        assert!(
            observed
                .borrow()
                .contains(&(true, ScrollDirection::Reverse)),
            "fresh movement reaches the real activity consumer"
        );
        finger.cancel(&mut t);
        assert!(!incoming.is_scrolling());
        drop(subscription);
        t.finish();
    }
    assert!(failures.is_empty(), "{}", failures.join("; "));
}

/// One scroll of `dy` logical pixels from a wheel of `precision`, with the pointer at
/// `(150, 100)`.
fn typed_wheel(precision: ScrollPrecision, dy: f64) -> ActionSequence {
    let wheel = Wheel::at(pt(150.0, 100.0));
    let wheel = match precision {
        ScrollPrecision::Notched => wheel.notched(),
        ScrollPrecision::Precise => wheel.precise(),
        ScrollPrecision::Unknown => wheel,
    };
    Gesture::new().wheel(wheel.scroll(0.0, dy)).build()
}

fn dispatch_typed_wheel(
    laid: &LaidOut,
    precision: flui_platform::input::pointer::ScrollPrecision,
    dy: f64,
) {
    use flui_foundation::geometry::Point;
    use flui_platform::EventTime;
    use flui_platform::input::pointer::{
        PointerEvent, PointerId, PointerKind, PointerPosition, PointerSource, ScrollDelta,
        ScrollEvent, ScrollUnit,
    };
    let event = ScrollEvent::new(
        PointerSource::new(
            PointerId::try_from(1_u64).expect("nonzero mouse"),
            PointerKind::Mouse,
        ),
        EventTime::from_nanos(0),
        PointerPosition::try_new(Point::new(150.0, 100.0)).expect("finite wheel position"),
        ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, dy).expect("finite wheel distance"),
    )
    .with_precision(precision);
    laid.dispatch_pointer_event(&PointerEvent::Scroll(event));
}

#[derive(Clone, flui_view::prelude::StatelessView)]
struct AuthoredWheelContent {
    axis: flui_foundation::geometry::Axis,
    controller: ScrollController,
    provider: flui_interaction::pointer::WheelPreferencesProvider,
    distances: flui_widgets::WheelScrollDistances,
    extent: f64,
}

impl flui_view::StatelessView for AuthoredWheelContent {
    fn build(&self, ctx: &dyn flui_view::BuildContext) -> impl IntoView {
        let arena = flui_view::environment::GestureArenaScope::of(ctx);
        let scroll = SingleChildScrollView::new()
            .scroll_direction(self.axis)
            .controller(self.controller.clone())
            .wheel_distances(self.distances)
            .child(SizedBox::new(self.extent, self.extent));
        let inner = flui_view::environment::GestureArenaScope::new(arena.clone(), scroll)
            .settings(flui_interaction::gesture::GestureSettings::default());
        flui_view::environment::GestureArenaScope::new(arena, inner)
            .wheel_preferences(self.provider.clone())
    }
}

fn dispatch_wheel_distance(
    laid: &LaidOut,
    unit: flui_platform::input::pointer::ScrollUnit,
    x: f64,
    y: f64,
    modifiers: flui_platform::input::keyboard::Modifiers,
) {
    dispatch_scroll_step(laid, unit, x, y, modifiers, None);
}

fn dispatch_scroll_step(
    laid: &LaidOut,
    unit: flui_platform::input::pointer::ScrollUnit,
    x: f64,
    y: f64,
    modifiers: flui_platform::input::keyboard::Modifiers,
    phase: Option<flui_platform::input::pointer::ScrollPhase>,
) {
    use flui_platform::input::pointer::{
        PointerEvent, PointerId, PointerKind, PointerPosition, PointerSource, ScrollDelta,
        ScrollEvent,
    };
    let mut event = ScrollEvent::new(
        PointerSource::new(
            PointerId::try_from(1_u64).expect("pointer"),
            PointerKind::Mouse,
        ),
        flui_platform::EventTime::from_nanos(1),
        PointerPosition::try_new(flui_foundation::geometry::Point::new(150.0, 100.0))
            .expect("point"),
        ScrollDelta::try_new(unit, x, y).expect("finite wheel distance"),
    )
    .with_modifiers(modifiers);
    event.phase = phase;
    laid.dispatch_pointer_event(&PointerEvent::Scroll(event));
}

pub(crate) fn wheel_policy_resolves_authored_axes_and_provider_replacement() {
    use flui_foundation::geometry::Axis;
    use flui_interaction::pointer::WheelPreferencesSource;
    use flui_platform::{
        WheelPreferences, WheelStep,
        input::keyboard::Modifiers,
        input::pointer::{ScrollPhase, ScrollUnit},
    };
    use flui_widgets::WheelScrollDistances;

    for axis in [Axis::Vertical, Axis::Horizontal] {
        let source = WheelPreferencesSource::new(
            WheelPreferences::default()
                .with_vertical(WheelStep::Lines(3))
                .with_horizontal_characters(4),
        );
        let scroll = ScrollController::new();
        let content = AuthoredWheelContent {
            axis,
            controller: scroll.clone(),
            provider: source.provider(),
            distances: WheelScrollDistances::try_new(20.0, 7.0).expect("authored distances"),
            extent: 5000.0,
        };
        let mut laid = lay_out(content.clone(), tight(300.0, 300.0));
        for (label, unit, x, y, modifiers, vertical, horizontal) in [
            (
                "raw axis counts",
                ScrollUnit::Detents,
                1.0,
                1.0,
                Modifiers::NONE,
                60.0,
                28.0,
            ),
            (
                "fractional raw axis counts",
                ScrollUnit::Detents,
                0.25,
                0.25,
                Modifiers::NONE,
                15.0,
                7.0,
            ),
            (
                "shift chooses receiving axis",
                ScrollUnit::Detents,
                0.0,
                1.0,
                Modifiers::SHIFT,
                0.0,
                28.0,
            ),
            (
                "existing horizontal axis is not shifted again",
                ScrollUnit::Detents,
                1.0,
                1.0,
                Modifiers::SHIFT,
                60.0,
                28.0,
            ),
            (
                "translated lines bypass counts",
                ScrollUnit::Lines,
                2.0,
                2.0,
                Modifiers::NONE,
                40.0,
                40.0,
            ),
            (
                "translated pages use viewport",
                ScrollUnit::Pages,
                0.5,
                0.5,
                Modifiers::NONE,
                150.0,
                150.0,
            ),
        ] {
            scroll.jump_to(0.0).expect("no build is running");
            dispatch_wheel_distance(&laid, unit, x, y, modifiers);
            assert_eq!(
                scroll.pixels(),
                if axis == Axis::Vertical {
                    vertical
                } else {
                    horizontal
                },
                "{label}: {axis:?}"
            );
        }
        source.replace(
            WheelPreferences::default()
                .with_vertical(WheelStep::Lines(0))
                .with_horizontal_characters(0),
        );
        scroll.jump_to(0.0).expect("no build is running");
        dispatch_wheel_distance(&laid, ScrollUnit::Detents, 1.0, 1.0, Modifiers::NONE);
        assert_eq!(scroll.pixels(), 0.0, "zero disables only raw detents");
        dispatch_wheel_distance(&laid, ScrollUnit::Pixels, 19.0, 17.0, Modifiers::NONE);
        assert_eq!(
            scroll.pixels(),
            if axis == Axis::Vertical { 17.0 } else { 19.0 },
            "pixel control"
        );
        // Shift turns a wheel's step, not the fingers' own.
        for (phase, vertical, horizontal) in
            [(None, 0.0, 17.0), (Some(ScrollPhase::Changed), 17.0, 0.0)]
        {
            scroll.jump_to(0.0).expect("no build is running");
            dispatch_scroll_step(
                &laid,
                ScrollUnit::Pixels,
                0.0,
                17.0,
                Modifiers::SHIFT,
                phase,
            );
            assert_eq!(
                scroll.pixels(),
                if axis == Axis::Vertical {
                    vertical
                } else {
                    horizontal
                },
                "Shift with a step of phase {phase:?}: {axis:?}"
            );
        }

        // Different live sources begin with identical values. A replacement
        // must retain the new authority even when the old writer changes later.
        source.replace(
            WheelPreferences::default()
                .with_vertical(WheelStep::Lines(2))
                .with_horizontal_characters(2),
        );
        scroll.jump_to(0.0).expect("no build is running");
        dispatch_wheel_distance(&laid, ScrollUnit::Detents, 1.0, 1.0, Modifiers::NONE);
        assert_eq!(
            scroll.pixels(),
            if axis == Axis::Vertical { 40.0 } else { 14.0 }
        );
        let replacement = WheelPreferencesSource::new(
            WheelPreferences::default()
                .with_vertical(WheelStep::Lines(2))
                .with_horizontal_characters(2),
        );
        let mut replaced = content;
        replaced.provider = replacement.provider();
        laid.pump_widget(replaced);
        source.replace(
            WheelPreferences::default()
                .with_vertical(WheelStep::Lines(0))
                .with_horizontal_characters(0),
        );
        replacement.replace(
            WheelPreferences::default()
                .with_vertical(WheelStep::Lines(5))
                .with_horizontal_characters(5),
        );
        dispatch_wheel_distance(&laid, ScrollUnit::Detents, 1.0, 1.0, Modifiers::NONE);
        assert_eq!(
            scroll.pixels(),
            if axis == Axis::Vertical { 140.0 } else { 49.0 },
            "replacement authority stays live in a retained scrollable"
        );
    }

    let source = WheelPreferencesSource::new(
        WheelPreferences::default().with_horizontal_characters(u32::MAX),
    );
    let scroll = ScrollController::new();
    let laid = lay_out(
        AuthoredWheelContent {
            axis: Axis::Horizontal,
            controller: scroll.clone(),
            provider: source.provider(),
            distances: WheelScrollDistances::try_new(20.0, 1e-8).expect("positive distances"),
            extent: 5000.0,
        },
        tight(300.0, 300.0),
    );
    dispatch_wheel_distance(&laid, ScrollUnit::Detents, 1.0, 0.0, Modifiers::NONE);
    assert!(
        (scroll.pixels() - 42.949_672_95).abs() < 1e-10,
        "horizontal UINT_MAX remains a character count, not a page sentinel"
    );
}

pub(crate) fn wheel_distances_refuse_overflow_and_the_next_packet_recovers() {
    use flui_foundation::geometry::Axis;
    use flui_interaction::pointer::WheelPreferencesSource;
    use flui_platform::{
        WheelPreferences, WheelStep, input::keyboard::Modifiers, input::pointer::ScrollUnit,
    };
    use flui_widgets::{InvalidWheelScrollDistance, WheelScrollDistances};

    for invalid in [0.0, -0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            WheelScrollDistances::try_new(invalid, 7.0),
            Err(InvalidWheelScrollDistance::Line)
        );
        assert_eq!(
            WheelScrollDistances::try_new(20.0, invalid),
            Err(InvalidWheelScrollDistance::Character)
        );
    }
    for axis in [Axis::Vertical, Axis::Horizontal] {
        let source = WheelPreferencesSource::new(
            WheelPreferences::default()
                .with_vertical(WheelStep::Lines(2))
                .with_horizontal_characters(2),
        );
        let scroll = ScrollController::new();
        let laid = lay_out(
            AuthoredWheelContent {
                axis,
                controller: scroll.clone(),
                provider: source.provider(),
                distances: WheelScrollDistances::try_new(f64::MAX, f64::MAX)
                    .expect("finite authored distances"),
                extent: 5000.0,
            },
            tight(300.0, 300.0),
        );
        dispatch_wheel_distance(&laid, ScrollUnit::Detents, 1.0, 1.0, Modifiers::NONE);
        assert_eq!(
            scroll.pixels(),
            0.0,
            "overflowing native count product is refused before page-like cap"
        );
        dispatch_wheel_distance(&laid, ScrollUnit::Lines, 2.0, 2.0, Modifiers::NONE);
        assert_eq!(
            scroll.pixels(),
            0.0,
            "overflowing translated line product is refused"
        );
        dispatch_wheel_distance(&laid, ScrollUnit::Pixels, 9.0, 7.0, Modifiers::NONE);
        assert_eq!(
            scroll.pixels(),
            if axis == Axis::Vertical { 7.0 } else { 9.0 },
            "pixel recovery bypasses authored distance multipliers"
        );
    }

    // A real large content extent admits the first finite packet. A second
    // finite packet whose destination overflows must not turn into an end jump.
    let scroll = ScrollController::new();
    let laid = lay_out(
        AuthoredWheelContent {
            axis: Axis::Vertical,
            controller: scroll.clone(),
            provider: WheelPreferences::default().into(),
            distances: WheelScrollDistances::default(),
            extent: f64::MAX,
        },
        tight(300.0, 300.0),
    );
    let distance = f64::MAX * 0.75;
    dispatch_wheel_distance(&laid, ScrollUnit::Pixels, 0.0, distance, Modifiers::NONE);
    assert_eq!(
        scroll.pixels(),
        distance,
        "finite large content admits meaningful movement"
    );
    dispatch_wheel_distance(&laid, ScrollUnit::Pixels, 0.0, distance, Modifiers::NONE);
    assert_eq!(
        scroll.pixels(),
        distance,
        "overflowing destination is refused rather than clamped"
    );
    dispatch_wheel_distance(&laid, ScrollUnit::Pixels, 0.0, -distance, Modifiers::NONE);
    assert_eq!(
        scroll.pixels(),
        0.0,
        "healthy input recovers after destination refusal"
    );
}

pub(crate) fn notched_wheel_accumulates_distance_and_eases_out_in_150ms() {
    let scroll = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&scroll));
    t.perform(&typed_wheel(ScrollPrecision::Notched, 50.0));
    t.perform(&typed_wheel(ScrollPrecision::Notched, 50.0));
    let begun = scroll.pixels();
    assert!(
        begun > 0.0 && begun < 50.0,
        "notches start a trajectory and do not jump: {begun}"
    );
    t.pump_for(Duration::from_millis(75));
    assert!(
        scroll.pixels() > 50.0 && scroll.pixels() < 100.0,
        "ease-out covers more than half the accepted distance halfway through: {}",
        scroll.pixels()
    );
    t.perform(&typed_wheel(ScrollPrecision::Notched, 50.0));
    t.perform(&typed_wheel(ScrollPrecision::Notched, -25.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(
        scroll.pixels(),
        125.0,
        "all accepted ticks accumulate, including reversal"
    );
    assert!(
        !scroll.position().is_scrolling(),
        "the settled wheel activity ends"
    );
    t.perform(&typed_wheel(ScrollPrecision::Notched, -25.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(
        scroll.pixels(),
        100.0,
        "a healthy next wheel trajectory completes"
    );
    t.finish();
}

/// Each notch of a wheel is answered by the first frame after it, whether the page stood or was
/// still on its way.
///
/// Red-check:
/// ```diff
/// src/scroll/scroll_owner.rs
/// -        let started = self.fling.animate_to_at_once(
/// +        let started = self.fling.animate_to_curved(
/// ```
pub(crate) fn a_notch_of_a_wheel_moves_the_page_in_the_next_frame() {
    let notches = |count: u32| {
        let scroll = ScrollController::new();
        let mut t = show(300.0, 300.0, long_list(&scroll));
        // A frame goes by after each notch before the next one comes.
        let mut wheel = Wheel::at(pt(150.0, 100.0)).notched();
        for _ in 0..count {
            wheel = wheel.scroll(0.0, 50.0).hold(FRAME);
        }
        t.perform(&Gesture::new().wheel(wheel).build());
        let moved = scroll.pixels();
        t.pump_for(Duration::from_millis(150));
        assert_eq!(scroll.pixels(), 50.0 * f64::from(count));
        t.finish();
        moved
    };
    // A run of 150 ms that eases out is more than a ninth of its way after one frame.
    let (one, four) = (notches(1), notches(4));
    assert!(one > 50.0 / 9.0, "{one}");
    assert!(four > 4.0 * one, "{four} after four, {one} after one");
}

/// The first step after a notch is one frame of the display the window is on, so the page goes at
/// one speed from the first frame on: two frames at 120 Hz bring it where one at 60 Hz does.
///
/// Red-check:
/// ```diff
/// /crates/flui-runtime/src/presentation/motion.rs
/// -        clock.set_frame_interval(self.pace.interval().unwrap_or(DEFAULT_REFRESH_PERIOD));
/// +        clock.set_frame_interval(DEFAULT_REFRESH_PERIOD);
/// ```
pub(crate) fn a_wheels_first_step_is_one_frame_of_the_windows_display() {
    use flui_platform::input::pointer::{
        PointerEvent, PointerId, PointerKind, PointerPosition, PointerSource, ScrollDelta,
        ScrollEvent, ScrollUnit,
    };
    use flui_platform::{DisplayKey, DisplayRegistry, RefreshPeriod, WindowDisplay};
    use flui_testing::host::{HeadlessHost, HeadlessWindow};

    let shown = |period: Duration| {
        let scroll = ScrollController::new();
        let mut host = HeadlessHost::new(HeadlessWindow::new(300, 300));
        host.attach(&long_list(&scroll)).expect("a fresh host");
        let id = (DisplayRegistry::new().mint(&DisplayKey::Injected(1))).expect("a fresh registry");
        let period_known = RefreshPeriod::try_from(period).expect("a refresh period");
        host.set_window_display(
            host.primary_window(),
            Some(WindowDisplay::new(id, Some(period_known))),
        );
        let _ = host.pump(period);
        // Nothing moves for a second, and so no frame is drawn.
        host.advance(Duration::from_secs(1));
        let mouse = PointerSource::new(
            PointerId::try_from(1_u64).expect("nonzero mouse"),
            PointerKind::Mouse,
        );
        let notch = ScrollEvent::new(
            mouse,
            flui_platform::EventTime::from_nanos(0),
            PointerPosition::try_new(flui_foundation::geometry::Point::new(150.0, 100.0))
                .expect("finite"),
            ScrollDelta::try_new(ScrollUnit::Pixels, 0.0, 50.0).expect("finite"),
        );
        let notch = PointerEvent::Scroll(
            notch.with_precision(flui_platform::input::pointer::ScrollPrecision::Notched),
        );
        host.dispatch(flui_platform::PlatformInput::Pointer(notch));
        [(); 2].map(|()| {
            let _ = host.pump(period);
            scroll.pixels()
        })
    };
    let [slow, _] = shown(Duration::from_nanos(16_666_666));
    let [half, fast] = shown(Duration::from_nanos(8_333_333));
    assert!(half > 0.0 && half < slow, "{half} after one frame, {slow}");
    assert!(
        (fast - slow).abs() < 1e-3,
        "{fast} after two, {slow} after one"
    );
}

/// A click while a notched wheel's easing runs reaches the content as a tap
/// and the easing goes on to its destination; a press while a released
/// fling coasts catches it instead: the fling stops and the content sees no
/// tap (ADR-0208 rule 4).
pub(crate) fn a_click_during_wheel_easing_taps_and_a_press_on_a_fling_catches_it() {
    use flui_widgets::GestureDetector;
    let scroll = ScrollController::new();
    let taps = Rc::new(Cell::new(0_u32));
    let tapped = Rc::clone(&taps);
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(scroll.clone())
            .child(
                GestureDetector::new()
                    .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                    .on_tap(move |_| tapped.set(tapped.get() + 1))
                    .child(SizedBox::new(300.0, 5000.0)),
            ),
    );
    t.perform(&typed_wheel(ScrollPrecision::Notched, 100.0));
    t.pump_for(Duration::from_millis(50));
    let easing = scroll.pixels();
    assert!(easing > 0.0 && easing < 100.0, "the easing runs: {easing}");
    t.perform(&tap_at(pt(150.0, 150.0)));
    t.pump();
    assert_eq!(taps.get(), 1, "the click reaches the content");
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        scroll.pixels(),
        100.0,
        "the easing goes on to its destination"
    );

    stroke(&mut t, &[(150.0, 250.0), (150.0, 180.0), (150.0, 150.0)]);
    t.pump();
    let coasting = scroll.pixels();
    t.pump();
    assert!(scroll.pixels() > coasting, "the fling coasts");
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 150.0));
    let caught = scroll.pixels();
    finger.release(&mut t);
    t.pump_for(FRAME * 10);
    assert_eq!(taps.get(), 1, "the press that catches the fling is no tap");
    assert_eq!(scroll.pixels(), caught, "the press stops the fling");
    t.finish();
}

/// Fingers that come to rest on a trackpad catch a released fling as a
/// press does, and leave a notched wheel's easing to reach its destination.
pub(crate) fn resting_fingers_catch_a_fling_and_leave_wheel_easing() {
    use flui_foundation::geometry::Offset;
    use flui_platform::input::pointer::ScrollPrecision::Notched;
    use flui_testing::replay::TrackpadScript;
    let scroll = ScrollController::new();
    let vsync = Vsync::new();
    let mut laid = crate::common::lay_out_animated(
        animated_scroll_content(&scroll, &vsync),
        tight(300.0, 300.0),
        vsync,
    );
    // A hold's begin catches the fling; its end, when the fingers lift
    // without moving, changes nothing more.
    let rest = TrackpadScript::new("fingers rest", Offset::new(150.0, 150.0))
        .rest()
        .lift()
        .build()
        .expect("a hold that begins and ends");

    dispatch_typed_wheel(&laid, Notched, 100.0);
    laid.pump_for(Duration::ZERO);
    laid.pump_for(Duration::from_millis(50));
    let easing = scroll.pixels();
    assert!(easing > 0.0 && easing < 100.0, "the easing runs: {easing}");
    laid.replay(&rest);
    laid.pump_for(Duration::from_millis(250));
    assert_eq!(
        scroll.pixels(),
        100.0,
        "the easing goes on to its destination"
    );

    laid.dispatch_pointer_down(150.0, 250.0);
    laid.dispatch_pointer_move(150.0, 180.0);
    laid.dispatch_pointer_move(150.0, 150.0);
    laid.dispatch_pointer_up(150.0, 150.0);
    laid.pump_for(Duration::from_millis(16));
    laid.pump_for(Duration::from_millis(16));
    let coasting = scroll.pixels();
    laid.pump_for(Duration::from_millis(16));
    assert!(scroll.pixels() > coasting, "the fling coasts");
    laid.replay(&rest);
    let caught = scroll.pixels();
    for _ in 0..10 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert_eq!(scroll.pixels(), caught, "resting fingers stop the fling");
    assert!(
        !scroll.position().is_scrolling(),
        "the caught fling's activity ends"
    );
}

pub(crate) fn a_notched_wheel_run_migrates_with_its_accepted_destination() {
    use flui_platform::input::pointer::ScrollPrecision::Notched;
    let scroll = ScrollController::new();
    let old = Vsync::new();
    let next = Vsync::new();
    let mut laid = crate::common::lay_out_animated(
        animated_scroll_content(&scroll, &old),
        tight(300.0, 300.0),
        old.clone(),
    );
    dispatch_typed_wheel(&laid, Notched, 100.0);
    laid.pump_for(Duration::ZERO);
    laid.pump_for(Duration::from_millis(30));
    let before = scroll.pixels();
    assert!(before > 0.0 && before < 100.0);
    assert!(old.has_running());
    laid.pump_widget(animated_scroll_content(&scroll, &next));
    assert!(old.is_empty());
    laid.adopt_vsync(next.clone())
        .expect("replacement clock admission");
    laid.pump_for(Duration::ZERO);
    assert!((scroll.pixels() - before).abs() < 1e-8);
    laid.pump_for(Duration::from_millis(16));
    assert!(scroll.pixels() > before);
    // A subsequent notch accumulates against the retained destination, not
    // the intermediate painted position at registry replacement.
    dispatch_typed_wheel(&laid, Notched, 50.0);
    laid.pump_for(Duration::ZERO);
    laid.pump_for(Duration::from_millis(150));
    assert_eq!(scroll.pixels(), 150.0);
    assert!(!scroll.position().is_scrolling());
    laid.pump_widget(SizedBox::shrink());
    assert!(next.is_empty());
}

pub(crate) fn precise_and_unknown_wheels_interrupt_synthetic_motion_once() {
    for precision in [ScrollPrecision::Precise, ScrollPrecision::Unknown] {
        let scroll = ScrollController::new();
        let mut t = show(300.0, 300.0, long_list(&scroll));
        t.perform(&typed_wheel(precision, 20.0));
        assert_eq!(scroll.pixels(), 20.0, "{precision:?}: immediate control");
        t.pump_for(Duration::from_millis(200));
        assert_eq!(scroll.pixels(), 20.0, "{precision:?}: no duplicated motion");
        t.perform(&typed_wheel(ScrollPrecision::Notched, 100.0));
        t.pump_for(Duration::from_millis(60));
        let before = scroll.pixels();
        assert!(
            before > 20.0 && before < 120.0,
            "notched motion is still live"
        );
        t.perform(&typed_wheel(precision, 10.0));
        assert_eq!(
            scroll.pixels(),
            before + 10.0,
            "immediate input starts at current pixels"
        );
        t.pump_for(Duration::from_millis(200));
        assert_eq!(
            scroll.pixels(),
            before + 10.0,
            "interrupted target cannot overwrite input"
        );
        t.perform(&typed_wheel(ScrollPrecision::Notched, 30.0));
        t.pump_for(Duration::from_millis(150));
        assert_eq!(
            scroll.pixels(),
            before + 40.0,
            "old accepted target was retired"
        );
        t.finish();
    }
}

pub(crate) fn replacing_or_unmounting_a_scrollable_retires_its_notched_motion() {
    use crate::nested_scroll::framed;
    let old = ScrollController::new();
    let new = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&old));
    t.perform(&typed_wheel(ScrollPrecision::Notched, 100.0));
    t.pump_for(Duration::from_millis(60));
    let retired = old.pixels();
    assert!(
        retired > 0.0 && retired < 100.0,
        "the old owner's motion is live"
    );
    t.replace_root(framed(300.0, 300.0, long_list(&new)));
    t.perform(&typed_wheel(ScrollPrecision::Notched, 50.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(
        old.pixels(),
        retired,
        "replacement does not keep driving the old owner"
    );
    assert_eq!(
        new.pixels(),
        50.0,
        "replacement starts with its own accepted target"
    );
    t.perform(&typed_wheel(ScrollPrecision::Notched, 100.0));
    t.pump_for(Duration::from_millis(60));
    let unmounted = new.pixels();
    t.replace_root(framed(300.0, 300.0, SizedBox::new(300.0, 300.0)));
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        new.pixels(),
        unmounted,
        "unmount retires motion before future frames"
    );
    t.finish();
}

pub(crate) fn dragging_interrupts_notched_motion_and_windows_progress_independently() {
    let scroll = ScrollController::new();
    let other = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&scroll));
    let mut independent = show(300.0, 300.0, long_list(&other));
    t.perform(&typed_wheel(ScrollPrecision::Notched, 100.0));
    independent.perform(&typed_wheel(ScrollPrecision::Notched, 200.0));
    let begun = other.pixels();
    t.pump_for(Duration::from_millis(60));
    assert_eq!(
        other.pixels(),
        begun,
        "another owner's clock has not advanced"
    );
    let grabbed = scroll.pixels();
    assert!(
        grabbed > 0.0 && grabbed < 100.0,
        "the grabbed motion is live"
    );
    // A wheel's easing is no motion a press catches: the press does not
    // hold it, and the drag that takes the contact past its slop stops the
    // easing where it shows and moves the content from there.
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 200.0));
    finger.move_to(&mut t, pt(150.0, 180.0));
    let started = scroll.pixels();
    assert!(
        started >= grabbed,
        "the drag starts from the displayed position: {started} from {grabbed}"
    );
    finger.move_to(&mut t, pt(150.0, 170.0));
    let dragged = scroll.pixels();
    assert!(dragged > started, "and moves the content");
    finger.cancel(&mut t);
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        scroll.pixels(),
        dragged,
        "the cancelled drag leaves no old wheel motion"
    );
    independent.pump_for(Duration::from_millis(150));
    assert_eq!(
        other.pixels(),
        200.0,
        "the independent owner's trajectory survives"
    );
    t.perform(&typed_wheel(ScrollPrecision::Notched, 25.0));
    t.pump_for(Duration::from_millis(150));
    assert_eq!(
        scroll.pixels(),
        dragged + 25.0,
        "next wheel uses the new drag position"
    );
    t.finish();
    independent.finish();
}

pub(crate) fn a_scrollable_swap_stops_old_motion_and_retires_its_jump_hook() {
    use crate::nested_scroll::framed;
    let old = ScrollController::new();
    let new = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&old));
    old.animate_to(
        1000.0,
        Duration::from_millis(300),
        SharedCurve::new(curves::LINEAR),
    )
    .expect("no build is running");
    t.pump_for(FRAME * 3);
    assert!(old.pixels() > 0.0);
    let retired = old.pixels();
    t.replace_root(framed(300.0, 300.0, long_list(&new)));
    t.pump();
    assert_eq!(
        new.pixels(),
        0.0,
        "old trajectory must not drive the new position"
    );
    assert_eq!(old.pixels(), retired);
    new.animate_to(
        900.0,
        Duration::from_millis(300),
        SharedCurve::new(curves::LINEAR),
    )
    .expect("no build is running");
    t.pump_for(FRAME * 3);
    let before = new.pixels();
    assert!(before > 0.0);
    old.jump_to(42.0).expect("no build is running");
    t.pump();
    assert!(
        new.pixels() > before,
        "retired controller must not stop the new run"
    );
    assert_eq!(old.pixels(), 42.0);
    t.finish();
}

pub(crate) fn a_same_position_scrollable_rebuild_preserves_motion() {
    use crate::nested_scroll::framed;
    let scroll = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&scroll));
    scroll
        .animate_to(
            1000.0,
            Duration::from_millis(300),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build is running");
    t.pump_for(FRAME * 3);
    let before = scroll.pixels();
    assert!(before > 0.0);
    t.replace_root(framed(300.0, 300.0, long_list(&scroll)));
    t.pump();
    assert!(
        scroll.pixels() > before,
        "same position keeps its active trajectory"
    );
    t.finish();

    // Without a controller of its own the position is the state's: a parent
    // rebuilt mid-drag (a layout builder, a focus change above it) keeps the
    // offset and the drag.
    let top = flui_interaction::focus::FocusNode::with_debug_label("content top");
    let own_position = || {
        SingleChildScrollView::new().child(flui_widgets::Column::new(vec![
            flui_widgets::Focus::new(SizedBox::new(300.0, 10.0))
                .focus_node(Rc::clone(&top))
                .boxed(),
            SizedBox::new(300.0, 5000.0).boxed(),
        ]))
    };
    let mut t = show(300.0, 300.0, own_position());
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    finger.move_to(&mut t, pt(150.0, 200.0));
    finger.move_to(&mut t, pt(150.0, 150.0));
    t.pump();
    let dragged = -top.rect().top();
    assert!(dragged > 0.0, "the drag scrolled the content, by {dragged}");
    t.replace_root(framed(300.0, 300.0, own_position()));
    assert_eq!(
        -top.rect().top(),
        dragged,
        "a rebuild above it keeps the scrollable's own position"
    );
    finger.move_to(&mut t, pt(150.0, 100.0));
    t.pump();
    assert!(
        -top.rect().top() >= dragged + 49.0,
        "and the drag goes on, at {}",
        -top.rect().top()
    );
    t.pump_for(Duration::from_millis(300));
    finger.release(&mut t);
    t.finish();
}

pub(crate) fn retiring_one_scrollable_preserves_a_later_owners_jump_hook() {
    use crate::nested_scroll::framed;
    let scroll = ScrollController::new();
    let mut first = show(300.0, 300.0, long_list(&scroll));
    let mut second = show(300.0, 300.0, long_list(&scroll));
    let finger = HeldPointer::touch();
    finger.press(&mut second, pt(150.0, 250.0));
    finger.sweep(&mut second, &even(150.0, 250.0, 150.0, 4));
    let released = scroll.pixels();
    finger.release(&mut second);
    second.pump_for(FRAME * 3);
    assert!(
        scroll.pixels() > released,
        "later attachment has its own live fling"
    );
    let before = scroll.pixels();
    assert!(before > 0.0);
    first.replace_root(framed(300.0, 300.0, SizedBox::new(300.0, 300.0)));
    // Equal-value jumps emit no position notification. Only the surviving
    // owner's synchronous hook can stop its run before the next tick writes.
    scroll.jump_to(before).expect("no build is running");
    second.pump();
    assert_eq!(
        scroll.pixels(),
        before,
        "detaching a different owner must preserve cancellation"
    );
    scroll
        .animate_to(
            900.0,
            Duration::from_millis(300),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build is running");
    second.pump_for(FRAME * 3);
    assert!(scroll.pixels() > before, "next command still progresses");
    first.finish();
    second.finish();
}

pub(crate) fn cancelling_an_in_range_scroll_ends_activity_without_coasting() {
    let scroll = ScrollController::new();
    let mut t = show(300.0, 300.0, long_list(&scroll));
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    finger.sweep(&mut t, &even(150.0, 250.0, 150.0, 4));
    let cancelled_at = scroll.pixels();
    assert!(cancelled_at > 0.0);
    assert!(scroll.position().is_scrolling());
    finger.cancel(&mut t);
    t.pump_for(FRAME * 8);
    assert_eq!(
        scroll.pixels(),
        cancelled_at,
        "cancel supplies no fling impulse"
    );
    assert!(!scroll.position().is_scrolling());
    assert_eq!(
        scroll.position().user_scroll_direction(),
        ScrollDirection::Idle
    );
    finger.press(&mut t, pt(150.0, 250.0));
    finger.sweep(&mut t, &even(150.0, 250.0, 150.0, 4));
    let released_at = scroll.pixels();
    finger.release(&mut t);
    t.pump_for(FRAME * 3);
    assert!(
        scroll.pixels() > released_at,
        "next completed gesture still flings"
    );
    t.finish();
}

pub(crate) fn cancelling_bouncing_overscroll_settles_without_release_velocity() {
    let scroll = ScrollController::new();
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(scroll.clone())
            .physics(Rc::new(BouncingScrollPhysics::new()))
            .child(SizedBox::new(300.0, 800.0)),
    );
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 40.0));
    finger.move_to(&mut t, pt(150.0, 100.0));
    finger.move_to(&mut t, pt(150.0, 140.0));
    let overscroll = scroll.pixels();
    assert!(overscroll < 0.0);
    finger.cancel(&mut t);
    t.pump();
    t.pump();
    assert!(
        scroll.pixels() > overscroll,
        "zero-impulse spring immediately recovers toward edge"
    );
    t.pump_for(FRAME * 160);
    assert!(scroll.pixels().abs() < 1.0);
    assert!(!scroll.position().is_scrolling());
    drag_to_rest(&mut t, &[(150.0, 250.0), (150.0, 180.0)]);
    assert!(scroll.pixels() > 0.0, "next gesture advances content");
    t.finish();
}

// ============================================================================
// Ballistic rest — device pixel ratio, extents, overscroll
// ============================================================================

/// Clamping physics that records the metrics each release hands it.
#[derive(Debug, Default)]
struct RecordingPhysics {
    ratios: std::cell::RefCell<Vec<DevicePixelRatio>>,
}

impl flui_widgets::ScrollPhysics for RecordingPhysics {
    fn apply_boundary_conditions(
        &self,
        metrics: &flui_widgets::ScrollMetrics,
        proposed_pixels: f64,
    ) -> f64 {
        ClampingScrollPhysics::new().apply_boundary_conditions(metrics, proposed_pixels)
    }

    fn create_ballistic_simulation(
        &self,
        metrics: &flui_widgets::ScrollMetrics,
        velocity_px_per_sec: f64,
    ) -> Option<Box<dyn flui_animation::Simulation>> {
        self.ratios.borrow_mut().push(metrics.device_pixel_ratio);
        ClampingScrollPhysics::new().create_ballistic_simulation(metrics, velocity_px_per_sec)
    }
}

/// A release hands the physics the presentation's device pixel ratio, and a
/// fling rests once half a device pixel of glide remains: 8000 px/s at drag
/// 0.135 rests at 4.4874 s at a ratio of 1 and at 4.8336 s at a ratio of 2
/// (`8000·0.135ᵗ / |ln 0.135| = 0.5 / ratio`), the distance
/// `Tolerance::for_device_pixel_ratio` gives (ADR-0415 §5).
pub(crate) fn scroll_fling_rest_scales_with_device_pixel_ratio() {
    use crate::nested_scroll::framed;
    use flui_animation::{SpeedLimit, Tolerance};
    use flui_widgets::{ScrollMetrics, ScrollPhysics};

    let two = DevicePixelRatio::try_new(2.0).expect("a ratio in range");
    let controller = ScrollController::new();
    let recording = Rc::new(RecordingPhysics::default());
    let physics: SharedScrollPhysics = recording.clone();
    let widget = SingleChildScrollView::new()
        .controller(controller.clone())
        .physics(physics)
        .child(SizedBox::new(300.0, 5000.0));
    let dense = WindowSpec::new(300, 300).scale(two);
    let mut t = Tester::mount_in(framed(300.0, 300.0, widget), TestWindow::new(dense));
    stroke(&mut t, &[(150.0, 250.0), (150.0, 180.0), (150.0, 150.0)]);
    assert_eq!(
        *recording.ratios.borrow(),
        [two],
        "the release reads the presentation's device pixel ratio"
    );
    // The run ends here: the end of the test waits for no fling.
    controller
        .jump_to(controller.pixels())
        .expect("no build is running");
    t.finish();

    assert_eq!(
        Ok(Tolerance::for_device_pixel_ratio(two)),
        Tolerance::try_new(0.25, SpeedLimit::Derived),
        "half a device pixel at 2"
    );
    let fling = |ratio: DevicePixelRatio| {
        ClampingScrollPhysics::new()
            .create_ballistic_simulation(
                &ScrollMetrics::new(0.0, 0.0, 1e9, 300.0).with_device_pixel_ratio(ratio),
                8000.0,
            )
            .expect("a fling")
    };
    let (single, double) = (fling(DevicePixelRatio::ONE), fling(two));
    assert!(!single.is_done(4.4874) && single.is_done(4.4875));
    assert!(!double.is_done(4.8335) && double.is_done(4.8336));
    let bouncing = BouncingScrollPhysics::new().create_ballistic_simulation(
        &ScrollMetrics::new(0.0, 0.0, 1e9, 300.0).with_device_pixel_ratio(two),
        8000.0,
    );
    let bouncing = bouncing.expect("a fling");
    assert!(!bouncing.is_done(4.8335) && bouncing.is_done(4.8336));
}

/// Unordered or non-finite extents start no ballistic run, under every
/// physics, instead of panicking.
pub(crate) fn inverted_extents_do_not_fling() {
    use flui_widgets::{ScrollMetrics, ScrollPhysics};

    let physics: [&dyn ScrollPhysics; 2] =
        [&ClampingScrollPhysics::new(), &BouncingScrollPhysics::new()];
    for metrics in [
        ScrollMetrics::new(50.0, 100.0, 0.0, 300.0),
        ScrollMetrics::new(f64::NAN, 0.0, 100.0, 300.0),
    ] {
        for physics in physics {
            assert!(
                physics
                    .create_ballistic_simulation(&metrics, 4000.0)
                    .is_none(),
                "{physics:?} under {metrics:?}"
            );
        }
    }
}

/// Extents that are unordered, NaN, infinite or over a negative viewport are
/// refused at the controller and leave the position as it was; physics handed
/// such metrics bound nothing instead of panicking.
pub(crate) fn unordered_extents_are_refused_and_bound_nothing() {
    use flui_widgets::{ScrollMetrics, ScrollPhysics};

    let controller = ScrollController::new();
    controller
        .update_dimensions(300.0, 0.0, 500.0)
        .expect("ordered extents");
    for (viewport, min, max) in [
        (300.0, 300.0, 100.0),
        (300.0, f64::NAN, 100.0),
        (300.0, 0.0, f64::INFINITY),
        (f64::NAN, 0.0, 100.0),
        (-1.0, 0.0, 100.0),
    ] {
        let refused = controller.update_dimensions(viewport, min, max);
        assert!(refused.is_err(), "({viewport}, {min}, {max}) is refused");
        assert_eq!(
            (
                controller.viewport_dimension_pixels(),
                controller.min_scroll_extent(),
                controller.max_scroll_extent()
            ),
            (300.0, 0.0, 500.0),
            "a refusal keeps the extents"
        );
    }
    controller.jump_to(700.0).expect("no build is running");
    assert_eq!(
        controller.pixels(),
        500.0,
        "a jump still clamps to the kept range"
    );

    let physics: [&dyn ScrollPhysics; 2] =
        [&ClampingScrollPhysics::new(), &BouncingScrollPhysics::new()];
    for metrics in [
        ScrollMetrics::new(50.0, 100.0, 0.0, 300.0),
        ScrollMetrics::new(50.0, f64::NAN, 100.0, 300.0),
    ] {
        for physics in physics {
            assert_eq!(
                physics.apply_boundary_conditions(&metrics, 70.0),
                70.0,
                "{physics:?} under {metrics:?} bounds nothing"
            );
        }
        assert_eq!(
            metrics.page(1.0),
            50.0 / 300.0,
            "{metrics:?}: the page of the pixels"
        );
    }
}

/// A clamping release from past an edge, where content that shrank under
/// the offset leaves it, returns to the edge at any velocity, below the
/// fling threshold and moving outward alike, without passing it.
pub(crate) fn clamping_release_past_an_edge_returns_to_it() {
    use flui_widgets::{ScrollMetrics, ScrollPhysics};
    for velocity in [0.0, 30.0, 3000.0] {
        let simulation = ClampingScrollPhysics::new()
            .create_ballistic_simulation(&ScrollMetrics::new(600.0, 0.0, 500.0, 300.0), velocity)
            .expect("a return to the edge");
        let mut time = 0.0;
        while !simulation.is_done(time) {
            assert!(
                simulation.x(time) >= 500.0 - 0.5,
                "at {velocity} px/s the return stays out of the range: {} at {time}",
                simulation.x(time)
            );
            time += 1.0 / 60.0;
            assert!(time < 10.0, "at {velocity} px/s the return comes to rest");
        }
        assert!(
            (simulation.x(time) - 500.0).abs() <= 0.5,
            "rests on the edge"
        );
    }
}

/// A 300 px viewport over 800 px of content under `physics`, scrolled to 300 and then flung
/// toward its end from inside the range: the furthest offset the fling reaches in 240 frames.
fn furthest_of_a_fling_into_the_edge(
    controller: &ScrollController,
    physics: SharedScrollPhysics,
) -> f64 {
    let mut t = show(
        300.0,
        300.0,
        SingleChildScrollView::new()
            .controller(controller.clone())
            .physics(physics)
            .child(SizedBox::new(300.0, 800.0)),
    );
    controller.jump_to(300.0).expect("no build is running");

    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    finger.sweep(&mut t, &even(150.0, 250.0, 150.0, 4));
    assert!(
        controller.pixels() < controller.max_scroll_extent(),
        "released inside the range"
    );
    let mut furthest = controller.pixels();
    finger.release(&mut t);
    for _ in 0..240 {
        t.pump();
        furthest = furthest.max(controller.pixels());
    }
    t.finish();
    furthest
}

/// A fling inside the range that friction carries past the edge overscrolls,
/// then springs back and rests exactly on the edge.
pub(crate) fn bouncing_fling_into_the_edge_overscrolls_and_returns() {
    let controller = ScrollController::new();
    let max_extent = 500.0_f64;
    let furthest =
        furthest_of_a_fling_into_the_edge(&controller, Rc::new(BouncingScrollPhysics::new()));
    assert!(
        furthest > max_extent + 1.0,
        "the fling overscrolls past the edge; furthest {furthest:.3}"
    );
    assert_eq!(controller.pixels(), max_extent, "rests exactly on the edge");
}

/// A clamping fling that friction would carry past the edge stops on it.
pub(crate) fn clamping_fling_into_the_edge_rests_on_it() {
    let max_extent = 500.0_f64;
    let controller = ScrollController::new();
    let furthest =
        furthest_of_a_fling_into_the_edge(&controller, Rc::new(ClampingScrollPhysics::new()));
    assert_eq!(furthest, max_extent, "never passes the edge");
    assert_eq!(controller.pixels(), max_extent, "rests on the edge");
}

/// A fling down a lazy list whose first rows are taller than the rest: the
/// list estimates its end from the tall rows, the end moves in as the short
/// ones are measured while the list coasts, and the fling, under either
/// physics, rests on the end the measured rows give, never in the blank
/// space past it. Clamping never passes the end; bouncing may overscroll it
/// and comes back.
pub(crate) fn a_fling_rests_on_the_end_the_measured_rows_give() {
    let physics: [(SharedScrollPhysics, bool); 2] = [
        (Rc::new(ClampingScrollPhysics::new()), false),
        (Rc::new(BouncingScrollPhysics::new()), true),
    ];
    for (physics, bounces) in physics {
        let controller = ScrollController::new();
        // 20 rows of 120 and 40 of 40: 4000 px over a 300 px viewport.
        let list = flui_widgets::ListView::builder(60, 50.0, |index| {
            (index < 60)
                .then(|| SizedBox::new(300.0, if index < 20 { 120.0 } else { 40.0 }).boxed())
        })
        .controller(controller.clone())
        .physics(physics.clone());
        let mut t = show(300.0, 300.0, list);
        t.pump();
        let estimated = controller.max_scroll_extent();
        assert!(
            estimated > 3700.0,
            "{physics:?}: the tall rows overestimate the end: {estimated}"
        );
        stroke(&mut t, &[(150.0, 290.0), (150.0, 150.0), (150.0, 10.0)]);
        for frame in 0..300 {
            t.pump();
            if !bounces {
                assert!(
                    controller.pixels() <= controller.max_scroll_extent(),
                    "{physics:?}: frame {frame} at {} is past the end {}",
                    controller.pixels(),
                    controller.max_scroll_extent()
                );
            }
        }
        assert_eq!(
            controller.max_scroll_extent(),
            3700.0,
            "{physics:?}: the measured end"
        );
        assert_eq!(
            controller.pixels(),
            3700.0,
            "{physics:?}: the fling rests on it"
        );
        assert!(
            !controller.position().is_scrolling(),
            "{physics:?}: and ends"
        );
        t.finish();
    }
}

/// A list of `height` (a viewport of 300) under `snap`, its height read
/// again whenever `resized` notifies.
fn resizable_snapping_list(
    controller: &ScrollController,
    snap: Option<flui_widgets::SharedSnapPolicy>,
    height: &Rc<Cell<f64>>,
    resized: &Rc<flui_foundation::ChangeNotifier>,
) -> impl flui_view::View {
    resizable_list(controller, height, resized, |list| match snap {
        Some(snap) => list.snap_policy(snap),
        None => list,
    })
}

/// A list of `height` (a viewport of 300) configured by `configure`, its
/// height read again whenever `resized` notifies.
fn resizable_list(
    controller: &ScrollController,
    height: &Rc<Cell<f64>>,
    resized: &Rc<flui_foundation::ChangeNotifier>,
    configure: impl FnOnce(SingleChildScrollView) -> SingleChildScrollView,
) -> impl flui_view::View {
    let height = Rc::clone(height);
    let listenable = Rc::clone(resized) as Rc<dyn flui_foundation::Listenable>;
    let content =
        flui_widgets::AnimatedBuilder::new(listenable, move || SizedBox::new(300.0, height.get()));
    let list = SingleChildScrollView::new()
        .controller(controller.clone())
        .child(content);
    configure(list)
}

/// A fling under `physics` down a 5000 px range that a rebuild switches to
/// `rebuilt` physics three frames in, as the end moves in to 1000: each
/// frame's offset and range.
fn fling_rebuilt_as_the_end_moves_in(
    physics: SharedScrollPhysics,
    rebuilt: SharedScrollPhysics,
) -> Vec<(f64, f64)> {
    use crate::nested_scroll::framed;
    let controller = ScrollController::new();
    let height = Rc::new(Cell::new(5300.0));
    let resized = Rc::new(flui_foundation::ChangeNotifier::new());
    let first = Rc::clone(&physics);
    let mut t = show(
        300.0,
        300.0,
        resizable_list(&controller, &height, &resized, |list| list.physics(first)),
    );
    t.perform(&fast_fling());
    let mut frames = Vec::new();
    for _ in 0..3 {
        t.pump();
        frames.push((controller.pixels(), controller.max_scroll_extent()));
    }
    t.replace_root(framed(
        300.0,
        300.0,
        resizable_list(&controller, &height, &resized, |list| list.physics(rebuilt)),
    ));
    height.set(1300.0);
    resized.notify_listeners();
    for _ in 0..240 {
        t.pump();
        frames.push((controller.pixels(), controller.max_scroll_extent()));
    }
    t.finish();
    frames
}

/// A fling a rebuild gave other physics keeps its own when the end moves in
/// under it: a bouncing fling rebuilt with clamping physics still
/// overscrolls the new end and comes back, as a set physics leaves a run in
/// progress its simulation.
pub(crate) fn a_rebuilt_run_keeps_the_physics_its_release_started_with() {
    let frames = fling_rebuilt_as_the_end_moves_in(
        Rc::new(BouncingScrollPhysics::new()),
        Rc::new(ClampingScrollPhysics::new()),
    );
    let past = frames
        .iter()
        .map(|(pixels, max)| pixels - max)
        .fold(f64::MIN, f64::max);
    assert!(
        past > 1.0,
        "the bouncing fling overscrolls the new end by {past}"
    );
    assert_eq!(frames.last(), Some(&(1000.0, 1000.0)), "and rests on it");
}

/// Clamping physics that writes the offset to `JUMP_TO` once, from its
/// `boundary_velocity`, after it is armed: user code taking over the start
/// of a run.
#[derive(Debug, Default)]
struct JumpingPhysics;

thread_local! {
    #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
    static JUMP: std::cell::RefCell<Option<(ScrollController, f64)>> =
        const { std::cell::RefCell::new(None) };
}

impl flui_widgets::ScrollPhysics for JumpingPhysics {
    fn apply_boundary_conditions(
        &self,
        metrics: &flui_widgets::ScrollMetrics,
        proposed: f64,
    ) -> f64 {
        ClampingScrollPhysics::new().apply_boundary_conditions(metrics, proposed)
    }

    fn create_ballistic_simulation(
        &self,
        metrics: &flui_widgets::ScrollMetrics,
        velocity: f64,
    ) -> Option<Box<dyn flui_animation::Simulation>> {
        ClampingScrollPhysics::new().create_ballistic_simulation(metrics, velocity)
    }

    fn boundary_velocity(
        &self,
        metrics: &flui_widgets::ScrollMetrics,
        velocity: f64,
    ) -> Option<f64> {
        if let Some((controller, to)) = JUMP.with_borrow_mut(Option::take) {
            controller.jump_to(to).expect("no build is running");
        }
        ClampingScrollPhysics::new().boundary_velocity(metrics, velocity)
    }
}

/// A physics that moves the offset while a run is rebuilt for new extents
/// takes the run over: the obsolete run stops where the physics put the
/// offset instead of applying its stale motion from there.
pub(crate) fn a_rebuild_taken_over_by_its_physics_stops_the_obsolete_run() {
    let controller = ScrollController::new();
    let height = Rc::new(Cell::new(5300.0));
    let resized = Rc::new(flui_foundation::ChangeNotifier::new());
    let mut t = show(
        300.0,
        300.0,
        resizable_list(&controller, &height, &resized, |list| {
            list.physics(Rc::new(JumpingPhysics))
        }),
    );
    t.perform(&fast_fling());
    t.pump_for(FRAME * 3);
    let coasting = controller.pixels();
    t.pump();
    assert!(controller.pixels() > coasting, "the fling coasts");
    JUMP.with_borrow_mut(|jump| *jump = Some((controller.clone(), 300.0)));
    height.set(4300.0);
    resized.notify_listeners();
    t.pump_for(FRAME * 120);
    assert!(
        JUMP.with_borrow(Option::is_none),
        "the rebuild asked the physics"
    );
    assert_eq!(
        controller.pixels(),
        300.0,
        "the run stopped where the physics put it"
    );
    assert!(
        !controller.position().is_scrolling(),
        "and its activity ended"
    );
    t.finish();
}

/// Anchors at 0, 500 and 1000 px.
fn three_anchors() -> flui_widgets::SharedSnapPolicy {
    Rc::new(flui_widgets::AnchorSnap::try_new([0.0, 500.0, 1000.0]).expect("three anchors"))
}

/// A drag from 800 that comes to rest at 740 and lifts: the snap settles
/// toward the anchor at 500. Returns the mounted list a few frames into it.
fn settling_toward_500(
    controller: &ScrollController,
    height: &Rc<Cell<f64>>,
    resized: &Rc<flui_foundation::ChangeNotifier>,
) -> Tester {
    let mut t = show(
        300.0,
        300.0,
        resizable_snapping_list(controller, Some(three_anchors()), height, resized),
    );
    controller.jump_to(800.0).expect("no build is running");
    t.pump();
    t.perform(&seq::slow(
        Device::Touch,
        at(150.0, 100.0),
        at(150.0, 160.0),
    ));
    t.pump_for(FRAME * 4);
    let settling = controller.pixels();
    assert!(
        settling > 600.0 && settling < 740.0,
        "the snap settles toward 500, at {settling}"
    );
    t
}

/// A snap whose target the new extents still hold, while layout clamps the
/// offset under it: the end moves in from 1000 to 600 while the settle is
/// above 600, and the settle still rests on its anchor at 500.
pub(crate) fn a_snap_rests_on_its_target_when_the_end_clamps_the_offset() {
    let controller = ScrollController::new();
    let height = Rc::new(Cell::new(1300.0));
    let resized = Rc::new(flui_foundation::ChangeNotifier::new());
    let mut t = settling_toward_500(&controller, &height, &resized);
    height.set(900.0);
    resized.notify_listeners();
    t.pump_for(FRAME * 120);
    assert_eq!(controller.max_scroll_extent(), 600.0, "the end moved in");
    assert!(
        (controller.pixels() - 500.0).abs() <= 0.5,
        "the settle rests on its anchor, at {}",
        controller.pixels()
    );
    t.finish();
}

/// A settle whose target the content no longer reaches turns to the end of the content, and goes on to its
/// target when the content reaches it again: a list settles up toward its anchor at 500 as its end moves in
/// to 450 and back out.
pub(crate) fn a_snap_cut_short_by_the_end_goes_on_when_the_end_moves_out() {
    let controller = ScrollController::new();
    let height = Rc::new(Cell::new(1300.0));
    let resized = Rc::new(flui_foundation::ChangeNotifier::new());
    let mut t = show(
        300.0,
        300.0,
        resizable_snapping_list(&controller, Some(three_anchors()), &height, &resized),
    );
    controller.jump_to(360.0).expect("no build is running");
    t.pump();
    t.perform(&seq::slow(
        Device::Touch,
        at(150.0, 100.0),
        at(150.0, 160.0),
    ));
    t.pump_for(FRAME * 2);
    for end in [450.0, 1000.0] {
        height.set(end + 300.0);
        resized.notify_listeners();
        t.pump_for(FRAME * 2);
        let settling = controller.pixels();
        assert!(
            settling > 300.0 && settling < 450.0,
            "premise: on its way with the end at {end}, at {settling}"
        );
    }
    t.pump_for(FRAME * 120);
    assert!(
        (controller.pixels() - 500.0).abs() <= 0.5,
        "the settle rests on its anchor, at {}",
        controller.pixels()
    );
    t.finish();
}

/// A list whose content shrinks under an animation goes on from its new end to where the animation goes,
/// for the time that is left: it never shows the room past its content, never turns back, and it comes to rest
/// there, less what an ancestor took of it.
pub(crate) fn a_list_that_shrinks_under_an_animation_goes_on_from_its_end() {
    struct Case {
        name: &'static str,
        from: f64,
        to: f64,
        /// What an ancestor takes of the first steps, and of the steps in the shorter list.
        taken: [f64; 2],
        /// The end the content moves out to a frame later.
        regrown: Option<f64>,
        /// What layout moves the offset by once the list moves again, as rows above it measured otherwise.
        corrected: f64,
        scale: f64,
        rests: f64,
    }
    let plain = Case {
        name: "back to the start",
        from: 2000.0,
        to: 100.0,
        taken: [0.0; 2],
        regrown: None,
        corrected: 0.0,
        scale: 1.0,
        rests: 100.0,
    };
    let cases = [
        Case {
            name: "the end moves out again",
            regrown: Some(600.0),
            ..plain
        },
        Case {
            name: "an ancestor took of it before",
            taken: [60.0, 0.0],
            rests: 160.0,
            ..plain
        },
        Case {
            name: "an ancestor takes of it meanwhile",
            taken: [0.0, 60.0],
            rests: 160.0,
            ..plain
        },
        Case {
            name: "in a scaled subtree",
            scale: 1.1,
            ..plain
        },
        Case {
            name: "layout corrects the offset once it moves again",
            corrected: 30.0,
            rests: 130.0,
            ..plain
        },
        Case {
            name: "to an offset past the new end",
            to: 800.0,
            rests: 500.0,
            ..plain
        },
        Case {
            name: "to an offset past the new end, which moves out again",
            to: 800.0,
            regrown: Some(900.0),
            rests: 800.0,
            ..plain
        },
        Case {
            name: "away from the start, where an ancestor took of it before",
            from: 0.0,
            to: 2000.0,
            taken: [60.0, 0.0],
            rests: 500.0,
            ..plain
        },
        Case {
            name: "away from the start",
            from: 0.0,
            to: 2000.0,
            rests: 500.0,
            ..plain
        },
        plain,
    ];
    for case in cases {
        let name = case.name;
        let controller = ScrollController::new();
        let height = Rc::new(Cell::new(2300.0));
        let resized = Rc::new(flui_foundation::ChangeNotifier::new());
        let ancestor = crate::nested_scroll::Probe::new();
        let takes = Rc::new(Cell::new(0.0_f64));
        ancestor.set_pre({
            let takes = Rc::clone(&takes);
            move |step| {
                let taken = takes.get().min(step.available.y.abs());
                takes.set(takes.get() - taken);
                Vec2::new(0.0, taken.copysign(step.available.y))
            }
        });
        let list = resizable_list(&controller, &height, &resized, |list| list);
        let mut t = show(
            300.0,
            300.0,
            NestedScroll::new(
                ancestor.connection(),
                Transform::scale(case.scale, case.scale).child(list),
            ),
        );
        controller.jump_to(case.from).expect("no build is running");
        t.pump();
        takes.set(case.taken[0]);
        controller
            .animate_to(case.to, FRAME * 20, SharedCurve::new(curves::LINEAR))
            .expect("no build is running");
        while (controller.pixels() - case.from).abs() < 150.0 || controller.pixels() < 600.0 {
            t.pump_for(FRAME);
        }
        height.set(800.0);
        resized.notify_listeners();
        t.pump_for(FRAME);
        t.pump_for(FRAME);
        assert_eq!(
            controller.pixels() < 500.0,
            case.rests < 500.0,
            "{name}: it goes on at once, at {}",
            controller.pixels()
        );
        takes.set(case.taken[1]);
        t.pump_for(FRAME);
        if let Some(end) = case.regrown {
            height.set(end + 300.0);
            resized.notify_listeners();
        }
        let mut correction = case.corrected;
        let mut before = controller.pixels();
        for _ in 0..30 {
            t.pump_for(FRAME);
            assert!(
                (0.0..=case.regrown.unwrap_or(500.0)).contains(&controller.pixels()),
                "{name}: at {}",
                controller.pixels()
            );
            assert!(
                (controller.pixels() - before) * (case.rests - before) >= 0.0,
                "{name}: turns back from {before} to {}",
                controller.pixels()
            );
            if correction != 0.0 && controller.pixels() < 500.0 {
                ViewportOffset::correct_by(
                    &mut controller.position(),
                    std::mem::take(&mut correction),
                );
            }
            before = controller.pixels();
        }
        assert!(
            (controller.pixels() - case.rests).abs() < 1e-6,
            "{name}: rests at {}, not {}",
            controller.pixels(),
            case.rests
        );
        t.finish();
    }
}

/// An animation to the start gets there also when layout corrects the offset under it, as it does where rows
/// above measure otherwise than they were estimated, and one a correction would carry past the end rests on
/// the end: both as the animation ends, not before.
pub(crate) fn an_animation_to_an_end_rests_on_it_when_layout_corrects_the_offset() {
    // The curve, one of which stands at its end after a fifth of the time; the frame before which layout corrects
    // the offset, and the first after that in which the list is at the end.
    for (from, to, correction, curve, corrected, arrives) in [
        (1500.0, 0.0, -300.0, SharedCurve::new(curves::LINEAR), 6, 21),
        (1500.0, 0.0, 200.0, SharedCurve::new(curves::LINEAR), 6, 21),
        (
            500.0,
            2000.0,
            300.0,
            SharedCurve::new(curves::LINEAR),
            6,
            21,
        ),
        (
            1500.0,
            0.0,
            200.0,
            SharedCurve::new(Interval::new(0.0, 0.2, curves::EASE_IN)),
            12,
            12,
        ),
    ] {
        let controller = ScrollController::new();
        let mut t = show(
            300.0,
            300.0,
            SingleChildScrollView::new()
                .controller(controller.clone())
                .child(SizedBox::new(300.0, 2300.0)),
        );
        controller.jump_to(from).expect("no build is running");
        t.pump();
        controller
            .animate_to(to, FRAME * 20, curve)
            .expect("no build is running");
        t.pump_for(FRAME * 5);
        for frame in 6..36 {
            if frame == corrected {
                ViewportOffset::correct_by(&mut controller.position(), correction);
            }
            t.pump_for(FRAME);
            assert!(
                frame < corrected || (controller.pixels() == to) == (frame >= arrives),
                "to {to}: frame {frame}"
            );
            assert!(
                (0.0..=2000.0).contains(&controller.pixels()),
                "to {to}: at {}",
                controller.pixels()
            );
        }
        assert_eq!(controller.pixels(), to);
        t.finish();
    }
}

/// A run rebuilt for new extents keeps the mode its release started in: a
/// snap whose policy a rebuild removed still settles on its anchor, and a
/// fling under a policy a rebuild installed still coasts where the physics
/// takes it.
pub(crate) fn a_rebuilt_run_keeps_the_mode_its_release_started_in() {
    use crate::nested_scroll::framed;
    let resized = Rc::new(flui_foundation::ChangeNotifier::new());

    let controller = ScrollController::new();
    let height = Rc::new(Cell::new(1300.0));
    let mut t = settling_toward_500(&controller, &height, &resized);
    t.replace_root(framed(
        300.0,
        300.0,
        resizable_snapping_list(&controller, None, &height, &resized),
    ));
    height.set(1200.0);
    resized.notify_listeners();
    t.pump_for(FRAME * 120);
    assert!(
        (controller.pixels() - 500.0).abs() <= 0.5,
        "a snap whose policy was removed still rests on its anchor, at {}",
        controller.pixels()
    );
    t.finish();

    let coast = |install: bool| {
        let controller = ScrollController::new();
        let height = Rc::new(Cell::new(5300.0));
        let mut t = show(
            300.0,
            300.0,
            resizable_snapping_list(&controller, None, &height, &resized),
        );
        t.perform(&fast_fling());
        t.pump_for(FRAME * 3);
        if install {
            let snap = Some(three_anchors());
            t.replace_root(framed(
                300.0,
                300.0,
                resizable_snapping_list(&controller, snap, &height, &resized),
            ));
        }
        height.set(4300.0);
        resized.notify_listeners();
        t.pump_for(FRAME * 240);
        t.finish();
        controller.pixels()
    };
    let coasted = coast(false);
    assert!(
        coasted > 500.0,
        "the fling coasts past the anchors' reach: {coasted}"
    );
    assert_eq!(
        coast(true),
        coasted,
        "a policy installed while the fling coasts leaves it to the physics"
    );
}

/// A scrollable rebuilt with a fresh physics value every frame, as a build
/// that writes `.physics(Rc::new(..))` does, keeps its fling: the run goes
/// on, bounces past the edge and comes back to rest exactly on it, and a
/// press after it rests reaches the content as a tap.
pub(crate) fn a_fresh_physics_each_build_keeps_the_fling_and_its_bounce() {
    use crate::nested_scroll::framed;
    use flui_widgets::GestureDetector;
    let controller = ScrollController::new();
    let max_extent = 500.0_f64;
    let taps = Rc::new(Cell::new(0_u32));
    let tree = || {
        let taps = Rc::clone(&taps);
        let physics: SharedScrollPhysics = Rc::new(BouncingScrollPhysics::new());
        framed(
            300.0,
            300.0,
            SingleChildScrollView::new()
                .controller(controller.clone())
                .physics(physics)
                .child(
                    GestureDetector::new()
                        .behavior(flui_interaction::pointer::HitTestBehavior::Opaque)
                        .on_tap(move |_| taps.set(taps.get() + 1))
                        .child(SizedBox::new(300.0, 800.0)),
                ),
        )
    };
    let mut t = Tester::mount(tree());
    controller.jump_to(300.0).expect("no build is running");
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(150.0, 250.0));
    finger.sweep(&mut t, &even(150.0, 250.0, 150.0, 4));
    assert!(
        controller.pixels() < max_extent,
        "released inside the range"
    );
    let mut furthest = controller.pixels();
    finger.release(&mut t);

    for frame in 0..240 {
        let before = controller.pixels();
        t.replace_root(tree());
        t.pump();
        if frame < 3 {
            assert!(
                controller.pixels() > before,
                "frame {frame}: the rebuilt scrollable keeps flinging, at {}",
                controller.pixels()
            );
        }
        furthest = furthest.max(controller.pixels());
    }
    assert!(
        furthest > max_extent + 1.0,
        "the fling bounces past the edge; furthest {furthest:.3}"
    );
    assert_eq!(controller.pixels(), max_extent, "rests exactly on the edge");

    finger.press(&mut t, pt(150.0, 150.0));
    finger.release(&mut t);
    t.pump();
    assert_eq!(taps.get(), 1, "a press on the resting list is a tap");
    t.finish();
}

fn nested_fling_content(
    outer: &ScrollController,
    inner: &ScrollController,
    outer_axis: flui_foundation::geometry::Axis,
    inner_axis: flui_foundation::geometry::Axis,
    inner_reversed: bool,
    bouncing: bool,
) -> impl flui_view::View {
    use flui_foundation::geometry::Axis;
    let mut child = SingleChildScrollView::new()
        .controller(inner.clone())
        .scroll_direction(inner_axis)
        .reverse(inner_reversed)
        .child(match inner_axis {
            Axis::Vertical => SizedBox::new(300.0, 1000.0),
            Axis::Horizontal => SizedBox::new(1000.0, 300.0),
        });
    if bouncing {
        child = child.physics(Rc::new(BouncingScrollPhysics::new()));
    }
    let child = flui_widgets::Align::new(flui_painting::Alignment::TOP_LEFT)
        .child(SizedBox::new(200.0, 200.0).child(child));
    let content: flui_view::BoxedView = match outer_axis {
        Axis::Vertical => flui_widgets::Column::new(vec![
            SizedBox::new(300.0, 600.0).boxed(),
            SizedBox::new(300.0, 200.0).child(child).boxed(),
            SizedBox::new(300.0, 4800.0).boxed(),
        ])
        .boxed(),
        Axis::Horizontal => flui_widgets::Row::new(vec![
            SizedBox::new(600.0, 300.0).boxed(),
            SizedBox::new(200.0, 300.0).child(child).boxed(),
            SizedBox::new(4800.0, 300.0).boxed(),
        ])
        .boxed(),
    };
    SingleChildScrollView::new()
        .controller(outer.clone())
        .scroll_direction(outer_axis)
        .child(content)
}

/// A finger that drags the inner scrollable of [`nested_fling_content`] 60 px toward its end
/// at 1875 px/s, and stays down: the first sample crosses the slop and moves nothing.
fn drag_inner(
    t: &mut Tester,
    axis: flui_foundation::geometry::Axis,
    reversed: bool,
) -> HeldPointer {
    use flui_foundation::geometry::Axis;
    let samples = if reversed {
        [10.0, 40.0, 70.0, 100.0]
    } else {
        [190.0, 160.0, 130.0, 100.0]
    };
    let at = |main: f64| match axis {
        Axis::Vertical => pt(100.0, main),
        Axis::Horizontal => pt(main, 100.0),
    };
    let finger = HeldPointer::touch();
    finger.press(t, at(samples[0]));
    let rest: Vec<LogicalPoint> = samples[1..].iter().map(|&main| at(main)).collect();
    finger.sweep(t, &rest);
    finger
}

/// [`drag_inner`] lifted while it moves: the inner scrollable flings toward its end.
fn release_inner_fling(t: &mut Tester, axis: flui_foundation::geometry::Axis, reversed: bool) {
    drag_inner(t, axis, reversed).release(t);
}

pub(crate) fn nested_fling_hands_remaining_velocity_to_matching_parent_axes() {
    use flui_foundation::geometry::Axis::{Horizontal, Vertical};
    for axis in [Vertical, Horizontal] {
        let (outer, inner) = (ScrollController::new(), ScrollController::new());
        let mut t = show(
            300.0,
            300.0,
            nested_fling_content(&outer, &inner, axis, axis, false, false),
        );
        outer.jump_to(600.0).expect("no build is running");
        inner.jump_to(610.0).expect("no build is running");
        t.pump();
        let finger = drag_inner(&mut t, axis, false);
        assert_eq!(
            inner.pixels(),
            670.0,
            "{axis:?}: actual inner drag receives the post-threshold move"
        );
        assert_eq!(
            outer.pixels(),
            600.0,
            "parent does not also consume the drag"
        );
        finger.release(&mut t);
        t.pump_for(FRAME * 15);
        assert_eq!(inner.pixels(), 800.0, "inner hits its real hard extent");
        assert!(
            outer.pixels() > 600.0,
            "{axis:?}: residual fling reaches parent, got {}",
            outer.pixels()
        );
        t.pump_for(FRAME * 500);
        assert!(
            !outer.position().is_scrolling(),
            "parent eventually settles"
        );
        assert!(
            !inner.position().is_scrolling(),
            "inner retires its transferred motion"
        );
        t.finish();
    }
}

pub(crate) fn nested_fling_parent_boundary_policy_receives_presentation_pixel_ratio() {
    use flui_animation::Simulation;
    use flui_widgets::{ScrollMetrics, ScrollPhysics};

    #[derive(Debug)]
    struct HighDensityPhysics;
    impl ScrollPhysics for HighDensityPhysics {
        fn apply_boundary_conditions(&self, metrics: &ScrollMetrics, proposed: f64) -> f64 {
            if metrics.device_pixel_ratio.get() != 2.0 {
                return metrics.pixels;
            }
            ClampingScrollPhysics::new().apply_boundary_conditions(metrics, proposed)
        }
        fn create_ballistic_simulation(
            &self,
            metrics: &ScrollMetrics,
            velocity: f64,
        ) -> Option<Box<dyn Simulation>> {
            ClampingScrollPhysics::new().create_ballistic_simulation(metrics, velocity)
        }
        fn boundary_velocity(&self, metrics: &ScrollMetrics, velocity: f64) -> Option<f64> {
            ClampingScrollPhysics::new().boundary_velocity(metrics, velocity)
        }
    }

    for density_sensitive in [false, true] {
        let (outer, inner) = (ScrollController::new(), ScrollController::new());
        let physics: SharedScrollPhysics = if density_sensitive {
            Rc::new(HighDensityPhysics)
        } else {
            Rc::new(ClampingScrollPhysics::new())
        };
        let parent = SingleChildScrollView::new()
            .controller(outer.clone())
            .physics(physics)
            .child(flui_widgets::Column::new(vec![
                SizedBox::new(300.0, 600.0).boxed(),
                SizedBox::new(300.0, 200.0)
                    .child(
                        flui_widgets::Align::new(flui_painting::Alignment::TOP_LEFT).child(
                            SizedBox::new(200.0, 200.0).child(
                                SingleChildScrollView::new()
                                    .controller(inner.clone())
                                    .child(SizedBox::new(300.0, 1000.0)),
                            ),
                        ),
                    )
                    .boxed(),
                SizedBox::new(300.0, 4800.0).boxed(),
            ]));
        let dense = WindowSpec::new(300, 300).scale(
            flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio in range"),
        );
        let mut t = Tester::mount_in(
            crate::nested_scroll::framed(300.0, 300.0, parent),
            TestWindow::new(dense),
        );
        assert_eq!(inner.position().max_scroll_extent(), 800.0);
        for _ in 0..2 {
            outer.jump_to(600.0).expect("no build is running");
            inner.jump_to(610.0).expect("no build is running");
            t.pump();
            let finger = drag_inner(&mut t, flui_foundation::geometry::Axis::Vertical, false);
            assert_eq!(inner.pixels(), 670.0, "actual child release premise");
            assert_eq!(outer.pixels(), 600.0, "parent has not consumed the drag");
            finger.release(&mut t);
            t.pump_for(FRAME * 15);
            assert_eq!(inner.pixels(), 800.0, "child reaches its hard edge");
            assert!(
                outer.pixels() > 600.0,
                "density_sensitive={density_sensitive}: the real DPR2 parent's policy accepts the impulse, got {}",
                outer.pixels()
            );
        }
        t.finish();
    }
}

pub(crate) fn nested_fling_same_controller_rebuild_preserves_accepted_handoff() {
    use flui_foundation::geometry::Axis::{Horizontal, Vertical};
    for axis in [Vertical, Horizontal] {
        let (outer, inner) = (ScrollController::new(), ScrollController::new());
        let mut t = show(
            300.0,
            300.0,
            nested_fling_content(&outer, &inner, axis, axis, false, false),
        );
        for rebuild in [false, true, false] {
            outer.jump_to(600.0).expect("no build is running");
            inner.jump_to(610.0).expect("no build is running");
            t.pump();
            let finger = drag_inner(&mut t, axis, false);
            assert_eq!(inner.pixels(), 670.0, "actual post-threshold drag");
            assert_eq!(outer.pixels(), 600.0, "parent has not consumed the drag");
            finger.release(&mut t);
            if rebuild {
                t.replace_root(crate::nested_scroll::framed(
                    300.0,
                    300.0,
                    nested_fling_content(&outer, &inner, axis, axis, false, false),
                ));
            }
            t.pump_for(FRAME * 15);
            assert_eq!(inner.pixels(), 800.0, "child reaches its actual extent");
            assert!(
                outer.pixels() > 600.0,
                "{axis:?}, rebuild={rebuild}: same controllers retain accepted handoff, got {}",
                outer.pixels()
            );
        }
        t.finish();
    }
}

pub(crate) fn nested_fling_projects_reversed_child_and_preserves_orthogonal_and_bounce_policy() {
    use flui_foundation::geometry::Axis::{Horizontal, Vertical};
    for (outer_axis, reversed, bouncing, transfers) in [
        (Vertical, true, false, true),
        (Horizontal, false, false, false),
        (Vertical, false, true, false),
    ] {
        let (outer, inner) = (ScrollController::new(), ScrollController::new());
        let mut t = show(
            300.0,
            300.0,
            nested_fling_content(&outer, &inner, outer_axis, Vertical, reversed, bouncing),
        );
        outer.jump_to(600.0).expect("no build is running");
        inner.jump_to(610.0).expect("no build is running");
        t.pump();
        let finger = drag_inner(&mut t, Vertical, reversed);
        assert_eq!(
            inner.pixels(),
            670.0,
            "premise: real child drag moves toward its end after recognition"
        );
        finger.release(&mut t);
        t.pump_for(FRAME * 500);
        assert_eq!(inner.pixels(), 800.0, "child settles at its actual extent");
        if transfers {
            assert!(
                outer.pixels() < 600.0,
                "reversed child's physical impulse decreases normal parent offset"
            );
        } else {
            assert_eq!(
                outer.pixels(),
                600.0,
                "orthogonal parent or child bounce never receives a fling"
            );
        }
        assert!(!outer.position().is_scrolling());
        assert!(!inner.position().is_scrolling());
        t.finish();
    }
}

pub(crate) fn replacing_parent_invalidates_old_fling_handoff_and_next_gesture_recovers() {
    use flui_foundation::geometry::Axis::Vertical;
    let (old, new, inner) = (
        ScrollController::new(),
        ScrollController::with_initial_scroll_offset(600.0),
        ScrollController::new(),
    );
    let mut t = show(
        300.0,
        300.0,
        nested_fling_content(&old, &inner, Vertical, Vertical, false, false),
    );
    old.jump_to(600.0).expect("no build is running");
    inner.jump_to(610.0).expect("no build is running");
    t.pump();
    let finger = drag_inner(&mut t, Vertical, false);
    assert_eq!(inner.pixels(), 670.0);
    finger.release(&mut t);
    t.replace_root(crate::nested_scroll::framed(
        300.0,
        300.0,
        nested_fling_content(&new, &inner, Vertical, Vertical, false, false),
    ));
    t.pump_for(FRAME * 15);
    assert_eq!(
        old.pixels(),
        600.0,
        "retired parent cannot receive a later edge impulse"
    );
    assert_eq!(
        new.pixels(),
        600.0,
        "new owner cannot inherit an old accepted handoff"
    );
    inner.jump_to(610.0).expect("no build is running");
    t.pump();
    release_inner_fling(&mut t, Vertical, false);
    t.pump_for(FRAME * 15);
    assert!(
        new.pixels() > 600.0,
        "new gesture resolves the current parent owner"
    );
    let retired = new.pixels();
    t.replace_root(SizedBox::new(300.0, 300.0));
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        new.pixels(),
        retired,
        "unmount retires the transferred trajectory"
    );
    t.finish();
}

pub(crate) fn nested_fling_failure_keeps_first_panic_and_a_new_gesture_makes_progress() {
    use flui_foundation::geometry::Axis::Vertical;
    use std::sync::atomic::{AtomicBool, Ordering};
    for competing in [false, true] {
        let (outer, inner) = (ScrollController::new(), ScrollController::new());
        let mut t = show(
            300.0,
            300.0,
            nested_fling_content(&outer, &inner, Vertical, Vertical, false, false),
        );
        outer.jump_to(600.0).expect("no build is running");
        inner.jump_to(610.0).expect("no build is running");
        t.pump();
        let listenable = outer.listenable();
        let first = Arc::new(AtomicBool::new(true));
        let fail = Arc::clone(&first);
        let first_id = listenable.listen(std::rc::Rc::new(move || {
            assert!(
                !fail.swap(false, Ordering::SeqCst),
                "first parent handoff notification"
            );
        }));
        let second = Arc::new(AtomicBool::new(competing));
        let fail = Arc::clone(&second);
        let second_id = listenable.listen(std::rc::Rc::new(move || {
            assert!(
                !fail.swap(false, Ordering::SeqCst),
                "second parent handoff notification"
            );
        }));
        release_inner_fling(&mut t, Vertical, false);
        let ((), log) = flui_testing::log_capture::capture(|| {
            t.pump_for(FRAME * 15);
        });
        assert_contained_sampling_failure(&log, "first parent handoff notification");
        let expected = if competing {
            vec![
                "first parent handoff notification",
                "second parent handoff notification",
            ]
        } else {
            vec!["first parent handoff notification"]
        };
        assert_notification_failures(&log, &expected);
        assert!(!first.load(Ordering::SeqCst));
        assert!(
            !second.load(Ordering::SeqCst),
            "competing notification cleanup completed"
        );
        assert!(
            outer.pixels() > 600.0,
            "contained notification failures do not stall accepted motion"
        );
        first_id.detach();
        second_id.detach();
        outer.jump_to(600.0).expect("no build is running");
        inner.jump_to(610.0).expect("no build is running");
        t.pump();
        release_inner_fling(&mut t, Vertical, false);
        t.pump_for(FRAME * 15);
        assert!(
            outer.pixels() > 600.0,
            "after containment a fresh gesture still hands off"
        );
        t.finish();
    }
}

fn assert_contained_sampling_failure(log: &flui_testing::log_capture::CapturedLog, expected: &str) {
    let reports: Vec<_> = log
        .records()
        .iter()
        .filter(|record| record.message == "presentation sampling failure contained")
        .collect();
    assert_eq!(
        reports.len(),
        1,
        "one accepted operation reports once: {log}"
    );
    let report = reports[0];
    assert_eq!(
        report.field("first"),
        Some("SamplingFailure { stage: Animation, origin: Delivery }"),
        "the committed animation's delivery preserves provenance: {log}"
    );
    assert_eq!(report.field("blocking"), Some("None"), "{log}");
    assert_eq!(report.field("disposition"), Some("Contained"), "{log}");
    assert_eq!(report.field("admitted_attempt"), Some("true"), "{log}");
    assert!(
        report
            .field("panic_message")
            .is_some_and(|text| text.contains(expected)),
        "the first actual callback failure remains authoritative: {log}"
    );
}

fn assert_notification_failures(log: &flui_testing::log_capture::CapturedLog, expected: &[&str]) {
    let reported: Vec<_> = log
        .records()
        .iter()
        .filter(|record| record.target == "flui.notifier")
        .filter_map(|record| record.field("panic_payload"))
        .collect();
    assert!(
        reported.starts_with(expected)
            && reported[expected.len()..]
                .iter()
                .all(|message| *message == expected[0]),
        "the actual notifier reports the first failure before competing failures: {log}"
    );
}

fn assert_scroll_failure(payload: &Box<dyn std::any::Any + Send>, expected: &str) {
    let text = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .expect("the scroll boundary preserves the first failure text");
    assert!(text.contains(expected), "first failure: {text}");
}

pub(crate) fn nested_fling_equal_edge_jump_cancels_old_handoff_and_next_gesture_recovers() {
    use flui_foundation::geometry::Axis::Vertical;
    use std::sync::atomic::{AtomicBool, Ordering};
    let (outer, inner) = (ScrollController::new(), ScrollController::new());
    let mut t = show(
        300.0,
        300.0,
        nested_fling_content(&outer, &inner, Vertical, Vertical, false, false),
    );
    outer.jump_to(600.0).expect("no build is running");
    inner.jump_to(610.0).expect("no build is running");
    t.pump();
    let pending_jump = Arc::new(AtomicBool::new(true));
    let jump = Arc::clone(&pending_jump);
    let controller = inner.clone();
    let listenable = inner.listenable();
    let listener = listenable.listen(std::rc::Rc::new(move || {
        if controller.pixels() == 800.0 && jump.swap(false, Ordering::SeqCst) {
            // Explicit programmatic cancellation must win even when it leaves
            // the already-committed edge pixels unchanged.
            controller.jump_to(800.0).expect("no build is running");
        }
    }));
    let finger = drag_inner(&mut t, Vertical, false);
    assert_eq!(
        inner.pixels(),
        670.0,
        "actual release retains its accepted velocity"
    );
    finger.release(&mut t);
    t.pump_for(FRAME * 15);
    assert!(
        !pending_jump.load(Ordering::SeqCst),
        "edge notification actually reentered jump_to"
    );
    assert_eq!(inner.pixels(), 800.0);
    assert_eq!(
        outer.pixels(),
        600.0,
        "the explicit equal-edge jump cancels the older residual impulse"
    );
    listener.detach();
    inner.jump_to(610.0).expect("no build is running");
    outer.jump_to(600.0).expect("no build is running");
    t.pump();
    release_inner_fling(&mut t, Vertical, false);
    t.pump_for(FRAME * 15);
    assert!(
        outer.pixels() > 600.0,
        "a fresh gesture can still hand off after cancellation"
    );
    t.finish();
}

pub(crate) fn nested_fling_skips_saturated_parent_and_reentrant_jump_retires_transfer() {
    let (outer, middle, inner) = (
        ScrollController::new(),
        ScrollController::new(),
        ScrollController::new(),
    );
    let leaf = SingleChildScrollView::new()
        .controller(inner.clone())
        .child(SizedBox::new(200.0, 1000.0));
    let middle_view = SingleChildScrollView::new()
        .controller(middle.clone())
        .child(flui_widgets::Column::new(vec![
            SizedBox::new(200.0, 800.0).boxed(),
            SizedBox::new(200.0, 200.0).child(leaf).boxed(),
        ]));
    let outer_view = SingleChildScrollView::new()
        .controller(outer.clone())
        .child(flui_widgets::Column::new(vec![
            SizedBox::new(200.0, 600.0).boxed(),
            SizedBox::new(200.0, 200.0).child(middle_view).boxed(),
            SizedBox::new(200.0, 4800.0).boxed(),
        ]));
    let mut t = show(200.0, 200.0, outer_view);
    outer.jump_to(600.0).expect("no build is running");
    middle.jump_to(800.0).expect("no build is running");
    inner.jump_to(610.0).expect("no build is running");
    t.pump();
    let finger = drag_inner(&mut t, flui_foundation::geometry::Axis::Vertical, false);
    assert_eq!(
        inner.pixels(),
        670.0,
        "leaf claimed the post-threshold move"
    );
    finger.release(&mut t);
    t.pump_for(FRAME * 15);
    assert_eq!(
        middle.pixels(),
        800.0,
        "saturated intermediate ancestor stays clamped"
    );
    assert!(
        outer.pixels() > 600.0,
        "remaining impulse reaches the nearest willing ancestor"
    );

    outer.jump_to(600.0).expect("no build is running");
    inner.jump_to(610.0).expect("no build is running");
    t.pump();
    let once = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let entered = Arc::clone(&once);
    let reentrant = outer.clone();
    let listenable = outer.listenable();
    let listener = listenable.listen(std::rc::Rc::new(move || {
        if entered.swap(false, std::sync::atomic::Ordering::SeqCst) {
            reentrant.jump_to(123.0).expect("no build is running");
        }
    }));
    release_inner_fling(&mut t, flui_foundation::geometry::Axis::Vertical, false);
    t.pump_for(FRAME * 15);
    assert!(
        !once.load(std::sync::atomic::Ordering::SeqCst),
        "real transferred motion invoked the reentrant listener"
    );
    assert_eq!(
        outer.pixels(),
        123.0,
        "reentrant jump cancels the accepted trajectory"
    );
    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        outer.pixels(),
        123.0,
        "no older handoff overwrites the new position"
    );
    listener.detach();
    outer.jump_to(600.0).expect("no build is running");
    inner.jump_to(610.0).expect("no build is running");
    t.pump();
    release_inner_fling(&mut t, flui_foundation::geometry::Axis::Vertical, false);
    t.pump_for(FRAME * 15);
    assert!(
        outer.pixels() > 600.0,
        "fresh handoff recovers after reentry"
    );
    t.finish();
}

fn reveal_target_content(axis: flui_foundation::geometry::Axis) -> flui_view::BoxedView {
    reveal_target_content_at(axis, 600.0)
}

pub(crate) fn nested_fling_bouncing_parent_at_extent_absorbs_before_grandparent() {
    use flui_foundation::geometry::Axis::Vertical;
    let (outer, middle, inner) = (
        ScrollController::new(),
        ScrollController::new(),
        ScrollController::new(),
    );
    let leaf = SingleChildScrollView::new()
        .controller(inner.clone())
        .child(SizedBox::new(200.0, 1000.0));
    let middle_view = SingleChildScrollView::new()
        .controller(middle.clone())
        .physics(Rc::new(BouncingScrollPhysics::new()))
        .child(flui_widgets::Column::new(vec![
            SizedBox::new(200.0, 800.0).boxed(),
            SizedBox::new(200.0, 200.0).child(leaf).boxed(),
        ]));
    let outer_view = SingleChildScrollView::new()
        .controller(outer.clone())
        .child(flui_widgets::Column::new(vec![
            SizedBox::new(200.0, 600.0).boxed(),
            SizedBox::new(200.0, 200.0).child(middle_view).boxed(),
            SizedBox::new(200.0, 4800.0).boxed(),
        ]));
    let mut t = show(200.0, 200.0, outer_view);
    outer.jump_to(600.0).expect("no build is running");
    middle.jump_to(800.0).expect("no build is running");
    inner.jump_to(610.0).expect("no build is running");
    t.pump();
    assert_eq!(
        middle.position().max_scroll_extent(),
        800.0,
        "parent starts at its outward edge"
    );
    let finger = drag_inner(&mut t, Vertical, false);
    assert_eq!(
        inner.pixels(),
        670.0,
        "actual leaf claimed the post-threshold move"
    );
    finger.release(&mut t);
    let mut parent_overscrolled = false;
    for _ in 0..40 {
        t.pump_for(Duration::from_millis(16));
        parent_overscrolled |= middle.pixels() > 800.0;
        assert_eq!(
            outer.pixels(),
            600.0,
            "a willing bouncing parent absorbs before grandparent"
        );
    }
    assert!(
        parent_overscrolled,
        "actual parent ballistic physics received the boundary impulse"
    );
    assert_eq!(inner.pixels(), 800.0);
    t.pump_for(FRAME * 500);
    assert_eq!(
        middle.pixels(),
        800.0,
        "absorbed impulse springs back locally"
    );
    assert_eq!(outer.pixels(), 600.0);
    inner.jump_to(610.0).expect("no build is running");
    middle.jump_to(800.0).expect("no build is running");
    t.pump();
    release_inner_fling(&mut t, Vertical, false);
    let mut recovered = false;
    for _ in 0..40 {
        t.pump_for(Duration::from_millis(16));
        recovered |= middle.pixels() > 800.0;
    }
    assert!(
        recovered,
        "next real gesture still reaches the parent physics"
    );
    assert_eq!(outer.pixels(), 600.0);
    t.finish();
}

fn reveal_target_content_at(
    axis: flui_foundation::geometry::Axis,
    before: f64,
) -> flui_view::BoxedView {
    use flui_foundation::geometry::Axis;
    let target = flui_widgets::Semantics::new()
        .container(true)
        .role(SemanticsRole::Button)
        .label("reveal target")
        .child(SizedBox::new(40.0, 40.0))
        .boxed();
    match axis {
        Axis::Vertical => flui_widgets::Column::new(vec![
            SizedBox::new(200.0, before).boxed(),
            target,
            SizedBox::new(200.0, 600.0).boxed(),
        ])
        .boxed(),
        Axis::Horizontal => flui_widgets::Row::new(vec![
            SizedBox::new(before, 200.0).boxed(),
            target,
            SizedBox::new(600.0, 200.0).boxed(),
        ])
        .boxed(),
    }
}

fn request_reveal_target(laid: &LaidOut) {
    use flui_testing::a11y::{Action, ActionRequest, TreeId};
    let tree = laid.a11y_tree().expect("actual published semantics");
    let target = tree
        .find_by_label("reveal target")
        .expect("offscreen target remains addressable");
    let advertised = target.supports_action(Action::ScrollIntoView);
    assert!(
        !target.raw().is_hidden(),
        "an offered offscreen target must survive native hidden-subtree filtering"
    );
    laid.invoke_semantics_action(ActionRequest {
        action: Action::ScrollIntoView,
        target_tree: TreeId::ROOT,
        target_node: target.id(),
        data: None,
    })
    .expect("actual ScrollIntoView request resolves through ancestor scrollables");
    assert!(
        advertised,
        "automatic reveal must also be offered to the native adapter"
    );
}

fn assert_reveal_label_fixture_is_visible(axis: flui_foundation::geometry::Axis) {
    let mut visible = lay_out(
        SingleChildScrollView::new()
            .scroll_direction(axis)
            .child(reveal_target_content_at(axis, 0.0)),
        tight(200.0, 200.0),
    );
    visible.enable_semantics();
    visible.tick();
    assert_reveal_target_visible(&visible);
}

fn assert_reveal_target_visible(laid: &LaidOut) {
    let tree = laid.a11y_tree().expect("republished semantics");
    let target = tree.find_by_label("reveal target").expect("same target");
    let rect = tree.window_bounds(&target).expect("actual target geometry");
    assert!(
        rect.x0 >= -1e-9 && rect.y0 >= -1e-9 && rect.x1 <= 200.0 + 1e-9 && rect.y1 <= 200.0 + 1e-9,
        "requested node is visibly inside the receiving viewport: {rect:?}"
    );
}

pub(crate) fn show_on_screen_reveals_offscreen_targets_on_both_axes_and_reverse() {
    use flui_foundation::geometry::Axis::{Horizontal, Vertical};
    for axis in [Vertical, Horizontal] {
        assert_reveal_label_fixture_is_visible(axis);
        for reversed in [false, true] {
            let scroll = ScrollController::new();
            let view = SingleChildScrollView::new()
                .controller(scroll.clone())
                .scroll_direction(axis)
                .reverse(reversed)
                .child(reveal_target_content(axis));
            let mut laid = lay_out(view, tight(200.0, 200.0));
            laid.enable_semantics();
            laid.tick();
            let before = laid.a11y_tree().expect("tree");
            let target = before
                .find_by_label("reveal target")
                .expect("offscreen node");
            let rect = before.window_bounds(&target).expect("node bounds");
            assert!(
                rect.x0 < 0.0 || rect.y0 < 0.0 || rect.x1 > 200.0 || rect.y1 > 200.0,
                "premise: target is offscreen {axis:?}/{reversed}: {rect:?}"
            );
            request_reveal_target(&laid);
            laid.tick();
            assert!(
                scroll.pixels() > 0.0,
                "real viewport moved toward its offscreen target"
            );
            assert_reveal_target_visible(&laid);
            let revealed = scroll.pixels();
            request_reveal_target(&laid);
            laid.tick();
            assert_eq!(
                scroll.pixels(),
                revealed,
                "already-visible reveal is idempotent"
            );
            scroll.jump_to(0.0).expect("no build is running");
            laid.tick();
            request_reveal_target(&laid);
            laid.tick();
            assert_reveal_target_visible(&laid);
        }
    }
}

pub(crate) fn show_on_screen_walks_nested_axes_and_replacement_uses_current_geometry() {
    use flui_foundation::geometry::Axis::{Horizontal, Vertical};
    for inner_axis in [Vertical, Horizontal] {
        assert_reveal_label_fixture_is_visible(inner_axis);
        let (outer, inner, replacement) = (
            ScrollController::new(),
            ScrollController::new(),
            ScrollController::new(),
        );
        let content = |controller: &ScrollController| {
            SingleChildScrollView::new()
                .controller(outer.clone())
                .child(flui_widgets::Column::new(vec![
                    SizedBox::new(200.0, 600.0).boxed(),
                    SizedBox::new(200.0, 200.0)
                        .child(
                            SingleChildScrollView::new()
                                .controller(controller.clone())
                                .scroll_direction(inner_axis)
                                .child(reveal_target_content(inner_axis)),
                        )
                        .boxed(),
                    SizedBox::new(200.0, 800.0).boxed(),
                ]))
        };
        let mut laid = lay_out(content(&inner), tight(200.0, 200.0));
        laid.enable_semantics();
        laid.tick();
        request_reveal_target(&laid);
        laid.tick();
        assert_eq!(
            inner.pixels(),
            440.0,
            "inner reveals its nearest target edge"
        );
        assert_eq!(
            outer.pixels(),
            600.0,
            "outer reveals the resulting inner viewport"
        );
        assert_reveal_target_visible(&laid);
        outer.jump_to(0.0).expect("no build is running");
        laid.pump_widget(content(&replacement));
        request_reveal_target(&laid);
        laid.tick();
        assert_eq!(
            inner.pixels(),
            440.0,
            "retired controller is not driven by a new request"
        );
        assert_eq!(
            replacement.pixels(),
            440.0,
            "replacement gets its real target geometry"
        );
        assert_eq!(outer.pixels(), 600.0);
        assert_reveal_target_visible(&laid);
    }
}

fn nested_reveal_content(
    outer: &ScrollController,
    inner: &ScrollController,
) -> SingleChildScrollView {
    SingleChildScrollView::new()
        .controller(outer.clone())
        .child(flui_widgets::Column::new(vec![
            SizedBox::new(200.0, 600.0).boxed(),
            SizedBox::new(200.0, 200.0)
                .child(
                    SingleChildScrollView::new()
                        .controller(inner.clone())
                        .child(reveal_target_content(
                            flui_foundation::geometry::Axis::Vertical,
                        )),
                )
                .boxed(),
            SizedBox::new(200.0, 800.0).boxed(),
        ]))
}

pub(crate) fn show_on_screen_failure_continues_live_ancestors_and_fresh_requests_recover() {
    use std::sync::atomic::{AtomicBool, Ordering};
    for competing in [false, true] {
        let (outer, inner) = (ScrollController::new(), ScrollController::new());
        let mut laid = lay_out(nested_reveal_content(&outer, &inner), tight(200.0, 200.0));
        laid.enable_semantics();
        laid.tick();
        let layout_notifications = Rc::new(Cell::new(0));
        let observed = layout_notifications.clone();
        flui_rendering::view::ViewportOffset::add_listener(
            &inner.position(),
            Rc::new(move || {
                observed.set(observed.get() + 1);
            }),
        );
        let first = Arc::new(AtomicBool::new(true));
        let failed = Arc::clone(&first);
        let inner_listenable = inner.listenable();
        let first_id = inner_listenable.listen(std::rc::Rc::new(move || {
            assert!(
                !failed.swap(false, Ordering::SeqCst),
                "first inner reveal notification"
            );
        }));
        let second = Arc::new(AtomicBool::new(competing));
        let failed = Arc::clone(&second);
        let outer_listenable = outer.listenable();
        let second_id = outer_listenable.listen(std::rc::Rc::new(move || {
            assert!(
                !failed.swap(false, Ordering::SeqCst),
                "second outer reveal notification"
            );
        }));
        let (failure, log) = flui_testing::log_capture::capture(|| {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                request_reveal_target(&laid);
            }))
            .expect_err("reveal reports its first failure after delivering live ancestors")
        });
        assert_scroll_failure(&failure, "first inner reveal notification");
        assert_eq!(
            layout_notifications.get(),
            1,
            "an accepted offset still reaches the render listener after a value listener failure"
        );
        let expected = if competing {
            vec![
                "first inner reveal notification",
                "second outer reveal notification",
            ]
        } else {
            vec!["first inner reveal notification"]
        };
        assert_notification_failures(&log, &expected);
        assert!(!first.load(Ordering::SeqCst));
        assert!(
            !second.load(Ordering::SeqCst),
            "live ancestor delivery completed"
        );
        assert_eq!(inner.pixels(), 440.0);
        assert_eq!(
            outer.pixels(),
            600.0,
            "inner failure cannot starve the enclosing viewport"
        );
        first_id.detach();
        second_id.detach();
        inner.jump_to(0.0).expect("no build is running");
        outer.jump_to(0.0).expect("no build is running");
        laid.tick();
        request_reveal_target(&laid);
        laid.tick();
        assert_eq!(inner.pixels(), 440.0);
        assert_eq!(outer.pixels(), 600.0);
        assert_reveal_target_visible(&laid);
    }
}

pub(crate) fn show_on_screen_same_pipeline_reentry_keeps_one_reveal_and_recovers() {
    use flui_semantics::{
        AccessibilityNodeId, ActionCall, SemanticsActionInvocation, SemanticsActionRequest,
    };
    use std::cell::RefCell;
    thread_local! {
        #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
        static PENDING_REVEAL: RefCell<Option<SemanticsActionInvocation>> = const { RefCell::new(None) };
    }
    struct RestoreScope(Option<SemanticsActionInvocation>);
    impl Drop for RestoreScope {
        fn drop(&mut self) {
            let outgoing = PENDING_REVEAL.with(|slot| slot.replace(self.0.take()));
            drop(outgoing);
        }
    }
    let (outer, inner) = (ScrollController::new(), ScrollController::new());
    let mut laid = lay_out(nested_reveal_content(&outer, &inner), tight(200.0, 200.0));
    laid.enable_semantics();
    laid.tick();
    let tree = laid.a11y_tree().expect("actual tree");
    let target = tree
        .find_by_label("reveal target")
        .expect("addressable target")
        .id();
    let invocation = laid
        .pipeline_owner()
        .with(|owner| {
            owner.resolve_semantics_action(SemanticsActionRequest {
                node_id: AccessibilityNodeId::from_u64(target.0)
                    .expect("published nonzero identity"),
                call: ActionCall::ScrollIntoView(None),
            })
        })
        .expect("actual automatic ancestor reveal");
    let _scope = RestoreScope(PENDING_REVEAL.with(|slot| slot.replace(Some(invocation))));
    let listenable = inner.listenable();
    let listener = listenable.listen(std::rc::Rc::new(|| {
        // The notification runs on the same owner thread. Resolve its local
        // pending request without making that request cross-thread ownership.
        let invocation = PENDING_REVEAL.with(|slot| slot.borrow_mut().take());
        if let Some(invocation) = invocation {
            let _ = invocation.invoke();
        }
    }));
    request_reveal_target(&laid);
    laid.tick();
    assert!(
        PENDING_REVEAL.with(|slot| slot.borrow().is_none()),
        "same-pipeline request actually reentered"
    );
    assert_eq!(
        inner.pixels(),
        440.0,
        "reentry cannot apply old reveal geometry twice"
    );
    assert_eq!(outer.pixels(), 600.0);
    assert_reveal_target_visible(&laid);
    listener.detach();
    inner.jump_to(0.0).expect("no build is running");
    outer.jump_to(0.0).expect("no build is running");
    laid.tick();
    request_reveal_target(&laid);
    laid.tick();
    assert_eq!(inner.pixels(), 440.0);
    assert_eq!(outer.pixels(), 600.0);
    assert_reveal_target_visible(&laid);
}

pub(crate) fn show_on_screen_sibling_reentry_delivers_last_target_without_stale_motion() {
    use flui_semantics::{
        AccessibilityNodeId, ActionCall, SemanticsActionInvocation, SemanticsActionRequest,
    };
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicUsize, Ordering};
    thread_local! {
        #[cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local, reason = "Const initializer; Android std macro false positive: https://github.com/rust-lang/rust-clippy/issues/13422"))]
        static PENDING_SIBLING: RefCell<Option<SemanticsActionInvocation>> = const { RefCell::new(None) };
    }
    struct RestoreScope(Option<SemanticsActionInvocation>);
    impl Drop for RestoreScope {
        fn drop(&mut self) {
            let outgoing = PENDING_SIBLING.with(|slot| slot.replace(self.0.take()));
            drop(outgoing);
        }
    }
    let content = |controller: &ScrollController, before, gap| {
        let target = |label| {
            flui_widgets::Semantics::new()
                .container(true)
                .role(SemanticsRole::Button)
                .label(label)
                .child(SizedBox::new(40.0, 40.0))
                .boxed()
        };
        SingleChildScrollView::new()
            .controller(controller.clone())
            .child(flui_widgets::Column::new(vec![
                SizedBox::new(200.0, before).boxed(),
                target("first sibling"),
                SizedBox::new(200.0, gap).boxed(),
                target("second sibling"),
                SizedBox::new(200.0, 800.0).boxed(),
            ]))
    };
    // Both labelled nodes from the same constructor are visible and native
    // addressable when their actual layout positions fit the viewport.
    let mut visible = lay_out(
        content(&ScrollController::new(), 0.0, 40.0),
        tight(200.0, 200.0),
    );
    visible.enable_semantics();
    visible.tick();
    for label in ["first sibling", "second sibling"] {
        let tree = visible.a11y_tree().expect("visible control tree");
        let target = tree.find_by_label(label).expect("visible labelled sibling");
        assert!(!target.raw().is_hidden());
        assert!(target.supports_action(flui_testing::a11y::Action::ScrollIntoView));
        let bounds = tree
            .window_bounds(&target)
            .expect("actual visible geometry");
        assert!(bounds.y0 >= 0.0 && bounds.y1 <= 200.0);
    }
    for first_is_nearer in [true, false] {
        let controller = ScrollController::new();
        let mut laid = lay_out(content(&controller, 600.0, 360.0), tight(200.0, 200.0));
        laid.enable_semantics();
        laid.tick();
        let (first_label, last_label, expected) = if first_is_nearer {
            ("first sibling", "second sibling", 840.0)
        } else {
            ("second sibling", "first sibling", 600.0)
        };
        let tree = laid.a11y_tree().expect("actual offscreen tree");
        let first = tree
            .find_by_label(first_label)
            .expect("first addressable sibling")
            .id();
        let last = tree
            .find_by_label(last_label)
            .expect("last addressable sibling")
            .id();
        let invocation = laid
            .pipeline_owner()
            .with(|owner| {
                owner.resolve_semantics_action(SemanticsActionRequest::new(
                    AccessibilityNodeId::from_u64(last.0).expect("published identity"),
                    ActionCall::ScrollIntoView(None),
                ))
            })
            .expect("actual pending sibling reveal");
        let _scope = RestoreScope(PENDING_SIBLING.with(|slot| slot.replace(Some(invocation))));
        let notifications = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&notifications);
        let listenable = controller.listenable();
        let listener = listenable.listen(std::rc::Rc::new(move || {
            seen.fetch_add(1, Ordering::SeqCst);
            let invocation = PENDING_SIBLING.with(|slot| slot.borrow_mut().take());
            if let Some(invocation) = invocation {
                let _ = invocation.invoke();
            }
        }));
        laid.invoke_semantics_action(flui_testing::a11y::ActionRequest {
            action: flui_testing::a11y::Action::ScrollIntoView,
            target_tree: flui_testing::a11y::TreeId::ROOT,
            target_node: first,
            data: None,
        })
        .expect("first accepted native reveal");
        laid.tick();
        assert!(
            PENDING_SIBLING.with(|slot| slot.borrow().is_none()),
            "sibling request actually reentered"
        );
        assert!(
            notifications.load(Ordering::SeqCst) >= 2,
            "both accepted targets caused actual movement"
        );
        assert_eq!(
            controller.pixels(),
            expected,
            "last sibling wins without reapplying cached geometry: {first_label} then {last_label}"
        );
        let current = laid.a11y_tree().expect("republished geometry");
        let target = current
            .find_by_label(last_label)
            .expect("last target remains present");
        let bounds = current
            .window_bounds(&target)
            .expect("actual last target geometry");
        assert!(
            bounds.y0 >= -1e-9 && bounds.y1 <= 200.0 + 1e-9,
            "last accepted target is visible: {bounds:?}"
        );
        listener.detach();
        controller.jump_to(0.0).expect("no build is running");
        laid.tick();
        let current = laid.a11y_tree().expect("fresh geometry");
        let target = current
            .find_by_label(last_label)
            .expect("fresh target")
            .id();
        laid.invoke_semantics_action(flui_testing::a11y::ActionRequest {
            action: flui_testing::a11y::Action::ScrollIntoView,
            target_tree: flui_testing::a11y::TreeId::ROOT,
            target_node: target,
            data: None,
        })
        .expect("fresh request remains deliverable");
        laid.tick();
        assert_eq!(
            controller.pixels(),
            if first_is_nearer { 840.0 } else { 440.0 }
        );
    }
}

pub(crate) fn nested_fling_custom_physics_failure_and_retirement_preserve_first_and_recover() {
    use flui_animation::Simulation;
    use flui_foundation::geometry::Axis::Vertical;
    use flui_widgets::{ScrollMetrics, ScrollPhysics};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct RetiringSimulation {
        motion: Box<dyn Simulation>,
        fail_drop: Arc<AtomicBool>,
    }
    impl Simulation for RetiringSimulation {
        fn x(&self, time: f64) -> f64 {
            self.motion.x(time)
        }
        fn dx(&self, time: f64) -> f64 {
            self.motion.dx(time)
        }
        fn is_done(&self, time: f64) -> bool {
            self.motion.is_done(time)
        }
    }
    impl Drop for RetiringSimulation {
        fn drop(&mut self) {
            assert!(
                !self.fail_drop.swap(false, Ordering::SeqCst),
                "custom parent simulation retirement failure"
            );
        }
    }
    #[derive(Debug)]
    struct FaultPhysics {
        fail_boundary: Arc<AtomicBool>,
        fail_drop: Arc<AtomicBool>,
    }
    impl ScrollPhysics for FaultPhysics {
        fn apply_boundary_conditions(&self, metrics: &ScrollMetrics, proposed: f64) -> f64 {
            ClampingScrollPhysics::new().apply_boundary_conditions(metrics, proposed)
        }
        fn create_ballistic_simulation(
            &self,
            metrics: &ScrollMetrics,
            velocity: f64,
        ) -> Option<Box<dyn Simulation>> {
            Some(Box::new(RetiringSimulation {
                motion: ClampingScrollPhysics::new()
                    .create_ballistic_simulation(metrics, velocity)?,
                fail_drop: Arc::clone(&self.fail_drop),
            }))
        }
        fn boundary_velocity(&self, metrics: &ScrollMetrics, velocity: f64) -> Option<f64> {
            assert!(
                !self.fail_boundary.swap(false, Ordering::SeqCst),
                "custom parent boundary failure"
            );
            ClampingScrollPhysics::new().boundary_velocity(metrics, velocity)
        }
    }

    for (boundary_fault, retirement_fault) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let (outer, inner) = (ScrollController::new(), ScrollController::new());
        let fail_boundary = Arc::new(AtomicBool::new(boundary_fault));
        let fail_drop = Arc::new(AtomicBool::new(retirement_fault));
        let parent = SingleChildScrollView::new()
            .controller(outer.clone())
            .physics(Rc::new(FaultPhysics {
                fail_boundary: Arc::clone(&fail_boundary),
                fail_drop: Arc::clone(&fail_drop),
            }))
            .child(flui_widgets::Column::new(vec![
                SizedBox::new(200.0, 600.0).boxed(),
                SizedBox::new(200.0, 200.0)
                    .child(
                        SingleChildScrollView::new()
                            .controller(inner.clone())
                            .child(SizedBox::new(200.0, 1000.0)),
                    )
                    .boxed(),
                SizedBox::new(200.0, 4800.0).boxed(),
            ]));
        let mut t = show(200.0, 200.0, parent);
        outer.jump_to(600.0).expect("no build is running");
        inner.jump_to(610.0).expect("no build is running");
        t.pump();
        let finger = drag_inner(&mut t, Vertical, false);
        assert_eq!(inner.pixels(), 670.0);
        finger.release(&mut t);
        let ((), log) = flui_testing::log_capture::capture(|| {
            for _ in 0..500 {
                t.pump();
                let fault_pending = if boundary_fault {
                    fail_boundary.load(Ordering::SeqCst)
                } else {
                    fail_drop.load(Ordering::SeqCst)
                };
                if (boundary_fault || retirement_fault) && !fault_pending {
                    break;
                }
            }
        });
        if boundary_fault || retirement_fault {
            let expected = if boundary_fault {
                "custom parent boundary failure"
            } else {
                "custom parent simulation retirement failure"
            };
            assert_contained_sampling_failure(&log, expected);
            assert_eq!(
                fail_drop.load(Ordering::SeqCst),
                boundary_fault && retirement_fault,
                "a failed boundary prevents creation of the parent simulation"
            );
        } else {
            assert!(
                log.records()
                    .iter()
                    .all(|record| record.message != "presentation sampling failure contained"),
                "healthy custom physics completes without a failure report: {log}"
            );
            assert!(
                outer.pixels() > 600.0,
                "actual custom parent receives the impulse"
            );
        }
        assert!(!fail_boundary.load(Ordering::SeqCst));
        // A failed boundary can leave the uncreated simulation's fault armed.
        // Disable it before checking the next gesture.
        fail_drop.store(false, Ordering::SeqCst);
        inner.jump_to(610.0).expect("no build is running");
        outer.jump_to(600.0).expect("no build is running");
        t.pump();
        release_inner_fling(&mut t, Vertical, false);
        t.pump_for(FRAME * 15);
        assert!(
            outer.pixels() > 600.0,
            "fresh transfer makes progress after containment"
        );
        t.finish();
    }
}

/// A command queued before the scrollable mounted starts its run when the
/// scrollable applies its view, and the activity listeners that run notifies
/// may write signals: that is outside `build`, where the runtime refuses a
/// write.
pub(crate) fn a_command_queued_before_mount_is_serviced_outside_build() {
    let mut laid = lay_out(SizedBox::square(1.0), tight(300.0, 300.0));
    let vsync = Vsync::new();
    laid.adopt_vsync(vsync.clone()).expect("clock admission");
    let reactive = laid.with_build_owner_mut(|owner| owner.signal_graph().clone());
    let signal = reactive.signal(0u32);
    let controller = ScrollController::new();
    // Room to scroll, so the command moves something.
    controller
        .update_dimensions(300.0, 0.0, 500.0)
        .expect("ordered extents");
    let outcome = Rc::new(Cell::new(None));
    let seen = Rc::clone(&outcome);
    let writer = laid.with_build_owner_mut(|owner| owner.writer_source());
    let _listener = controller
        .position()
        .add_activity_listener(Rc::new(move || {
            seen.set(Some(writer.write(|ctx| signal.set(ctx, 1))));
        }));
    controller
        .animate_to(
            100.0,
            Duration::from_secs(1),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build is running");
    assert_eq!(outcome.get(), None, "nothing serves the command yet");

    laid.pump_widget(VsyncScope::new(
        vsync,
        SingleChildScrollView::new()
            .controller(controller)
            .child(SizedBox::new(300.0, 800.0)),
    ));

    assert_eq!(
        outcome.get(),
        Some(Ok(())),
        "the run started and its listener wrote a signal"
    );
}

/// A widget whose `build` drives a scroll controller, recording what the
/// controller answered.
#[derive(Clone, flui_view::prelude::StatefulView)]
struct ScrollInBuild {
    scroll: ScrollController,
    drive: bool,
    outcome: Rc<std::cell::RefCell<Vec<Result<(), flui_foundation::MutatedDuringBuild>>>>,
}

struct ScrollInBuildState;

impl flui_view::StatefulView for ScrollInBuild {
    type State = ScrollInBuildState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        ScrollInBuildState
    }
}

impl flui_view::ViewState<ScrollInBuild> for ScrollInBuildState {
    fn build(&self, view: &ScrollInBuild, _ctx: &dyn flui_view::BuildContext) -> impl IntoView {
        if view.drive {
            let mut outcome = view.outcome.borrow_mut();
            outcome.push(view.scroll.jump_to(200.0));
            outcome.push(view.scroll.animate_to(
                300.0,
                Duration::from_millis(100),
                SharedCurve::new(curves::LINEAR),
            ));
        }
        SizedBox::square(1.0)
    }
}

/// `jump_to` and `animate_to` called from `build` are refused with a typed
/// error and move nothing; the same calls from outside a build land
/// (ADR-0074 §5.2).
pub(crate) fn controller_mutation_during_build_is_refused() {
    let scroll = ScrollController::new();
    let outcome = Rc::new(std::cell::RefCell::new(Vec::new()));
    let tree = |drive: bool| {
        flui_widgets::Column::new((
            SizedBox::new(300.0, 300.0).child(long_list(&scroll)),
            ScrollInBuild {
                scroll: scroll.clone(),
                drive,
                outcome: Rc::clone(&outcome),
            },
        ))
    };
    let mut t = show(300.0, 600.0, tree(false));
    scroll
        .jump_to(10.0)
        .expect("a jump outside build is accepted");
    assert_eq!(scroll.pixels(), 10.0);

    t.replace_root(crate::nested_scroll::framed(300.0, 600.0, tree(true)));
    t.pump_for(FRAME * 3);

    let refused = flui_foundation::MutatedDuringBuild {
        controller: "ScrollController",
    };
    assert_eq!(*outcome.borrow(), vec![Err(refused), Err(refused)]);
    assert_eq!(scroll.pixels(), 10.0, "a refused mutation moves nothing");
    t.finish();
}

/// A behavior that answers every question the same way and counts how often
/// it is asked for physics.
#[derive(Debug)]
struct CountingBehavior {
    physics: SharedScrollPhysics,
    devices: flui_platform::input::capabilities::PointerKindSet,
    asked: Cell<usize>,
}

impl CountingBehavior {
    fn new(
        physics: SharedScrollPhysics,
        devices: flui_platform::input::capabilities::PointerKindSet,
    ) -> Rc<Self> {
        Rc::new(Self {
            physics,
            devices,
            asked: Cell::new(0),
        })
    }
}

impl flui_widgets::ScrollBehavior for CountingBehavior {
    fn physics(&self, _details: &flui_widgets::ScrollBehaviorDetails) -> SharedScrollPhysics {
        self.asked.set(self.asked.get() + 1);
        Rc::clone(&self.physics)
    }

    fn drag_devices(
        &self,
        _details: &flui_widgets::ScrollBehaviorDetails,
    ) -> flui_platform::input::capabilities::PointerKindSet {
        self.devices
    }
}

/// Physics that accepts no motion: every proposed offset stays where it is.
#[derive(Debug)]
struct PinnedPhysics;

impl flui_widgets::ScrollPhysics for PinnedPhysics {
    fn apply_boundary_conditions(
        &self,
        metrics: &flui_widgets::ScrollMetrics,
        _proposed: f64,
    ) -> f64 {
        metrics.pixels
    }

    fn create_ballistic_simulation(
        &self,
        _metrics: &flui_widgets::ScrollMetrics,
        _velocity_px_per_sec: f64,
    ) -> Option<Box<dyn flui_animation::Simulation>> {
        None
    }
}

/// Drag a 300 px viewport over 800 px of `view`'s content up by 50 px and
/// return the offset it lands on.
fn dragged_offset(view: impl Fn(&ScrollController) -> flui_view::BoxedView) -> f64 {
    dragged_offset_with(PointerDevice::Touch, view)
}

fn dragged_offset_with(
    device: PointerDevice,
    view: impl Fn(&ScrollController) -> flui_view::BoxedView,
) -> f64 {
    let controller = ScrollController::new();
    let mut t = show(300.0, 300.0, view(&controller));
    let pointer = HeldPointer::named("dragging", device);
    pointer.press(&mut t, pt(150.0, 200.0));
    pointer.move_to(&mut t, pt(150.0, 150.0));
    // The pointer rests before it lifts, so the release carries no speed.
    t.pump_for(Duration::from_millis(300));
    pointer.release(&mut t);
    let offset = controller.pixels();
    t.finish();
    offset
}

/// With no configuration, a scroll view drags with a finger, a pen and a virtual pointer, and
/// leaves a mouse drag to selection: the mouse scrolls it by its wheel and the scrollbar.
pub(crate) fn the_default_scroll_behavior_leaves_a_mouse_drag_to_selection() {
    let list = |controller: &ScrollController| {
        SingleChildScrollView::new()
            .controller(controller.clone())
            .child(SizedBox::new(300.0, 800.0))
            .boxed()
    };
    for device in [
        PointerDevice::Touch,
        PointerDevice::Pen,
        PointerDevice::Virtual,
    ] {
        assert_eq!(dragged_offset_with(device, list), 50.0, "{device:?} drags");
    }
    assert_eq!(
        dragged_offset_with(PointerDevice::Mouse, list),
        0.0,
        "the mouse leaves the drag"
    );
    let every = |controller: &ScrollController| {
        SingleChildScrollView::new()
            .controller(controller.clone())
            .allowed_devices(flui_platform::input::capabilities::PointerKindSet::all())
            .child(SizedBox::new(300.0, 800.0))
            .boxed()
    };
    assert_eq!(
        dragged_offset_with(PointerDevice::Mouse, every),
        50.0,
        "a view that names every device takes the mouse"
    );
}

/// A scroll view asks the nearest `ScrollConfiguration` for what it leaves
/// open, and what it names itself wins.
pub(crate) fn a_scroll_configuration_answers_what_a_scroll_view_leaves_open() {
    use flui_platform::input::capabilities::PointerKindSet;
    use flui_widgets::{ScrollBehavior, ScrollConfiguration};

    let clamping = || -> SharedScrollPhysics { Rc::new(ClampingScrollPhysics::new()) };
    type Row = (&'static str, Rc<dyn ScrollBehavior>, bool, bool, f64);
    let rows: [Row; 4] = [
        (
            "the behavior's physics",
            CountingBehavior::new(Rc::new(PinnedPhysics), PointerKindSet::all()),
            false,
            false,
            0.0,
        ),
        (
            "the view's physics wins",
            CountingBehavior::new(Rc::new(PinnedPhysics), PointerKindSet::all()),
            true,
            false,
            50.0,
        ),
        (
            "the behavior's devices",
            CountingBehavior::new(clamping(), PointerKindSet::MOUSE),
            false,
            false,
            0.0,
        ),
        (
            "the view's devices win",
            CountingBehavior::new(clamping(), PointerKindSet::MOUSE),
            false,
            true,
            50.0,
        ),
    ];
    for (row, behavior, view_physics, view_devices, expected) in rows {
        let offset = dragged_offset(|controller| {
            let mut view = SingleChildScrollView::new()
                .controller(controller.clone())
                .child(SizedBox::new(300.0, 800.0));
            if view_physics {
                view = view.physics(clamping());
            }
            if view_devices {
                view = view.allowed_devices(PointerKindSet::all());
            }
            ScrollConfiguration::new(Rc::clone(&behavior), view).boxed()
        });
        assert_eq!(offset, expected, "{row}");
    }
}

/// Without a configuration, a scroll view follows its platform: an Apple
/// convention overscrolls a pull past the top, any other clamps it.
pub(crate) fn the_default_scroll_behavior_follows_the_platform_convention() {
    use flui_platform::TargetPlatform;
    use flui_view::environment::PlatformConvention;

    for (platform, overscrolls) in [
        (TargetPlatform::MacOS, true),
        (TargetPlatform::iOS, true),
        (TargetPlatform::Linux, false),
        (TargetPlatform::Unknown, false),
    ] {
        let controller = ScrollController::new();
        let view = PlatformConvention::new(
            platform,
            SingleChildScrollView::new()
                .controller(controller.clone())
                .child(SizedBox::new(300.0, 800.0)),
        );
        let mut t = show(300.0, 300.0, view);
        // A pull down at the top proposes a negative offset.
        let finger = HeldPointer::touch();
        finger.press(&mut t, pt(150.0, 100.0));
        finger.move_to(&mut t, pt(150.0, 150.0));
        assert_eq!(
            controller.pixels() < 0.0,
            overscrolls,
            "{platform:?}: offset {}",
            controller.pixels()
        );
        finger.release(&mut t);
        t.settle();
        t.finish();
    }
}

/// A rebuild under the same behavior keeps the physics it answered; another
/// behavior is asked again.
pub(crate) fn a_scroll_view_asks_its_behavior_again_only_when_it_changes() {
    use flui_platform::input::capabilities::PointerKindSet;
    use flui_widgets::ScrollConfiguration;

    let controller = ScrollController::new();
    let content = |behavior: &Rc<CountingBehavior>| {
        ScrollConfiguration::new(
            Rc::clone(behavior) as Rc<dyn flui_widgets::ScrollBehavior>,
            SingleChildScrollView::new()
                .controller(controller.clone())
                .child(SizedBox::new(300.0, 800.0)),
        )
    };
    let first = CountingBehavior::new(Rc::new(ClampingScrollPhysics::new()), PointerKindSet::all());
    let mut t = show(300.0, 300.0, content(&first));
    assert_eq!(first.asked.get(), 1, "mounting asks once");
    t.replace_root(crate::nested_scroll::framed(300.0, 300.0, content(&first)));
    assert_eq!(first.asked.get(), 1, "the same behavior is not asked again");
    let second =
        CountingBehavior::new(Rc::new(ClampingScrollPhysics::new()), PointerKindSet::all());
    t.replace_root(crate::nested_scroll::framed(300.0, 300.0, content(&second)));
    assert_eq!(second.asked.get(), 1, "another behavior is asked");
    assert_eq!(first.asked.get(), 1);
    t.finish();
}

/// Physics constructors refuse coefficients outside the open unit range.
pub(crate) fn scroll_physics_refuse_coefficients_outside_the_unit_range() {
    use flui_widgets::{ScrollPhysicsError, ScrollPhysicsParameter};

    let spring = BouncingScrollPhysics::new().spring();
    for value in [f64::NAN, -0.1, 0.0, 1.0, 2.0, f64::INFINITY] {
        let refused = |result: Result<(), ScrollPhysicsError>| match result {
            Err(ScrollPhysicsError::OutOfRange {
                parameter,
                value: given,
            }) if given.to_bits() == value.to_bits() => Some(parameter),
            _ => None,
        };
        let drag = Some(ScrollPhysicsParameter::FlingDragCoefficient);
        let resistance = Some(ScrollPhysicsParameter::OverscrollSpringCoefficient);
        assert_eq!(
            refused(ClampingScrollPhysics::try_new(value).map(drop)),
            drag,
            "clamping drag {value}"
        );
        assert_eq!(
            refused(BouncingScrollPhysics::try_new(value, spring, 0.135).map(drop)),
            resistance,
            "bouncing resistance {value}"
        );
        assert_eq!(
            refused(BouncingScrollPhysics::try_new(0.52, spring, value).map(drop)),
            drag,
            "bouncing drag {value}"
        );
    }
    let accepted = ClampingScrollPhysics::try_new(0.2).expect("0.2 is in range");
    assert_eq!(accepted.fling_drag_coefficient(), 0.2);
    let bouncing = BouncingScrollPhysics::try_new(0.3, spring, 0.2).expect("in range");
    assert_eq!(bouncing.overscroll_spring_coefficient(), 0.3);
    assert_eq!(bouncing.fling_drag_coefficient(), 0.2);
}

/// A list's rows wholly past its viewport are off screen, as Flutter marks
/// them `isHidden`, while the window still shows that spot: the list sits in
/// the middle of a larger root. A screen reader, which reads the published
/// tree through AccessKit's filter, reaches the first row past the edge and
/// none beyond it, and moving there scrolls that row into the viewport.
pub(crate) fn a_reader_reaches_the_row_past_a_lists_edge_and_scrolls_it_in() {
    use flui_testing::a11y::{Action, ActionRequest, TreeId};
    use flui_widgets::{Center, ListView, Text};

    fn row(index: usize) -> flui_view::BoxedView {
        SizedBox::new(100.0, 50.0)
            .child(Text::new(format!("row {index}")))
            .boxed()
    }
    let controller = ScrollController::new();
    let list = Center::new().child(SizedBox::new(100.0, 100.0).child(
        ListView::builder(40, 50.0, |i| (i < 40).then(|| row(i))).controller(controller.clone()),
    ));
    let mut laid = lay_out(list, tight(400.0, 400.0));
    laid.enable_semantics();
    laid.tick();

    assert_eq!(
        rows_a_reader_reaches(&laid),
        ["row 0", "row 1", "row 2"],
        "the two rows in view and the first past the edge; the cache's \
         rows beyond it are left out"
    );

    let target = laid
        .a11y_tree()
        .expect("semantics enabled")
        .find_by_label("row 2")
        .expect("the row past the edge is published")
        .id();
    laid.invoke_semantics_action(ActionRequest {
        action: Action::ScrollIntoView,
        target_tree: TreeId::ROOT,
        target_node: target,
        data: None,
    })
    .expect("the row past the edge takes ScrollIntoView");
    for _ in 0..60 {
        laid.pump_for(Duration::from_millis(16));
    }
    assert_eq!(
        controller.pixels(),
        50.0,
        "the row is scrolled just into view"
    );
    assert_eq!(
        rows_a_reader_reaches(&laid),
        ["row 0", "row 1", "row 2", "row 3"],
        "row 0 is now the row past the top edge, row 3 the one past the bottom"
    );
}

/// Content painted where the window shows it stays within a screen reader's
/// reach, wherever its row is laid out. AccessKit drops the whole subtree of
/// a child that lies outside a clipping node, so a list publishes
/// `clips_children` only for a clip its paint applies and only when that
/// leaves out nothing painted inside it.
pub(crate) fn content_painted_in_view_from_a_row_past_the_edge_stays_in_reach() {
    use flui_widgets::{Center, Column, ListView, Text, Transform};

    fn labelled(dy: f64, label: &str) -> flui_view::BoxedView {
        Transform::translate(0.0, dy)
            .child(
                flui_widgets::Semantics::new()
                    .container(true)
                    .label(label)
                    .child(SizedBox::new(100.0, 10.0)),
            )
            .boxed()
    }
    fn text_row(index: usize, extent: f64) -> flui_view::BoxedView {
        SizedBox::new(100.0, extent)
            .child(Text::new(format!("row {index}")))
            .boxed()
    }

    struct Case {
        name: &'static str,
        count: usize,
        extent: f64,
        row: fn(usize) -> flui_view::BoxedView,
        reached: &'static [&'static str],
    }
    let cases = [
        Case {
            // Row 4 lies past the bottom edge; its content is translated
            // back into the viewport.
            name: "content moved into view from a row past the edge",
            count: 40,
            extent: 50.0,
            row: |index| {
                if index != 4 {
                    return text_row(index, 50.0);
                }
                flui_widgets::Semantics::new()
                    .container(true)
                    .label("slot 4")
                    .child(SizedBox::new(100.0, 50.0).child(labelled(-175.0, "row moved")))
                    .boxed()
            },
            reached: &["row moved"],
        },
        Case {
            // The rows fill the viewport exactly, so paint applies no clip
            // and the last row's content is painted below the viewport,
            // inside the window.
            name: "content painted past a list that fits its viewport",
            count: 5,
            extent: 20.0,
            row: |index| {
                if index != 4 {
                    return text_row(index, 20.0);
                }
                SizedBox::new(100.0, 20.0)
                    .child(Column::new(vec![
                        labelled(40.0, "row B"),
                        labelled(60.0, "row C"),
                    ]))
                    .boxed()
            },
            reached: &["row B", "row C"],
        },
    ];

    for case in cases {
        let (count, row) = (case.count, case.row);
        let list = Center::new().child(SizedBox::new(100.0, 100.0).child(ListView::builder(
            count,
            case.extent,
            move |index| (index < count).then(|| row(index)),
        )));
        let mut laid = lay_out(list, tight(400.0, 400.0));
        laid.enable_semantics();
        laid.tick();

        let reached = rows_a_reader_reaches(&laid);
        for label in case.reached {
            assert!(
                reached.iter().any(|reached| reached == label),
                "{}: {label} is painted in the window and reachable: {reached:?}",
                case.name
            );
        }
    }
}

/// The rows of a list a screen reader reaches: what AccessKit's filter keeps
/// of the published tree, by label.
fn rows_a_reader_reaches(laid: &LaidOut) -> Vec<String> {
    use accesskit_consumer::{FilterResult, common_filter};

    let tree = accesskit_consumer::Tree::new(
        laid.a11y_tree().expect("semantics enabled").raw().clone(),
        true,
    );
    let mut names = Vec::new();
    let mut pending = vec![tree.state().root()];
    while let Some(node) = pending.pop() {
        if common_filter(&node) == FilterResult::ExcludeSubtree {
            continue;
        }
        if let Some(label) = node.label().filter(|label| label.starts_with("row ")) {
            names.push(label);
        }
        pending.extend(node.children());
    }
    names.sort();
    names
}

/// `SliverFillViewport`'s fraction reaches the `RenderSliverFillViewport`: in a 100 tall
/// scroll view each page is `fraction · 100` tall and page `i` starts at `i` page
/// extents.
pub(crate) fn sliver_fill_viewport_fraction_reaches_the_render_object() {
    use flui_foundation::geometry::Size;
    use flui_testing::fixture::Constrain;
    use flui_testing::scenario::Tester;
    use flui_widgets::{CustomScrollView, SizedBox, SliverFillViewport};

    /// A case: the fraction, and each page's window `(y, height)`.
    type Case = (f64, [(f64, f64); 2]);
    let rows: [Case; 2] = [
        (0.5, [(0.0, 50.0), (50.0, 50.0)]),
        (0.8, [(0.0, 80.0), (80.0, 80.0)]),
    ];
    let mut failures = Vec::new();
    for (fraction, expected) in rows {
        let mut t = Tester::mount(Constrain::tight(Size::new(100.0, 100.0)).child(
            CustomScrollView::new((SliverFillViewport::new(
                fraction,
                vec![
                    SizedBox::new(10.0, 10.0).boxed(),
                    SizedBox::new(10.0, 10.0).boxed(),
                ],
            ),)),
        ));
        let pages: Vec<(f64, f64)> = crate::common::boxes_under_fixture(&mut t)
            .into_iter()
            .map(|page| {
                let size = page.size.expect("the page is laid out");
                let to_window = page.to_window.expect("the page is laid out");
                (to_window.transform_point(0.0, 0.0).1, size.height)
            })
            .collect();
        if pages != expected {
            failures.push(format!(
                "fraction {fraction}: pages {pages:?}, expected {expected:?}"
            ));
        }
        t.finish();
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A scrolled column paints the rows its viewport shows, not the column (ADR-0490): a scroll
/// frame walks the rows in view of the 200, and the scene with the hidden rows left out is
/// the one a recomputation of the window gives, before the scroll, after it and back. A row
/// that holds a viewport of its own, with a sliver scrolled out of it, is left out the same
/// once it is farther from the view than a viewport's cache extent: the viewport is a repaint
/// boundary (ADR-0441), and a boundary nearer than that keeps its layer (ADR-0490 §6).
pub(crate) fn a_scrolled_column_paints_its_visible_rows_and_matches_its_recomputation() {
    use flui_testing::fixture::Constrain;
    use flui_testing::scenario::Tester;
    use flui_widgets::{ColoredBox, Column, CustomScrollView, SliverToBoxAdapter, Text};

    const ROWS: usize = 200;
    /// The rows a 200 px viewport over 20 px rows shows, one of them in part.
    const IN_VIEW: u64 = 11;
    /// The render objects between the window and the rows.
    const ABOVE_THE_ROWS: u64 = 10;
    /// The rows out of view that a row's repaint boundary keeps in the scene: those within a
    /// viewport's 250 px cache extent above and below it.
    const KEPT_ROWS: u64 = 2 * 13;
    let blue = || ColoredBox::new(flui_painting::styling::Color::rgb(0, 0, 255));
    let text_row = |i: usize| blue().child(Text::new(format!("row {i}"))).boxed();
    let viewport_row = |_: usize| {
        CustomScrollView::new((
            SliverToBoxAdapter::new().child(SizedBox::new(200.0, 100.0).child(blue())),
            SliverToBoxAdapter::new().child(SizedBox::new(200.0, 100.0).child(blue())),
        ))
        .boxed()
    };
    /// A row of the column, by its index.
    type Row<'a> = &'a dyn Fn(usize) -> flui_view::BoxedView;
    // Each case: its name, a row, the render objects one row paints, and the rows out of view
    // it paints.
    let cases: [(&str, Row<'_>, u64, u64); 2] = [
        ("rows of text", &text_row, 4, 0),
        (
            "rows over a viewport with a sliver out of view",
            &viewport_row,
            16,
            KEPT_ROWS,
        ),
    ];
    for (name, row, nodes_a_row, kept_rows) in cases {
        let controller = ScrollController::new();
        let rows: Vec<flui_view::BoxedView> = (0..ROWS)
            .map(|i| SizedBox::new(200.0, 20.0).child(row(i)).boxed())
            .collect();
        let mut t = Tester::mount(
            Constrain::tight(flui_foundation::geometry::Size::new(200.0, 200.0)).child(
                SingleChildScrollView::new()
                    .controller(controller.clone())
                    .child(Column::new(rows)),
            ),
        );
        drop(t.recompute());

        for offset in [1000.0, 1010.0, 0.0] {
            controller.jump_to(offset).expect("no build is running");
            t.pump();
            let painted = t.frame().report().pipeline.nodes_painted;
            assert!(
                painted > 0 && painted <= (IN_VIEW + kept_rows) * nodes_a_row + ABOVE_THE_ROWS,
                "{name}: a scroll to {offset} paints the rows in view of {ROWS} and those it keeps; painted {painted}"
            );
            drop(t.recompute());
        }
        t.finish();
    }
}

/// A view whose child wraps first has nothing to scroll while the child fits, and leaves a drag to
/// what encloses it; narrower than the child's longest word, it scrolls by the drag.
///
/// Red-check: take every drag; pass the choice on to no viewport.
/// ```diff
/// src/scroll/single_child_scroll_view.rs
/// -        .steps_aside_when_it_fits(wraps_first || self.part_of_menu)
/// ```
/// ```diff
/// src/scroll/scrollable.rs
/// -        let position_semantics = position_semantics.silent_while_it_fits(aside);
/// ```
/// ```diff
/// src/scroll/scrollable.rs
/// -        let viewport_semantics = viewport_semantics.silent_while_it_fits(aside);
/// ```
/// ```diff
/// src/scroll/single_child_scroll_view.rs
/// -        let _ = viewport.set_wraps_first(self.wraps_first);
/// ```
pub(crate) fn a_view_whose_child_wraps_first_leaves_a_drag_until_it_is_too_narrow() {
    for (width, scrolled, fits) in [(200.0, 0.0, true), (60.0, 40.0, false)] {
        let controller = ScrollController::new();
        let outer = Rc::new(Cell::new(false));
        let told = Rc::clone(&outer);
        // Two boxes of 100 by 50 a line of 200 holds, and one a line of 60 does not.
        let boxes = Wrap::new((SizedBox::new(100.0, 50.0), SizedBox::new(100.0, 50.0)));
        let view = SingleChildScrollView::new()
            .scroll_direction(Axis::Horizontal)
            .controller(controller.clone())
            .wraps_first(true)
            .child(boxes);
        let swiped = GestureDetector::new()
            .essential_gestures("the swipe a table is mounted in")
            .drag(DragSlot::horizontal().on_update(move |_ctx, _details| told.set(true)))
            .child(view);
        let mut t = show(width, 200.0, swiped);
        assert_eq!(controller.max_scroll_extent(), scrolled, "{width}");
        let nodes = t.snapshot().nodes;
        let published = |native: &str| {
            nodes
                .iter()
                .filter(|node| node.native_role == native)
                .count()
        };
        let (scroll_views, positions) = (published("ScrollView"), published("Slider"));
        assert_eq!(
            [scroll_views, positions],
            [usize::from(!fits); 2],
            "{width}"
        );
        seq::drag_stepped(
            &mut t,
            Device::Touch,
            &[at(55.0, 20.0), at(30.0, 20.0), at(5.0, 20.0)],
            FRAME,
            Duration::ZERO,
            |_| {},
        );
        assert_eq!(outer.get(), fits, "{width}: the drag reached the outer one");
        assert_eq!(controller.pixels() > 0.0, !fits, "{width}: it scrolled");
        t.finish();
    }
}
