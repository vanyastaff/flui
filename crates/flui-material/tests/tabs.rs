//! `Tab`/`TabBar`/`DefaultTabController` mounted in a window, as end-to-end
//! mount proof: a real tap reaches the controller through
//! [`flui_material::InkWell`]'s dispatch, the indicator is painted where the
//! controller's position says (animated, elastic, and mirrored under RTL), a
//! zero-tab bar mounts the documented 48px empty box, and a
//! `DefaultTabController` ancestor is reachable by a descendant `TabBar`.
//!
//! A tab is found by its label. Input reaches the window at its frames, so a
//! run a tap starts is anchored on the frame that delivers the release, and a
//! run started from outside on the next frame (`Tester::pump`). The one test
//! that moves accessibility focus stays on the widget harness, its doc naming
//! the read the tester lacks.

use flui_sdk::view::LifecycleContext;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use flui_material::{
    DefaultTabController, Tab, TabBar, TabController, TabIndicatorAnimation, Theme, ThemeData,
};
use flui_objects::{RenderConstrainedBox, RenderInteractive, RenderParagraph};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_sdk::animation::{MotionOverride, MotionSpec, SharedCurve, Vsync, curves};
use flui_sdk::foundation::RenderId;
use flui_sdk::foundation::TextDirection;
use flui_sdk::foundation::{Listenable as _, Subscription};
use flui_sdk::painting::DrawOp;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::view::BoxedView;
use flui_sdk::view::environment::VsyncScope;
use flui_sdk::view::prelude::{IntoView, ViewExt as _};
use flui_sdk::widgets::{Column, Directionality, SizedBox, Text};
use flui_testing::fixture::Constrain;
use flui_testing::frame::RenderGeometry;
use flui_testing::scenario::gesture::tap_at;
use flui_testing::scenario::{Headless, Target, TestWindow, Tester, WindowSpec, find};

fn two_tabs() -> Vec<Tab> {
    vec![Tab::text("One"), Tab::text("Two")]
}

/// A position observer that panics once, on its first notification.
fn panics_once() -> impl Fn() + 'static {
    let fired = Cell::new(false);
    move || assert!(fired.replace(true), "position observer failure")
}

/// A position observer panicking while a tab change moves the position does
/// not keep the committed index from its listeners: they hear it, and the
/// observer's panic still reaches the caller.
pub fn a_panicking_position_observer_does_not_hide_the_index_change() {
    let controller = TabController::new(3, 0);
    let heard = Rc::new(Cell::new(0));
    let counter = Rc::clone(&heard);
    let _index = controller.listen(move || counter.set(counter.get() + 1));
    let _observer = controller.position().listen(Rc::new(panics_once()));

    let outcome = catch_unwind(AssertUnwindSafe(|| controller.animate_to(1)));

    assert!(outcome.is_err(), "the observer's panic reaches the caller");
    assert_eq!(controller.index(), 1);
    assert_eq!(
        heard.get(),
        1,
        "the index listeners heard the committed index"
    );
    assert_eq!(controller.position().value(), 1.0);
}

/// An observer that re-enters the controller while another observer of the
/// same notification panics: the nested change is applied before the panic
/// leaves, so it cannot overwrite the next change.
pub fn a_nested_change_beside_a_panicking_observer_does_not_outlive_it() {
    let controller = TabController::new(4, 0);
    let reentered = Rc::new(Cell::new(false));
    let nested = {
        let controller = controller.clone();
        let reentered = Rc::clone(&reentered);
        move || {
            if !reentered.replace(true) {
                controller.set_index(2).expect("no build is running");
            }
        }
    };
    let _nested = controller.position().listen(Rc::new(nested));
    let _failing = controller.position().listen(Rc::new(panics_once()));

    let outcome = catch_unwind(AssertUnwindSafe(|| controller.animate_to(1)));
    assert!(outcome.is_err(), "the observer's panic reaches the caller");
    assert_eq!(controller.index(), 2, "the nested change committed last");
    assert_eq!(
        controller.position().value(),
        2.0,
        "and the position followed it"
    );

    controller.set_index(3).expect("no build is running");
    assert_eq!(controller.index(), 3);
    assert_eq!(
        controller.position().value(),
        3.0,
        "the next change is not overwritten by the earlier nested one"
    );
}

/// Tight width, loose (`0..height`) height — a `TabBar`'s own requested
/// height must win over a merely-permissive parent, the same reasoning
/// `tests/navigation_bar.rs`'s `bar_constraints` and `tests/divider.rs`'s
/// module doc give for why a fully-tight root would test the wrong height.
fn bar_constraints(width: f64, max_height: f64) -> BoxConstraints {
    BoxConstraints::new(width, width, 0.0, max_height)
}

fn themed(theme: ThemeData, child: impl IntoView) -> Theme {
    Theme::new(theme, child)
}

/// `view` in a `width` by `height` window.
fn mount_in(view: impl IntoView, width: u32, height: u32) -> Tester {
    Tester::mount_in(view, TestWindow::new(WindowSpec::new(width, height)))
}

/// The bar laid out under [`bar_constraints`] of `width` and `max_height`, in a window of
/// that size.
fn mount_loose(bar: impl IntoView, width: u32, max_height: u32) -> Tester {
    mount_in(
        Constrain::new(bar_constraints(f64::from(width), f64::from(max_height))).child(bar),
        width,
        max_height,
    )
}

/// The height of the bar laid out under `constraints`: the size of the fixture's box that lays
/// it out, the one render object holding exactly those constraints.
fn mounted_height(t: &mut Tester, constraints: BoxConstraints) -> f64 {
    let boxes: Vec<f64> = t
        .frame()
        .read_all::<Mounted<RenderConstrainedBox>, BoxConstraints>(|node| {
            node.configuration().additional_constraints()
        })
        .into_iter()
        .filter(|(_, held)| *held == constraints)
        .map(|(laid_out, _)| laid_out.size.expect("a laid-out box").height)
        .collect();
    let [height] = boxes.as_slice() else {
        panic!("one box lays the bar out, found {boxes:?}");
    };
    *height
}

/// Every painted indicator rect in the last frame, as `(left, top, right,
/// bottom)` in window coordinates: the 2 px rects in the theme's indicator
/// color.
fn painted_indicators(t: &mut Tester) -> Vec<(f64, f64, f64, f64)> {
    let primary = ThemeData::light().color_scheme.primary;
    t.frame()
        .draw_list()
        .into_iter()
        .filter_map(|command| match command.op {
            DrawOp::Rect { rect, paint }
                if paint.color == primary && (rect.height() - 2.0).abs() < 1e-9 =>
            {
                let (left, top) = command.transform.transform_point(rect.left(), rect.top());
                let (right, bottom) = command
                    .transform
                    .transform_point(rect.right(), rect.bottom());
                Some((left, top, right, bottom))
            }
            _ => None,
        })
        .collect()
}

/// The one painted indicator's `(left, right)` edges in window coordinates.
pub(crate) fn painted_indicator(t: &mut Tester) -> (f64, f64) {
    let rects = painted_indicators(t);
    assert_eq!(
        rects.len(),
        1,
        "exactly one indicator is painted: {rects:?}"
    );
    (rects[0].0, rects[0].2)
}

/// A real tap on the second (of two, equal-width) tabs reaches the controller
/// through [`flui_material::InkWell`]'s dispatch.
pub fn tap_sets_the_controller_index_through_real_pointer_dispatch() {
    let controller = TabController::new(2, 0);
    let mut t = mount_in(
        themed(
            ThemeData::light(),
            TabBar::secondary(two_tabs()).controller(controller.clone()),
        ),
        200,
        48,
    );

    t.tap(&find::text("Two"));

    assert_eq!(
        controller.index(),
        1,
        "a tap in the second tab's cell must select index 1"
    );
    t.finish();
}

/// Panics when dropped outside an unwind, so a test can see whether its
/// owner's destruction runs under containment.
struct PanicsOnDrop;

impl Drop for PanicsOnDrop {
    fn drop(&mut self) {
        assert!(std::thread::panicking(), "capture destroyed");
    }
}

/// An index listener that unregisters itself and then panics hands the last
/// owner of its captures to the delivery's snapshot; that owner's destruction
/// panicking must neither lose the listener's own failure nor skip the
/// listeners after it.
pub fn a_listener_that_removes_itself_and_panics_does_not_skip_the_rest() {
    let controller = TabController::new(3, 0);
    let own = Rc::new(RefCell::new(None::<flui_sdk::foundation::Subscription>));
    let capture = PanicsOnDrop;
    let listening = controller.listen({
        let own = Rc::clone(&own);
        move || {
            let _ = &capture;
            // The withdrawal goes through the subscription's own drop; the
            // panic after it still reaches the caller.
            drop(own.borrow_mut().take());
            panic!("listener failure");
        }
    });
    *own.borrow_mut() = Some(listening);
    let heard = Rc::new(Cell::new(0));
    let counter = Rc::clone(&heard);
    let _later = controller.listen(move || counter.set(counter.get() + 1));

    let outcome = catch_unwind(AssertUnwindSafe(|| controller.set_index(1)));

    let payload = outcome.expect_err("the listener's panic reaches the caller");
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some("listener failure"),
        "the first failure stays authoritative"
    );
    assert_eq!(heard.get(), 1, "the later listener still heard the change");
}

/// A custom curve whose end slope is not finite is refused by the motion
/// core; the committed index must still be followed by the position.
#[derive(Debug)]
pub(crate) struct VerticalStart;

impl flui_sdk::animation::Curve for VerticalStart {
    fn transform(&self, t: f64) -> f64 {
        t
    }

    fn slope(&self, _t: f64) -> f64 {
        f64::INFINITY
    }
}

pub fn a_refused_motion_still_lands_on_the_committed_index() {
    let controller = TabController::new(4, 0).with_motion(MotionSpec::Curve {
        duration: Duration::from_millis(300),
        curve: SharedCurve::new(VerticalStart),
    });
    let mut t = mount_bar(
        &controller,
        TabIndicatorAnimation::Linear,
        TextDirection::Ltr,
    );

    controller.animate_to(2).expect("no build is running");
    t.pump();

    assert_eq!(controller.index(), 2);
    assert_eq!(controller.position().value(), 2.0, "the position follows");
    assert_eq!(
        painted_indicator(&mut t),
        (2.0 * TAB_WIDTH, 3.0 * TAB_WIDTH)
    );
    t.finish();
}

/// `on_tap` still runs when the position observer that the tap's tab change
/// notifies panics. The panic unwinds through the tap that delivered it, which
/// poisons the tester: its end runs no checks, and says so.
pub fn on_tap_runs_beside_a_panicking_position_observer() {
    let controller = TabController::new(2, 0);
    let _observer = controller.position().listen(Rc::new(panics_once()));
    let tapped = Rc::new(Cell::new(None));
    let record = Rc::clone(&tapped);
    let mut t = mount_in(
        themed(
            ThemeData::light(),
            TabBar::secondary(two_tabs())
                .controller(controller.clone())
                .on_tap(move |_ctx, index| record.set(Some(index))),
        ),
        200,
        48,
    );

    let unwound = catch_unwind(AssertUnwindSafe(|| t.tap(&find::text("Two"))));

    assert!(unwound.is_err(), "the observer's panic reaches the tap");
    assert_eq!(controller.index(), 1);
    assert_eq!(tapped.get(), Some(1), "the callback ran after the failure");
    let report = t
        .try_finish()
        .expect_err("a tap unwound, so the end runs no checks");
    assert!(
        report.unpassed.is_empty()
            && report
                .skipped
                .as_deref()
                .is_some_and(|why| why.contains("poisoned")),
        "the end skips its checks for the unwound tap alone:\n{report}"
    );
}

/// Two bars on one controller under different clocks: the position follows
/// the newest, and when that bar unmounts it follows the one that is left.
/// The first bar runs on the window's frame clock; the second under a clock
/// of its own that nothing ticks.
pub fn the_position_follows_the_surviving_bars_clock() {
    let other_clock = Vsync::new();
    let controller = linear_controller();
    let bar = || {
        themed(
            ThemeData::light(),
            TabBar::secondary(four_tabs()).controller(controller.clone()),
        )
    };
    let tree = |both: bool| {
        let mut bars = vec![bar().boxed()];
        if both {
            bars.push(VsyncScope::new(other_clock.clone(), bar()).boxed());
        }
        Column::new(bars)
    };
    let mut t = mount_in(tree(true), 400, 100);

    t.replace_root(tree(false));
    controller.animate_to(1).expect("no build is running");
    t.pump();
    t.pump_for(Duration::from_millis(150));

    let position = controller.position().value();
    assert!(
        position > 0.25 && position < 0.75,
        "the remaining bar's clock drives the position, got {position}"
    );
    t.finish();
}

/// When the only bar using a controller unmounts, the controller's position
/// no longer belongs to that bar's clock: a later change settles at once
/// instead of waiting on a clock nothing ticks. The bar runs under a clock of
/// its own, which nothing ticks.
pub fn a_controller_left_by_its_last_bar_settles_without_a_clock() {
    let other_clock = Vsync::new();
    let controller = linear_controller();
    let tree = |with_bar: bool| {
        let child: BoxedView = if with_bar {
            VsyncScope::new(
                other_clock.clone(),
                themed(
                    ThemeData::light(),
                    TabBar::secondary(four_tabs()).controller(controller.clone()),
                ),
            )
            .into_view()
            .boxed()
        } else {
            SizedBox::shrink().into_view().boxed()
        };
        Column::new(vec![child])
    };
    let mut t = mount_in(tree(true), 400, 100);

    t.replace_root(tree(false));
    controller.animate_to(2).expect("no build is running");

    assert_eq!(controller.position().value(), 2.0, "settles with no clock");
    t.finish();
}

/// The indicator paints over the bottom band of every tab but takes no
/// pointers: a tap on that band still reaches the tab under it. The band is
/// the tab's bottom 2 px, so the tap is aimed 1 px above the tab's bottom edge.
pub fn a_tap_on_the_indicator_band_reaches_the_tab() {
    let controller = TabController::new(2, 0);
    let mut t = mount_in(
        themed(
            ThemeData::light(),
            TabBar::secondary(two_tabs()).controller(controller.clone()),
        ),
        200,
        48,
    );

    let tab = t.rect(&find::text("Two"));
    assert_eq!(tab.y + tab.height, 48.0, "the tab reaches the bar's bottom");
    t.perform(&tap_at(LogicalPoint::new(
        tab.center().x,
        tab.y + tab.height - 1.0,
    )));

    assert_eq!(controller.index(), 1, "the band tap selects the tab");
    t.finish();
}

/// A `DefaultTabController` whose `length` shrinks while its last tab is
/// selected re-creates the controller with a clamped index — end to end,
/// through a real root swap: mounting does not panic, and a subsequent tap
/// still dispatches correctly through the re-created controller.
pub fn default_tab_controller_survives_a_length_shrink_past_the_selected_index() {
    let three_tabs = vec![Tab::text("One"), Tab::text("Two"), Tab::text("Three")];
    let bar = |count: usize, tabs: Vec<Tab>| {
        Constrain::new(bar_constraints(300.0, 48.0)).child(themed(
            ThemeData::light(),
            DefaultTabController::new(count, TabBar::secondary(tabs)),
        ))
    };
    let mut t = mount_in(bar(3, three_tabs), 300, 48);

    // Select the last tab (index 2) before the shrink.
    t.tap(&find::text("Three"));
    t.settle();

    // Shrink from 3 tabs to 2 — the old index (2) is now out of range and
    // must clamp to 1, not panic or leave the bar unselectable.
    t.replace_root(bar(2, two_tabs()));

    // The clamp itself must already be painted before any post-shrink tap:
    // a later tap on index 1 would paint index 1 whether or not the clamp
    // ran.
    assert_eq!(
        painted_indicator(&mut t),
        (150.0, 300.0),
        "the re-created controller must already select index 1 right after the shrink"
    );

    // A tap on the (new) first tab must still dispatch through the
    // re-created controller; the indicator then animates there.
    t.tap(&find::text("One"));
    t.settle();

    assert_eq!(
        painted_indicator(&mut t),
        (0.0, 150.0),
        "the post-shrink tap must move the single indicator to index 0"
    );
    t.finish();
}

/// Loose height permits the bar's own allocation to be observed, rather than
/// forcing the expected size from the parent.
pub fn small_tab_height_overrides_determine_the_mounted_bar_height() {
    assert_mounted_tab_height(
        vec![Tab::text("One").height(20.0), Tab::text("Two").height(28.0)],
        30.0,
    );
}

pub fn mixed_and_empty_tab_bars_keep_their_content_height_rules() {
    assert_mounted_tab_height(vec![Tab::text("One").height(20.0), Tab::text("Two")], 48.0);
    assert_mounted_tab_height(
        vec![Tab::text("One").height(60.0), Tab::text("Two").height(28.0)],
        62.0,
    );
    assert_mounted_tab_height(
        vec![
            Tab::icon_only(labelled_icon("Home", 24.0)),
            Tab::text("Two"),
        ],
        48.0,
    );
    assert_mounted_tab_height(
        vec![
            Tab::text("One").icon(SizedBox::new(24.0, 24.0)),
            Tab::text("Two"),
        ],
        74.0,
    );
    assert_mounted_tab_height(
        vec![
            Tab::child(Text::new("One")).icon(SizedBox::new(24.0, 24.0)),
            Tab::icon_only(SizedBox::new(24.0, 24.0)).icon(labelled_icon("Home", 16.0)),
        ],
        74.0,
    );
    assert_mounted_tab_height(Vec::new(), 48.0);
}

/// A `size` square standing in for an icon, named `label` as an application
/// names an icon-only tab's icon.
fn labelled_icon(label: &str, size: f64) -> impl IntoView {
    flui_sdk::widgets::Semantics::new()
        .label(label)
        .child(SizedBox::new(size, size))
}

fn assert_mounted_tab_height(tabs: Vec<Tab>, expected: f64) {
    use flui_sdk::widgets::PreferredSizeView;
    let tab_count = tabs.len();
    let controller = TabController::new(tab_count, 0);
    let bar = TabBar::secondary(tabs).controller(controller);
    assert_eq!(bar.preferred_size().height, expected);
    let mut t = mount_loose(themed(ThemeData::light(), bar), 200, 120);
    assert_eq!(
        mounted_height(&mut t, bar_constraints(200.0, 120.0)),
        expected
    );
    let indicators = painted_indicators(&mut t);
    t.finish();
    if tab_count == 0 {
        assert!(indicators.is_empty(), "an empty bar paints no indicator");
        return;
    }
    assert_eq!(indicators.len(), 1);
    let (left, top, right, bottom) = indicators[0];
    assert_eq!(
        (left, right),
        (0.0, 100.0),
        "the first of two tabs is selected"
    );
    assert_eq!(
        (top, bottom),
        (expected - 2.0, expected),
        "the indicator sits on the bar's bottom edge"
    );
}

const BAR_WIDTH: f64 = 400.0;
const TAB_WIDTH: f64 = BAR_WIDTH / 4.0;

pub(crate) fn four_tabs() -> Vec<Tab> {
    ["One", "Two", "Three", "Four"]
        .into_iter()
        .map(Tab::text)
        .collect()
}

/// A linear 300 ms motion, so a half-time sample sits clearly between tabs.
fn linear_controller() -> TabController {
    TabController::new(4, 0).with_motion(MotionSpec::Curve {
        duration: Duration::from_millis(300),
        curve: SharedCurve::new(curves::LINEAR),
    })
}

/// A 400 px bar of four tabs, filling its window.
fn mount_bar(
    controller: &TabController,
    animation: TabIndicatorAnimation,
    direction: TextDirection,
) -> Tester {
    mount_in(
        Directionality::new(
            direction,
            themed(
                ThemeData::light(),
                TabBar::secondary(four_tabs())
                    .controller(controller.clone())
                    .indicator_animation(animation),
            ),
        ),
        400,
        48,
    )
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-6
}

/// A tap with no `TabBarView` attached commits the index at once and
/// animates the position, and the linear indicator, through the tabs between,
/// settling on the tapped tab.
pub fn a_tap_without_a_view_animates_the_position_and_settles() {
    let controller = linear_controller();
    let mut t = mount_bar(
        &controller,
        TabIndicatorAnimation::Linear,
        TextDirection::Ltr,
    );
    t.pump();
    assert_eq!(painted_indicator(&mut t), (0.0, TAB_WIDTH));

    // The third tab.
    t.tap(&find::text("Three"));
    assert_eq!(controller.index(), 2, "the tap commits the index at once");

    t.pump_for(Duration::from_millis(150));
    let position = controller.position().value();
    assert!(
        position > 0.5 && position < 1.5,
        "half way through the run the position is between the tabs, got {position}"
    );
    let (left, right) = painted_indicator(&mut t);
    assert!(
        close(left, position * TAB_WIDTH) && close(right - left, TAB_WIDTH),
        "the linear indicator is the tab-wide rect at the position: {left}..{right} at {position}"
    );

    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        controller.position().value(),
        2.0,
        "the run settles on the tab"
    );
    assert_eq!(
        painted_indicator(&mut t),
        (2.0 * TAB_WIDTH, 3.0 * TAB_WIDTH)
    );
    t.finish();
}

/// Under `Elastic` the leading edge leads and the trailing edge follows: the
/// indicator is wider mid-way than on either tab.
pub fn the_elastic_indicator_stretches_mid_way_between_tabs() {
    let controller = linear_controller();
    let mut t = mount_bar(
        &controller,
        TabIndicatorAnimation::Elastic,
        TextDirection::Ltr,
    );
    t.pump();
    let (left, right) = painted_indicator(&mut t);
    let at_start = right - left;

    controller.animate_to(1).expect("no build is running");
    t.pump();
    t.pump_for(Duration::from_millis(150));
    let position = controller.position().value();
    assert!(
        position > 0.25 && position < 0.75,
        "mid-way, got {position}"
    );
    let (left, right) = painted_indicator(&mut t);
    let mid_way = right - left;

    t.pump_for(Duration::from_millis(200));
    let (left, right) = painted_indicator(&mut t);
    let at_end = right - left;

    assert!(close(at_start, TAB_WIDTH) && close(at_end, TAB_WIDTH));
    assert!(
        mid_way > at_start + 10.0 && mid_way > at_end + 10.0,
        "the elastic indicator stretches mid-way: {at_start} -> {mid_way} -> {at_end}"
    );
    t.finish();
}

/// Under a right-to-left `Directionality` the first tab is rightmost and the
/// indicator moves leftward with the position.
pub fn the_indicator_mirrors_in_a_right_to_left_row() {
    let controller = linear_controller();
    let mut t = mount_bar(
        &controller,
        TabIndicatorAnimation::Linear,
        TextDirection::Rtl,
    );
    t.pump();
    assert_eq!(
        painted_indicator(&mut t),
        (BAR_WIDTH - TAB_WIDTH, BAR_WIDTH)
    );

    controller.animate_to(1).expect("no build is running");
    t.pump();
    t.pump_for(Duration::from_millis(150));
    let position = controller.position().value();
    let (left, right) = painted_indicator(&mut t);
    assert!(
        position > 0.25
            && position < 0.75
            && close(right, BAR_WIDTH - position * TAB_WIDTH)
            && close(right - left, TAB_WIDTH),
        "mirrored mid-way: {left}..{right} at {position}"
    );

    t.pump_for(Duration::from_millis(200));
    assert_eq!(
        painted_indicator(&mut t),
        (BAR_WIDTH - 2.0 * TAB_WIDTH, BAR_WIDTH - TAB_WIDTH)
    );
    t.finish();
}

/// Reduced motion settles the owned position on the first frame after a
/// tab change; with full motion the same first frame still shows the old tab.
pub fn reduced_motion_settles_the_owned_position_on_the_first_frame() {
    for (preference, expected) in [(MotionOverride::Full, 0.0), (MotionOverride::Reduce, 1.0)] {
        let controller = linear_controller();
        let mut t = mount_bar(
            &controller,
            TabIndicatorAnimation::Linear,
            TextDirection::Ltr,
        );
        t.platform().set_motion(preference);
        t.pump();

        controller.animate_to(1).expect("no build is running");
        t.pump();
        assert_eq!(
            controller.position().value(),
            expected,
            "first frame after the change under {preference:?}"
        );
        assert_eq!(
            painted_indicator(&mut t).0,
            expected * TAB_WIDTH,
            "indicator under {preference:?}"
        );
        t.finish();
    }
}

/// A widget whose `build` drives a tab controller, recording what the
/// controller answered.
#[derive(Clone, flui_sdk::view::prelude::StatefulView)]
struct TabsInBuild {
    controller: TabController,
    drive: bool,
    outcome: Rc<std::cell::RefCell<Vec<Result<(), flui_sdk::foundation::MutatedDuringBuild>>>>,
}

struct TabsInBuildState;

impl flui_sdk::view::StatefulView for TabsInBuild {
    type State = TabsInBuildState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        TabsInBuildState
    }
}

impl flui_sdk::view::ViewState<TabsInBuild> for TabsInBuildState {
    fn build(
        &self,
        view: &TabsInBuild,
        _ctx: &dyn flui_sdk::view::BuildContext,
    ) -> impl flui_sdk::view::prelude::IntoView {
        if view.drive {
            let mut outcome = view.outcome.borrow_mut();
            outcome.push(view.controller.set_index(2));
            outcome.push(view.controller.animate_to(3));
        }
        SizedBox::square(1.0)
    }
}

/// `set_index` and `animate_to` called from `build` are refused with a typed
/// error: the index stays and no listener hears of it (ADR-0074 §5.2).
pub(crate) fn controller_mutation_during_build_is_refused() {
    let controller = linear_controller();
    let outcome = Rc::new(std::cell::RefCell::new(Vec::new()));
    let notified = Rc::new(Cell::new(0));
    let heard = Rc::clone(&notified);
    let _listener = controller.listen(move || heard.set(heard.get() + 1));
    let tree = |drive: bool| {
        Directionality::new(
            TextDirection::Ltr,
            themed(
                ThemeData::light(),
                Column::new((
                    TabBar::secondary(four_tabs()).controller(controller.clone()),
                    TabsInBuild {
                        controller: controller.clone(),
                        drive,
                        outcome: Rc::clone(&outcome),
                    },
                )),
            ),
        )
    };
    let mut t = mount_in(tree(false), 400, 100);
    controller
        .set_index(1)
        .expect("a change outside build is accepted");
    assert_eq!((controller.index(), notified.get()), (1, 1));

    t.replace_root(tree(true));

    let refused = flui_sdk::foundation::MutatedDuringBuild {
        controller: "TabController",
    };
    assert_eq!(*outcome.borrow(), vec![Err(refused), Err(refused)]);
    assert_eq!(
        (controller.index(), notified.get()),
        (1, 1),
        "a refused change neither moves the index nor notifies"
    );
    t.finish();
}

/// Rebuilds the bar from a signal its controller listener writes, reading the
/// controller in the same build: the shape an app writes.
#[derive(Clone, flui_sdk::view::prelude::StatefulView)]
struct SelectionReader {
    controller: TabController,
    seen: Rc<Cell<Option<(usize, usize)>>>,
}

struct SelectionReaderState {
    selected: Option<flui_sdk::view::Signal<usize>>,
    controller: TabController,
    listener: Option<Subscription>,
}

impl flui_sdk::view::StatefulView for SelectionReader {
    type State = SelectionReaderState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        SelectionReaderState {
            selected: None,
            controller: self.controller.clone(),
            listener: None,
        }
    }
}

impl flui_sdk::view::ViewState<SelectionReader> for SelectionReaderState {
    fn init_state(&mut self, ctx: &dyn flui_sdk::view::LifecycleContext) {
        use flui_sdk::view::{BuildContextExt as _, SignalWriteExt as _};

        let selected = ctx.signal(self.controller.index());
        let writer = ctx.writer_source();
        let heard = self.controller.clone();
        self.listener = Some(self.controller.listen(move || {
            let index = heard.index();
            // An indicator reads the position too.
            let _ = heard.position().value();
            writer
                .write(|ctx| selected.set(ctx, index))
                .expect("the listener's write lands");
        }));
        self.selected = Some(selected);
    }

    fn dispose(&mut self) {
        drop(self.listener.take());
    }

    fn build(
        &self,
        view: &SelectionReader,
        ctx: &dyn flui_sdk::view::BuildContext,
    ) -> impl flui_sdk::view::prelude::IntoView {
        let selected = self.selected.expect("init_state ran");
        view.seen
            .set(Some((selected.get(ctx), view.controller.index())));
        themed(
            ThemeData::light(),
            TabBar::secondary(two_tabs()).controller(view.controller.clone()),
        )
    }
}

/// A tap's event callback changes the tab; the controller notifies with no
/// borrow held, so its listener reads the controller and writes a signal
/// through a captured writer source, and the reader rebuilds reading both.
pub(crate) fn tab_controller_listener_writes_from_an_event_callback() {
    let seen = Rc::new(Cell::new(None));
    let mut t = mount_in(
        SelectionReader {
            controller: TabController::new(2, 0),
            seen: Rc::clone(&seen),
        },
        200,
        48,
    );
    assert_eq!(seen.get(), Some((0, 0)));

    t.tap(&find::text("Two"));
    t.pump();

    assert_eq!(
        seen.get(),
        Some((1, 1)),
        "the reader rebuilt with the listener's write and the new index"
    );
    t.finish();
}

/// A tab is one node: its label and the semantics of what it holds fold
/// into it, nothing beneath it keeps a node of its own, and assistive
/// technology's click and focus on that node reach the tab's well.
///
/// Red-check: make the tab's description `Description::new` in place of `Description::merging` (the
/// label and the inner node stay nodes of their own, and the tab node
/// carries no label).
/// ```diff
/// src/tabs.rs
/// -        Description::merging(SemanticsRole::Tab)
/// +        Description::new(SemanticsRole::Tab)
/// ```
///
/// Stays on the widget harness: the tester sends no accessibility focus
/// action and reads no focus manager.
pub fn a_tab_is_one_node_that_takes_its_contents_and_their_actions() {
    use crate::common::{lay_out, tight};
    use flui_sdk::widgets::Semantics;
    use flui_testing::a11y::{Action, ActionRequest, Role, TreeId};

    let tapped = Rc::new(Cell::new(None));
    let record = Rc::clone(&tapped);
    let controller = TabController::new(2, 0);
    let mut laid = lay_out(
        Theme::new(
            ThemeData::light(),
            TabBar::secondary(vec![
                Tab::text("One"),
                Tab::child(
                    Semantics::new()
                        .container(true)
                        .label("Starred")
                        .child(SizedBox::new(24.0, 24.0)),
                ),
            ])
            .controller(controller.clone())
            .on_tap(move |_ctx, index| record.set(Some(index))),
        ),
        tight(400.0, 48.0),
    );
    laid.enable_semantics();
    laid.pump();
    let tree = laid
        .a11y_tree()
        .expect("semantics enabled before the frame");
    let tabs = tree.find_all(Role::Tab);
    let labels: Vec<Option<String>> = tabs
        .iter()
        .map(|tab| tab.raw().label().map(str::to_owned))
        .collect();
    assert_eq!(
        labels,
        [Some("One".to_owned()), Some("Starred".to_owned())],
        "{}",
        tree.describe()
    );
    assert!(
        tree.nodes()
            .filter(|node| node.raw().label() == Some("Starred"))
            .all(|node| node.raw().role() == Role::Tab),
        "the inner node folds into its tab\n{}",
        tree.describe()
    );
    let second = tabs[1].id();

    for action in [Action::Focus, Action::Click] {
        laid.invoke_semantics_action(ActionRequest {
            action,
            target_tree: TreeId::ROOT,
            target_node: second,
            data: None,
        })
        .unwrap_or_else(|error| panic!("the tab takes {action:?}: {error}"));
        laid.pump();
    }
    assert!(
        laid.focus_manager().primary_focus().is_some(),
        "focus on the tab's node focuses its well"
    );
    assert_eq!(
        tapped.get(),
        Some(1),
        "a click on the tab's node taps its well"
    );
    assert_eq!(controller.index(), 1);
}

/// The render objects of every tab's well and label, by id.
fn tab_render_objects<S>(t: &mut Tester<Headless<S>>) -> (Vec<RenderId>, Vec<RenderId>)
where
    Headless<S>: Target,
{
    let mut frame = t.frame();
    let ids = |found: Vec<RenderGeometry>| -> Vec<RenderId> {
        found.into_iter().map(|geometry| geometry.render).collect()
    };
    (
        ids(frame.render_all::<Mounted<RenderInteractive>>()),
        ids(frame.render_all::<RenderParagraph>()),
    )
}

/// Whether each tab's well carries a semantics part (`RenderInteractive::semantics`).
fn semantics_parts<S>(t: &mut Tester<Headless<S>>) -> Vec<bool>
where
    Headless<S>: Target,
{
    t.frame()
        .read_all::<Mounted<RenderInteractive>, bool>(|well| {
            well.configuration().semantics().is_some()
        })
        .into_iter()
        .map(|(_, part)| part)
        .collect()
}

/// Selects `index` from outside, then runs half a second of frames.
fn select<S>(t: &mut Tester<Headless<S>>, controller: &TabController, index: usize)
where
    Headless<S>: Target,
{
    controller.set_index(index).expect("not during a build");
    t.pump_for(Duration::from_millis(480));
}

/// Selecting another tab updates the tabs' semantics in place: each tab
/// keeps its node and its label's render object, and the tree reports the
/// new selection. A selection is part of the description, whose update
/// reports semantics work alone. While the window collects no semantics a
/// selection change builds no description at all (ADR-0322 §8).
///
/// A window collects semantics from its mount on when the tester observes it,
/// and never when it does not (`Tester::mount_unobserved`), so the two halves
/// run in two windows: the bar is not seen switching its semantics on.
///
/// Red-check: build the selected tab's description into a different view
/// type than an unselected tab's (the tabs remount), or build the
/// description while semantics are off (the tabs carry a semantics part).
/// ```diff
/// src/tabs.rs
/// -    Expanded::new(ink_well).boxed()
/// +    let shown = if selected {
/// +        Center::new().child(ink_well).boxed()
/// +    } else {
/// +        ink_well.boxed()
/// +    };
/// +    Expanded::new(shown).boxed()
/// ```
/// ```diff
/// /crates/flui-widgets/src/interaction/node.rs
/// -        let next = ctx
/// -            .collects_semantics()
/// +        let next = (ctx.collects_semantics() || true)
/// ```
pub fn a_selection_change_keeps_every_tab_in_place() {
    let bar = |controller: &TabController| {
        Theme::new(
            ThemeData::light(),
            TabBar::secondary(two_tabs()).controller(controller.clone()),
        )
    };
    let window = || TestWindow::new(WindowSpec::new(400, 48));

    let controller = TabController::new(2, 0);
    let mut t = Tester::mount_unobserved(bar(&controller), window());
    let mounted = tab_render_objects(&mut t);
    select(&mut t, &controller, 1);
    assert_eq!(
        tab_render_objects(&mut t),
        mounted,
        "every tab keeps its render objects"
    );
    assert_eq!(
        semantics_parts(&mut t),
        [false, false],
        "no window reads the tabs' semantics, so none are built"
    );
    t.finish();

    let controller = TabController::new(2, 1);
    let mut t = Tester::mount_in(bar(&controller), window());
    assert_eq!(semantics_parts(&mut t), [true, true]);
    let mounted = tab_render_objects(&mut t);
    select(&mut t, &controller, 0);
    assert_eq!(
        tab_render_objects(&mut t),
        mounted,
        "every tab keeps its render objects"
    );
    let selected: Vec<Option<bool>> = t
        .find_all(&find::role(Role::Tab).all())
        .iter()
        .map(|tab| tab.node.selected)
        .collect();
    assert_eq!(selected, [Some(true), Some(false)]);
    t.finish();
}
