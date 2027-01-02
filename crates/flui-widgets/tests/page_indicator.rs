//! `PageIndicator`: the dots drawn at a fractional position, the window over many pages, the
//! announced page, the controlled indicator's taps and steps, the observed one's lack of
//! both, right-to-left order, and reduced motion.

use std::num::NonZeroUsize;
use std::time::Duration;

use flui_animation::{ConstantAnimation, MotionOverride};
use flui_foundation::TextDirection;
use flui_painting::styling::Color;
use flui_painting::{DrawOp, paint::PaintStyle};
use flui_protocol::geometry::LogicalPoint;
use flui_testing::a11y::{Action, ActionRequest, NodeId, TreeId};
use flui_testing::scenario::Tester;
use flui_testing::scenario::gesture::tap_at;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    ActionOutcome, ColoredBox, Column, Directionality, Expanded, PageController, PageIndicator,
    PageIndicatorStyle, PageIndicatorStyleError, PageView, SizedBox,
};

use crate::common::{in_window, pager_alternatives};

const SIDE: f64 = 300.0;
const ACTIVE: Color = Color::rgb(0x1d, 0x1b, 0x20);

/// One drawn dot: its centre's x, its radius and its colour.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Dot {
    x: f64,
    radius: f64,
    color: Color,
}

fn dots(t: &mut Tester) -> Vec<Dot> {
    t.frame()
        .draw_list()
        .iter()
        .filter_map(|command| match &command.op {
            DrawOp::Circle {
                center,
                radius,
                paint,
            } => {
                assert_eq!(paint.style, PaintStyle::Fill);
                let (x, _) = command.transform.transform_point(center.x, center.y);
                Some(Dot {
                    x,
                    radius: *radius,
                    color: paint.color,
                })
            }
            _ => None,
        })
        .collect()
}

fn mount(view: impl IntoView) -> Tester {
    in_window(view, 300, 300)
}

fn settle(t: &mut Tester) {
    for _ in 0..60 {
        t.pump_for(Duration::from_millis(16));
    }
}

fn observed(position: f64, count: usize) -> BoxedView {
    flui_widgets::Center::new()
        .child(PageIndicator::observed(
            ConstantAnimation::new(position),
            count,
        ))
        .boxed()
}

/// The indicator's announced value, if it announces one.
fn announced(t: &mut Tester) -> Option<String> {
    t.platform().accessibility_tree().nodes().find_map(|node| {
        node.value()
            .filter(|value| value.starts_with("Page"))
            .map(str::to_owned)
    })
}

fn indicator_node(t: &mut Tester) -> NodeId {
    t.platform()
        .accessibility_tree()
        .nodes()
        .find(|node| node.value().is_some_and(|value| value.starts_with("Page")))
        .expect("the indicator's node")
        .id()
}

fn supports(t: &mut Tester, action: Action) -> bool {
    t.platform()
        .accessibility_tree()
        .nodes()
        .find(|node| node.value().is_some_and(|value| value.starts_with("Page")))
        .expect("the indicator's node")
        .supports_action(action)
}

fn act(t: &mut Tester, action: Action) {
    let node = indicator_node(t);
    t.platform()
        .accessibility_action(ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: node,
            data: None,
        })
        .expect("the request resolves");
    settle(t);
}

fn pages(count: u8) -> Vec<BoxedView> {
    (0..count)
        .map(|index| ColoredBox::new(Color::rgb(40 * index, 20, 30)).boxed())
        .collect()
}

/// A pager over `count` pages with a controlled indicator under it, the dots centred in the
/// bottom 16 px.
fn pager(controller: &PageController, count: u8) -> Column {
    Column::new(vec![
        Expanded::new(
            PageView::new(pager_alternatives(), pages(count)).controller(controller.clone()),
        )
        .boxed(),
        PageIndicator::controlled(controller, usize::from(count)).boxed(),
    ])
}

/// The y of the dots under a pager: the middle of the bottom 16 px.
const ROW: f64 = SIDE - 8.0;

fn tap(t: &mut Tester, x: f64) {
    t.perform(&tap_at(LogicalPoint::new(x, ROW)));
    settle(t);
}

#[test]
fn between_two_pages_both_dots_are_half_lit() {
    let mut t = mount(observed(1.5, 5));
    let drawn = dots(&mut t);
    let xs: Vec<f64> = drawn.iter().map(|dot| dot.x - drawn[0].x).collect();
    assert_eq!(
        xs,
        [0.0, 16.0, 32.0, 48.0, 64.0],
        "five 8 px dots 8 px apart"
    );
    let inactive = ACTIVE.with_opacity(0.3);
    let half = Color::lerp(inactive, ACTIVE, 0.5);
    assert_eq!(drawn[1].color, half);
    assert_eq!(drawn[2].color, half);
    for index in [0, 3, 4] {
        assert_eq!(drawn[index].color, inactive, "dot {index}");
    }
    t.finish();
}

#[test]
fn the_announced_page_is_the_nearest_and_a_tie_reads_as_the_later_one() {
    for (position, expected) in [
        (1.5, "Page 3 of 5"),
        (1.49, "Page 2 of 5"),
        (0.0, "Page 1 of 5"),
        (9.0, "Page 5 of 5"),
        (-3.0, "Page 1 of 5"),
    ] {
        let mut t = mount(observed(position, 5));
        assert_eq!(
            announced(&mut t).as_deref(),
            Some(expected),
            "at {position}"
        );
        t.finish();
    }
}

#[test]
fn a_position_past_the_end_lights_the_last_dot() {
    let mut t = mount(observed(9.0, 5));
    let drawn = dots(&mut t);
    assert_eq!(drawn.len(), 5);
    assert_eq!(drawn[4].color, ACTIVE, "the fifth dot");
    t.finish();
}

#[test]
fn a_position_that_is_not_finite_keeps_the_last_finite_one() {
    let mut t = mount(observed(f64::NAN, 5));
    assert_eq!(
        announced(&mut t).as_deref(),
        Some("Page 1 of 5"),
        "page 0 before any finite position"
    );
    t.replace_root(observed(2.0, 5));
    assert_eq!(announced(&mut t).as_deref(), Some("Page 3 of 5"));
    for position in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        t.replace_root(observed(position, 5));
        assert_eq!(
            announced(&mut t).as_deref(),
            Some("Page 3 of 5"),
            "{position} keeps page 2"
        );
        assert_eq!(dots(&mut t)[2].color, ACTIVE, "{position} draws page 2");
    }
    t.finish();
}

#[test]
fn one_page_or_none_hides_the_indicator() {
    for count in [0, 1] {
        let mut t = mount(observed(0.0, count));
        assert_eq!(dots(&mut t), [], "{count} pages draw nothing");
        assert_eq!(announced(&mut t), None, "{count} pages announce nothing");
        t.finish();
    }
    let controller = PageController::new();
    let mut t = mount(flui_widgets::Center::new().child(PageIndicator::controlled(&controller, 0)));
    assert_eq!(announced(&mut t), None, "an empty pager offers no actions");
    t.finish();
}

#[test]
fn many_pages_show_a_window_whose_edges_shrink() {
    let mut t = mount(observed(0.0, 20));
    let drawn = dots(&mut t);
    assert_eq!(drawn.len(), 5, "a window of five");
    let radii: Vec<f64> = drawn.iter().map(|dot| dot.radius).collect();
    assert_eq!(radii, [4.0, 4.0, 4.0, 4.0, 2.0], "pages lie past the end");
    assert_eq!(announced(&mut t).as_deref(), Some("Page 1 of 20"));

    t.finish();
    let mut t = mount(observed(10.0, 20));
    let drawn = dots(&mut t);
    let radii: Vec<f64> = drawn.iter().map(|dot| dot.radius).collect();
    assert_eq!(radii, [2.0, 4.0, 4.0, 4.0, 2.0], "pages lie both ways");
    assert_eq!(drawn[2].color, ACTIVE, "the current page is centred");
    assert_eq!(announced(&mut t).as_deref(), Some("Page 11 of 20"));
    t.finish();
}

#[test]
fn the_observed_indicator_offers_no_actions_and_takes_no_tap() {
    let mut t = mount(observed(2.0, 5));
    assert!(!supports(&mut t, Action::Increment));
    assert!(!supports(&mut t, Action::Decrement));
    assert!(!supports(&mut t, Action::Click));
    t.finish();
}

#[test]
fn the_controlled_indicator_turns_pages_by_tap_and_step_within_the_ends() {
    let controller = PageController::new();
    let mut t = mount(pager(&controller, 3));
    assert_eq!(announced(&mut t).as_deref(), Some("Page 1 of 3"));
    assert!(supports(&mut t, Action::Increment));
    assert!(
        !supports(&mut t, Action::Decrement),
        "nothing before the first page"
    );

    let left = (SIDE - 40.0) / 2.0;
    tap(&mut t, left + 36.0);
    assert_eq!(
        controller.page(),
        Some(1.0),
        "a tap at the end turns forward"
    );
    assert_eq!(announced(&mut t).as_deref(), Some("Page 2 of 3"));

    act(&mut t, Action::Increment);
    assert_eq!(controller.page(), Some(2.0));
    assert!(
        !supports(&mut t, Action::Increment),
        "nothing after the last page"
    );
    assert!(supports(&mut t, Action::Decrement));
    tap(&mut t, left + 36.0);
    assert_eq!(controller.page(), Some(2.0), "no page past the last");

    tap(&mut t, left + 4.0);
    assert_eq!(
        controller.page(),
        Some(1.0),
        "a tap at the start turns back"
    );
    act(&mut t, Action::Decrement);
    assert_eq!(controller.page(), Some(0.0));
    t.finish();
}

/// A step asked for while a turn is under way goes on from the page the turn goes to, and past the
/// last such page it is not performed.
#[test]
fn a_step_during_a_turn_goes_on_from_where_the_turn_goes() {
    let controller = PageController::new();
    let mut t = mount(pager(&controller, 4));
    let node = indicator_node(&mut t);
    let step = |t: &mut Tester, action| {
        t.platform()
            .accessibility_action(ActionRequest {
                action,
                target_tree: TreeId::ROOT,
                target_node: node,
                data: None,
            })
            .expect("the request resolves")
    };
    let steps = std::array::from_fn(|_| step(&mut t, Action::Increment));
    settle(&mut t);
    assert_eq!(controller.page(), Some(3.0), "three pages to go on by");
    assert_eq!(
        steps,
        [
            ActionOutcome::Performed,
            ActionOutcome::Performed,
            ActionOutcome::Performed,
            ActionOutcome::NotPerformed,
        ]
    );

    step(&mut t, Action::Decrement);
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(48));
    let midway = controller.page().expect("laid out");
    assert!(
        midway > 2.5 && midway < 3.0,
        "premise: the turn is under way"
    );
    step(&mut t, Action::Decrement);
    settle(&mut t);
    assert_eq!(
        controller.page(),
        Some(1.0),
        "a step during the turn before"
    );
    t.finish();
}
#[test]
fn before_the_first_layout_the_indicator_shows_and_turns_from_the_initial_page() {
    let controller = PageController::with_params(3, flui_widgets::ViewportFraction::FULL);
    let mut t = mount(flui_widgets::Center::new().child(PageIndicator::controlled(&controller, 5)));
    assert_eq!(controller.page(), None, "no pager has been laid out");
    assert_eq!(announced(&mut t).as_deref(), Some("Page 4 of 5"));
    assert_eq!(dots(&mut t)[3].color, ACTIVE);
    assert!(supports(&mut t, Action::Decrement));
    act(&mut t, Action::Increment);
    t.replace_root(pager(&controller, 5));
    settle(&mut t);
    assert_eq!(
        controller.page(),
        Some(4.0),
        "the pager opens on the turned page"
    );
    t.finish();
}

#[test]
fn right_to_left_the_first_dot_is_on_the_right_and_the_left_turns_forward() {
    let controller = PageController::new();
    let mut t = mount(Directionality::new(
        TextDirection::Rtl,
        pager(&controller, 3),
    ));
    let left = (SIDE - 40.0) / 2.0;
    let drawn = dots(&mut t);
    assert_eq!(drawn[0].x - drawn[2].x, 32.0, "page 0 on the right");
    assert_eq!(drawn[0].color, ACTIVE);
    tap(&mut t, left + 4.0);
    assert_eq!(controller.page(), Some(1.0), "the left is the reading end");
    act(&mut t, Action::Increment);
    assert_eq!(
        controller.page(),
        Some(2.0),
        "increase turns forward in reading order"
    );
    t.finish();
}

#[test]
fn reduced_motion_turns_the_page_at_once() {
    let controller = PageController::new();
    let mut t = mount(pager(&controller, 3));
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    let left = (SIDE - 40.0) / 2.0;
    t.perform(&tap_at(LogicalPoint::new(left + 36.0, ROW)));
    t.pump_for(Duration::from_millis(16));
    t.pump_for(Duration::from_millis(16));
    assert_eq!(controller.page(), Some(1.0), "no turning animation");
    assert_eq!(dots(&mut t)[1].color, ACTIVE, "the dots jump with it");
    t.finish();
}

#[test]
fn a_style_refuses_sizes_that_cannot_be_drawn() {
    let five = NonZeroUsize::new(5).expect("five");
    for (dot, gap, expected) in [
        (0.0, 8.0, PageIndicatorStyleError::Dot(0.0)),
        (-1.0, 8.0, PageIndicatorStyleError::Dot(-1.0)),
        (
            f64::INFINITY,
            8.0,
            PageIndicatorStyleError::Dot(f64::INFINITY),
        ),
        (8.0, -1.0, PageIndicatorStyleError::Gap(-1.0)),
        (
            8.0,
            f64::INFINITY,
            PageIndicatorStyleError::Gap(f64::INFINITY),
        ),
        (f64::MAX, f64::MAX, PageIndicatorStyleError::Overflow),
    ] {
        assert_eq!(
            PageIndicatorStyle::try_new(dot, gap, five),
            Err(expected),
            "{dot} {gap}"
        );
    }
    assert!(
        PageIndicatorStyle::try_new(f64::MAX / 16.0, 0.0, five).is_ok(),
        "extreme but finite sizes are drawn"
    );
    assert_eq!(
        PageIndicatorStyle::try_new(8.0, 8.0, NonZeroUsize::MIN),
        Err(PageIndicatorStyleError::Window(1)),
        "one dot cannot tell one page from the next"
    );
}

#[test]
fn a_box_wider_than_the_dots_keeps_them_and_their_taps_on_the_strip() {
    let controller = PageController::new();
    let mut t = mount(Directionality::new(
        TextDirection::Rtl,
        Column::new(vec![
            Expanded::new(
                PageView::new(pager_alternatives(), pages(3)).controller(controller.clone()),
            )
            .boxed(),
            SizedBox::width(SIDE)
                .child(PageIndicator::controlled(&controller, 3))
                .boxed(),
        ]),
    ));
    let xs: Vec<f64> = dots(&mut t).iter().map(|dot| dot.x).collect();
    assert_eq!(xs, [36.0, 20.0, 4.0], "the 40 px strip at the box's start");
    tap(&mut t, 4.0);
    assert_eq!(
        controller.page(),
        Some(1.0),
        "the leftmost dot is the reading end"
    );
    t.finish();
}

#[test]
fn dots_sliding_through_the_window_are_clipped_to_the_strip() {
    let mut t = mount(observed(2.5, 20));
    let drawn = dots(&mut t);
    assert_eq!(
        drawn.len(),
        6,
        "one dot leaving and one entering: {drawn:?}"
    );
    let clips: Vec<_> = t
        .frame()
        .draw_list()
        .into_iter()
        .filter_map(|command| match command.op {
            DrawOp::ClipRect { rect, .. } => Some((rect.width(), rect.height())),
            _ => None,
        })
        .collect();
    assert_eq!(
        clips,
        [(72.0, 16.0)],
        "the five-dot strip, half a gap above and below"
    );
    t.finish();
}
