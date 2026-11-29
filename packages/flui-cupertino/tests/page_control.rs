//! `CupertinoPageControl`: the iOS dots follow a pager and turn it.

use std::time::Duration;

use flui_cupertino::CupertinoPageControl;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::painting::DrawOp;
use flui_sdk::painting::styling::Color;
use flui_sdk::view::{BoxedView, ViewExt};
use flui_sdk::widgets::{
    Alternative, Center, ColoredBox, Column, Expanded, GestureAlternatives, GestureCommand,
    MenuSpec, PageController, PageIntent, PageView,
};
use flui_testing::frame::DrawList;
use flui_testing::scenario::gesture::{Gesture, Pointer};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};

const SIDE: f64 = 300.0;

/// The square window the control and its pager fill.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(300, 300))
}

/// Each dot drawn: its centre's x, its diameter and its colour.
fn dots(drawn: &DrawList) -> Vec<(f64, f64, Color)> {
    drawn
        .iter()
        .filter_map(|command| match command.op {
            DrawOp::Circle {
                center,
                radius,
                ref paint,
            } => Some((center.x, radius * 2.0, paint.color)),
            _ => None,
        })
        .collect()
}

fn pages(count: u8) -> Vec<BoxedView> {
    (0..count)
        .map(|index| ColoredBox::new(Color::rgb(40 * index, 20, 30)).boxed())
        .collect()
}

#[test]
fn the_control_draws_ios_dots_and_turns_its_pager() {
    let controller = PageController::new();
    let tree = Column::new(vec![
        Expanded::new(PageView::new(pager_alternatives(), pages(4)).controller(controller.clone()))
            .boxed(),
        Center::new()
            .child(CupertinoPageControl::controlled(&controller, 4))
            .boxed(),
    ]);
    let mut t = Tester::mount_unobserved(tree, window());
    t.pump();

    let drawn = dots(&t.frame().draw_list());
    assert_eq!(drawn.len(), 4);
    assert_eq!(drawn[1].0 - drawn[0].0, 16.0, "7 pt dots 9 pt apart");
    assert_eq!(drawn[0].1, 7.0);
    assert_eq!(drawn[0].2, Color::WHITE, "the current page is white");
    assert_eq!(drawn[1].2, Color::WHITE.with_opacity(0.3));

    // The four dots span 4 · 7 + 3 · 9 = 55 pt, centred, in the bottom 16 pt: the tap lands
    // on the control's last end, which no element names.
    let right = f64::midpoint(SIDE, 55.0) - 4.0;
    t.perform(
        &Gesture::new()
            .pointer(
                Pointer::touch(LogicalPoint::new(right, SIDE - 8.0))
                    .down()
                    .up(),
            )
            .build(),
    );
    t.pump_for(Duration::from_millis(16 * 60));
    assert_eq!(
        controller.page(),
        Some(1.0),
        "a tap at the end turns forward"
    );
    assert_eq!(dots(&t.frame().draw_list())[1].2, Color::WHITE);
    t.finish();
}

#[test]
fn colours_can_be_set() {
    let red = Color::rgb(255, 0, 0);
    let mut t = Tester::mount_unobserved(
        Center::new().child(
            CupertinoPageControl::observed(flui_sdk::animation::ConstantAnimation::new(0.0), 3)
                .current_color(red)
                .other_color(Color::BLACK),
        ),
        window(),
    );
    let colours: Vec<Color> = dots(&t.frame().draw_list())
        .into_iter()
        .map(|dot| dot.2)
        .collect();
    assert_eq!(colours, [red, Color::BLACK, Color::BLACK]);
    t.finish();
}

/// A pager's required alternatives to its swipe: previous and next page in a menu.
fn pager_alternatives() -> GestureAlternatives {
    GestureAlternatives::try_new(Alternative::ContextMenu(
        MenuSpec::new(
            GestureCommand::new("Previous page", PageIntent::Previous),
            |_ctx, _request| {},
        )
        .item(GestureCommand::new("Next page", PageIntent::Next)),
    ))
    .expect("two labelled commands")
}
