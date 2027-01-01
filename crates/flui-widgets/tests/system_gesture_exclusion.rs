//! `SystemGestureExclusion`: the device-pixel rectangles a window hands the OS, collected
//! from layout on every composited frame and re-sent only when the projection, the scale
//! or the display changed (ADR-0217 §5).
//!
//! Each scenario reads what the headless window's backend handed the OS.

use flui_foundation::geometry::{DevicePoint, DeviceRect, Matrix4};
use flui_painting::styling::Color;
use flui_platform::input::regions::{DeviceInputRegion, InputRegionKind};
use flui_platform::{DisplayId, DisplayKey, DisplayRegistry};
use flui_testing::log_capture;
use flui_testing::scenario::Tester;
use flui_view::{IntoView, View};
use flui_widgets::ScrollView;
use flui_widgets::{
    ClipRect, ColoredBox, Positioned, SizedBox, Stack, SystemGestureExclusion, Transform,
};

use crate::common::in_window;

fn device(left: i32, top: i32, right: i32, bottom: i32) -> DeviceInputRegion {
    DeviceInputRegion::new(
        InputRegionKind::SystemGestureExclusion,
        DeviceRect::from_min_max(DevicePoint::new(left, top), DevicePoint::new(right, bottom)),
    )
}

/// A 200-px window painted `background`, with `content` positioned at (`left`, `top`).
fn window(background: Color, left: f64, top: f64, content: impl IntoView) -> impl View {
    Stack::new((
        SizedBox::new(200.0, 200.0).child(ColoredBox::new(background)),
        Positioned::new(content).left(left).top(top),
    ))
}

fn excluded(width: f64, height: f64) -> SystemGestureExclusion {
    SystemGestureExclusion::new().child(SizedBox::new(width, height))
}

const GREY: Color = Color::rgb(240, 240, 240);

fn mounted(content: impl IntoView) -> Tester {
    in_window(window(GREY, 10.0, 20.0, content), 200, 200)
}

#[test]
pub(crate) fn input_regions_reach_the_os_only_when_changed() {
    let mut t = mounted(excluded(30.0, 40.0));
    assert_eq!(
        t.platform().input_regions(),
        vec![vec![device(10, 20, 40, 60)]]
    );

    // A composited frame that changes only the paint re-sends nothing.
    t.replace_root(window(
        Color::rgb(1, 2, 3),
        10.0,
        20.0,
        excluded(30.0, 40.0),
    ));
    assert!(
        t.frame().report().pipeline.nodes_painted > 0,
        "the frame was painted"
    );
    assert_eq!(t.platform().input_regions().len(), 1);

    t.replace_root(window(GREY, 50.0, 20.0, excluded(30.0, 40.0)));
    t.replace_root(window(
        GREY,
        50.0,
        20.0,
        excluded(30.0, 40.0).excluding(false),
    ));
    assert_eq!(
        t.platform().input_regions(),
        vec![
            vec![device(10, 20, 40, 60)],
            vec![device(50, 20, 80, 60)],
            vec![],
        ]
    );
    t.finish();
}

#[test]
pub(crate) fn a_transformed_region_reports_its_bounding_box() {
    let mut t =
        mounted(Transform::rotation(std::f64::consts::FRAC_PI_4).child(excluded(20.0, 20.0)));
    // A 20-px square rotated about its centre (20, 30) spans ±10√2 ≈ ±14.14 around it.
    assert_eq!(
        t.platform().input_regions(),
        vec![vec![device(5, 15, 35, 45)]]
    );
}

#[test]
pub(crate) fn a_clipped_region_reports_the_intersection() {
    let clipped = ClipRect::new().child(SizedBox::new(40.0, 40.0).child(Stack::new((
        Positioned::new(excluded(100.0, 100.0)).left(20.0).top(20.0),
    ))));
    let mut t = mounted(clipped);
    assert_eq!(
        t.platform().input_regions(),
        vec![vec![device(30, 40, 50, 60)]]
    );
    t.finish();
}

#[test]
pub(crate) fn a_region_beyond_the_window_is_clamped_to_it() {
    let mut t = in_window(window(GREY, 180.0, -10.0, excluded(50.0, 50.0)), 200, 200);
    assert_eq!(
        t.platform().input_regions(),
        vec![vec![device(180, 0, 200, 40)]]
    );
    t.finish();
}

/// Regions from two branches of a stack come out in paint order, and the plain
/// branches between them, which the walk does not enter, change nothing.
#[test]
pub(crate) fn regions_in_separate_branches_come_out_in_paint_order() {
    let plain = || SizedBox::new(10.0, 10.0).child(ColoredBox::new(GREY));
    // Sized so every branch lies inside it: a stack of positioned children
    // alone is 0×0, and its clip would cut every region away.
    let mut t = mounted(SizedBox::new(170.0, 170.0).child(Stack::new((
        Positioned::new(plain()).left(0.0).top(0.0),
        Positioned::new(excluded(20.0, 20.0)).left(0.0).top(0.0),
        Positioned::new(plain()).left(50.0).top(50.0),
        Positioned::new(excluded(10.0, 30.0)).left(100.0).top(40.0),
        Positioned::new(plain()).left(150.0).top(150.0),
    ))));
    assert_eq!(
        t.platform().input_regions(),
        vec![vec![device(10, 20, 30, 40), device(110, 60, 120, 90)]]
    );
    t.finish();
}

/// A tree whose nodes only paint has no region to hand the OS.
#[test]
pub(crate) fn a_tree_without_a_region_reports_none() {
    let mut t = mounted(SizedBox::new(40.0, 40.0).child(ColoredBox::new(GREY)));
    assert_eq!(
        t.platform().input_regions(),
        Vec::<Vec<DeviceInputRegion>>::new(),
        "an empty set never changed, so nothing reaches the OS"
    );
    t.finish();
}

#[test]
pub(crate) fn a_scale_change_resends_unchanged_logical_regions() {
    let mut t = mounted(excluded(30.0, 40.0));
    t.platform().set_scale_factor(
        flui_foundation::geometry::DevicePixelRatio::try_new(2.0).expect("a ratio in range"),
    );
    t.pump();
    assert_eq!(
        t.platform().input_regions(),
        vec![vec![device(10, 20, 40, 60)], vec![device(20, 40, 80, 120)]]
    );
    t.finish();
}

/// A display id minted for `key`, the way a backend mints one.
fn display(registry: &DisplayRegistry, key: u64) -> DisplayId {
    registry
        .mint(&DisplayKey::Injected(key))
        .expect("display id")
}

#[test]
pub(crate) fn a_display_change_at_equal_scale_resends_regions() {
    let mut t = mounted(excluded(30.0, 40.0));
    let registry = DisplayRegistry::new();
    t.platform().move_to_display(Some(display(&registry, 1)));
    t.platform().move_to_display(Some(display(&registry, 2)));
    // Moving within a display changes nothing for the OS.
    t.platform().move_to_display(Some(display(&registry, 2)));
    let at = vec![device(10, 20, 40, 60)];
    assert_eq!(
        t.platform().input_regions(),
        vec![at.clone(), at.clone(), at]
    );
    t.finish();
}

#[test]
pub(crate) fn a_display_appearing_or_vanishing_resends_regions() {
    let mut t = mounted(excluded(30.0, 40.0));
    t.platform()
        .move_to_display(Some(display(&DisplayRegistry::new(), 1)));
    t.platform().move_to_display(None);
    let at = vec![device(10, 20, 40, 60)];
    assert_eq!(
        t.platform().input_regions(),
        vec![at.clone(), at.clone(), at],
        "None to Some and Some to None are both changes"
    );
    t.finish();
}

#[test]
pub(crate) fn fractional_region_edges_round_outward() {
    let mut t = in_window(window(GREY, 10.1, 0.0, excluded(0.2, 7.0)), 200, 200);
    t.platform().set_scale_factor(
        flui_foundation::geometry::DevicePixelRatio::try_new(1.5).expect("a ratio in range"),
    );
    t.pump();
    // [15.15, 15.45] × [0, 10.5] covers one pixel column, never none.
    assert_eq!(
        t.platform().input_regions().last(),
        Some(&vec![device(15, 0, 16, 11)])
    );
    t.finish();
}

/// A sibling region beside `content` at the origin, so a frame that reports only the
/// sibling was composited and dropped `content`'s region.
fn beside_a_sibling(content: impl IntoView) -> impl View {
    Stack::new((
        SizedBox::new(200.0, 200.0).child(ColoredBox::new(GREY)),
        Positioned::new(excluded(5.0, 5.0)).left(0.0).top(0.0),
        Positioned::new(content).left(100.0).top(100.0),
    ))
}

#[test]
pub(crate) fn a_degenerate_transform_drops_the_region_with_a_diagnostic() {
    let overflowing = Transform::new(Matrix4::scaling(1e200, 1e-200, 1.0))
        .child(Transform::new(Matrix4::scaling(1e200, 1e-200, 1.0)).child(excluded(10.0, 10.0)));
    let (mut t, log) = log_capture::capture(|| in_window(beside_a_sibling(overflowing), 200, 200));
    assert_eq!(t.platform().input_regions(), vec![vec![device(0, 0, 5, 5)]]);
    assert_eq!(
        log.count_containing("input region dropped"),
        1,
        "{}",
        log.render_at_least(tracing::Level::WARN)
    );
}

#[test]
pub(crate) fn a_region_crossing_the_perspective_horizon_is_dropped() {
    // w = 1 - 0.02·x: positive at the region's left edge, -1 at its right edge, while
    // every corner quotient stays finite.
    let mut perspective = Matrix4::IDENTITY;
    perspective[(3, 0)] = -0.02;
    let (mut t, log) = log_capture::capture(|| {
        in_window(
            beside_a_sibling(Transform::new(perspective).child(excluded(100.0, 10.0))),
            200,
            200,
        )
    });
    assert_eq!(t.platform().input_regions(), vec![vec![device(0, 0, 5, 5)]]);
    assert_eq!(
        log.count_containing("perspective horizon"),
        1,
        "{}",
        log.render_at_least(tracing::Level::WARN)
    );
}

#[test]
pub(crate) fn a_region_in_a_scrolled_list_item_reports_the_scrolled_rect() {
    use flui_view::ViewExt;
    use flui_widgets::ListView;
    let list = ListView::builder(20, 50.0, |index| {
        (index < 20).then(|| {
            if index == 3 {
                SystemGestureExclusion::new()
                    .child(SizedBox::new(200.0, 50.0))
                    .boxed()
            } else {
                SizedBox::new(200.0, 50.0).boxed()
            }
        })
    })
    .controller(flui_widgets::ScrollController::with_initial_scroll_offset(
        120.0,
    ));
    let mut t = in_window(list, 200, 200);
    // Item 3 starts at 150 in the list; scrolled by 120 it sits at 30.
    assert_eq!(
        t.platform().input_regions(),
        vec![vec![device(0, 30, 200, 80)]]
    );
    t.finish();
}
