//! A `RefreshIndicator` under `CupertinoApp` shows Flutter's
//! `CupertinoSliverRefreshControl` indicator
//! (`flutter/flutter@3.50.2 packages/flutter/lib/src/cupertino/refresh.dart:378-437`):
//! the ticks the pull has revealed, then the spinning indicator, both at
//! radius 14.

use std::time::Duration;

use flui_cupertino::CupertinoApp;
use flui_objects::{RenderCustomPaint, RenderOpacity};
use flui_painting::DrawCommandBuf;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::animation::{Curve, curves};
use flui_sdk::geometry::Size;
use flui_sdk::painting::DrawOp;
use flui_sdk::rendering::layout::Mounted;
use flui_sdk::widgets::{
    Alternative, ControlSpec, GestureAlternatives, RefreshController, RefreshIndicator,
    RefreshIntent, ScrollController, ScrollView, SingleChildScrollView, SizedBox,
};
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};

use crate::activity_indicator::tick_alphas as shown_ticks;

/// The pull, in logical pixels, that arms a refresh.
const TRIGGER: f64 = 80.0;

/// The alpha of every tick the window presented last, in paint order.
fn tick_alphas(t: &mut Tester) -> Vec<u8> {
    t.frame()
        .draw_list()
        .into_iter()
        .filter_map(|command: DrawCommandBuf| match &command.op {
            DrawOp::RRect { paint, .. } => Some(paint.color.to_rgba8()[3]),
            _ => None,
        })
        .collect()
}

/// The size of each activity indicator the frame laid out.
fn indicator_sizes(t: &mut Tester) -> Vec<Option<Size>> {
    t.frame()
        .render_all::<Mounted<RenderCustomPaint>>()
        .into_iter()
        .map(|geometry| geometry.size)
        .collect()
}

/// While pulling, the indicator shows the share of its eight ticks the pull
/// has reached, each at alpha 147; once the refresh runs, all eight spin.
/// Without the app's style the band shows the themeless `ActivityIndicator`.
#[test]
fn a_cupertino_app_refresh_shows_the_activity_indicator() {
    let refresh = RefreshController::new();
    let alternatives = GestureAlternatives::try_new(Alternative::VisibleControl(ControlSpec::new(
        RefreshIntent::command("Refresh"),
        SizedBox::new(24.0, 24.0),
    )))
    .expect("one labelled command");
    let mut t = Tester::mount_in(
        CupertinoApp::new(
            RefreshIndicator::new(
                alternatives,
                SingleChildScrollView::new()
                    .controller(ScrollController::new())
                    .child(SizedBox::new(300.0, 5000.0)),
            )
            .controller(refresh.clone())
            .on_refresh(|_ctx| std::future::pending::<()>()),
        ),
        TestWindow::new(WindowSpec::new(300, 300)),
    );
    t.pump();
    assert!(tick_alphas(&mut t).is_empty(), "nothing while idle");

    let finger = HeldPointer::touch();
    finger.play(
        &mut t,
        finger
            .path(LogicalPoint::new(150.0, 40.0))
            .down()
            .move_to(LogicalPoint::new(150.0, 60.0), Duration::ZERO),
    );
    t.pump();
    let early = refresh.pull_distance_px() / TRIGGER;
    assert!(early > 0.0 && early < 0.35, "an early pull: {early}");
    let opacity = t
        .frame()
        .read::<Mounted<RenderOpacity>, f64>(&find::root(), |node| node.configuration().opacity())
        .expect("one indicator fading in");
    assert!(
        (opacity - curves::EASE_IN_OUT.transform(early / 0.35)).abs() < 1e-9,
        "the indicator fades in over the first 35 % of the pull: {opacity} at {early}"
    );

    finger.move_to(&mut t, LogicalPoint::new(150.0, 100.0));
    t.pump();
    let pull = refresh.pull_distance_px();
    assert!(pull > 0.0 && pull < TRIGGER, "a partial pull: {pull}");
    let revealed = (pull / TRIGGER * 8.0).ceil();
    assert_eq!(
        tick_alphas(&mut t),
        vec![147; revealed as usize],
        "the pull reveals {revealed} of eight ticks at {pull} px"
    );
    assert_eq!(
        indicator_sizes(&mut t),
        vec![Some(Size::new(28.0, 28.0))],
        "one indicator of radius 14"
    );

    finger.play(&mut t, finger.path(LogicalPoint::new(150.0, 200.0)).up());
    t.pump();
    assert!(refresh.is_refreshing());
    t.pump();
    let at_rest = shown_ticks(&mut t);
    let mut spinning = at_rest.clone();
    spinning.sort_unstable();
    assert_eq!(
        spinning,
        [47, 47, 47, 47, 72, 97, 122, 147],
        "eight ticks at Flutter's alphas"
    );
    assert_eq!(indicator_sizes(&mut t), vec![Some(Size::new(28.0, 28.0))]);
    t.pump_for(Duration::from_millis(150));
    assert_ne!(
        shown_ticks(&mut t),
        at_rest,
        "the brightest tick moves on an eighth of a second later: it spins"
    );
    t.finish_unchecked("the refresh never completes, so its indicator runs while mounted");
}
