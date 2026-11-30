//! `Tab`/`TabBar`/`DefaultTabController` widget-level mount/interaction
//! coverage, as end-to-end mount proof: a real pointer down+up reaches the
//! controller through [`flui_material::InkWell`]'s dispatch, the indicator is
//! painted where the controller's position says (animated, elastic, and
//! mirrored under RTL), a zero-tab bar mounts the documented 48px empty box,
//! and a `DefaultTabController` ancestor is reachable by a descendant
//! `TabBar`.

use crate::common;
use flui_sdk::view::LifecycleContext;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use common::{LaidOut, lay_out, lay_out_animated, tight};
use flui_material::{
    DefaultTabController, Tab, TabBar, TabController, TabIndicatorAnimation, Theme, ThemeData,
};
use flui_sdk::animation::{MotionOverride, MotionSpec, SharedCurve, Vsync, curves};
use flui_sdk::foundation::TextDirection;
use flui_sdk::foundation::{Listenable as _, Subscription};
use flui_sdk::painting::DrawOp;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::view::BoxedView;
use flui_sdk::view::environment::VsyncScope;
use flui_sdk::view::prelude::{IntoView as _, ViewExt as _};
use flui_sdk::widgets::{Column, Directionality, SizedBox, Text};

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

fn themed(theme: ThemeData, child: impl flui_sdk::view::prelude::IntoView) -> Theme {
    Theme::new(theme, child)
}

/// Every painted indicator rect in the last frame, as `(left, top, right,
/// bottom)` in bar coordinates: the 2 px rects in the theme's indicator
/// color.
fn painted_indicators(laid: &LaidOut) -> Vec<(f64, f64, f64, f64)> {
    let primary = ThemeData::light().color_scheme.primary;
    laid.draw_ops()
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

/// The one painted indicator's `(left, right)` edges in bar coordinates.
pub(crate) fn painted_indicator(laid: &LaidOut) -> (f64, f64) {
    let rects = painted_indicators(laid);
    assert_eq!(
        rects.len(),
        1,
        "exactly one indicator is painted: {rects:?}"
    );
    (rects[0].0, rects[0].2)
}

/// A real pointer down+up over the second (of two, equal-width) tabs reaches
/// the controller through [`flui_material::InkWell`]'s dispatch.
pub fn tap_sets_the_controller_index_through_real_pointer_dispatch() {
    let controller = TabController::new(2, 0);
    let laid = lay_out(
        themed(
            ThemeData::light(),
            TabBar::secondary(two_tabs()).controller(controller.clone()),
        ),
        tight(200.0, 48.0),
    );

    // Two equal-width tabs over a 200px bar: the second tab spans x in
    // [100, 200), 48px tall — (150, 24) is its midpoint.
    laid.dispatch_pointer_down(150.0, 24.0);
    laid.dispatch_pointer_up(150.0, 24.0);

    assert_eq!(
        controller.index(),
        1,
        "a tap in the second tab's cell must select index 1"
    );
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
    let vsync = Vsync::new();
    let controller = TabController::new(4, 0).with_motion(MotionSpec::Curve {
        duration: Duration::from_millis(300),
        curve: SharedCurve::new(VerticalStart),
    });
    let mut laid = mount_bar(
        &controller,
        TabIndicatorAnimation::Linear,
        TextDirection::Ltr,
        &vsync,
    );
    laid.pump_for(Duration::ZERO);

    controller.animate_to(2).expect("no build is running");
    laid.pump_for(Duration::ZERO);

    assert_eq!(controller.index(), 2);
    assert_eq!(controller.position().value(), 2.0, "the position follows");
    assert_eq!(painted_indicator(&laid), (2.0 * TAB_WIDTH, 3.0 * TAB_WIDTH));
}

/// `on_tap` still runs when the position observer that the tap's tab change
/// notifies panics.
pub fn on_tap_runs_beside_a_panicking_position_observer() {
    let controller = TabController::new(2, 0);
    let _observer = controller.position().listen(Rc::new(panics_once()));
    let tapped = Rc::new(Cell::new(None));
    let record = Rc::clone(&tapped);
    let laid = lay_out(
        themed(
            ThemeData::light(),
            TabBar::secondary(two_tabs())
                .controller(controller.clone())
                .on_tap(move |_ctx, index| record.set(Some(index))),
        ),
        tight(200.0, 48.0),
    );

    laid.dispatch_pointer_down(150.0, 24.0);
    let _ = catch_unwind(AssertUnwindSafe(|| laid.dispatch_pointer_up(150.0, 24.0)));

    assert_eq!(controller.index(), 1);
    assert_eq!(tapped.get(), Some(1), "the callback ran after the failure");
}

/// Two bars on one controller under different clocks: the position follows
/// the newest, and when that bar unmounts it follows the one that is left.
pub fn the_position_follows_the_surviving_bars_clock() {
    let vsync = Vsync::new();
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
        VsyncScope::new(vsync.clone(), Column::new(bars))
    };
    let mut laid = lay_out_animated(tree(true), tight(BAR_WIDTH, 100.0), vsync.clone());
    laid.pump_for(Duration::ZERO);

    laid.pump_widget(tree(false));
    laid.pump_for(Duration::ZERO);
    controller.animate_to(1).expect("no build is running");
    laid.pump_for(Duration::ZERO);
    laid.pump_for(Duration::from_millis(150));

    let position = controller.position().value();
    assert!(
        position > 0.25 && position < 0.75,
        "the remaining bar's clock drives the position, got {position}"
    );
}

/// When the only bar using a controller unmounts, the controller's position
/// no longer belongs to that bar's clock: a later change settles at once
/// instead of waiting on a clock nothing ticks.
pub fn a_controller_left_by_its_last_bar_settles_without_a_clock() {
    let vsync = Vsync::new();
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
        VsyncScope::new(vsync.clone(), Column::new(vec![child]))
    };
    let mut laid = lay_out_animated(tree(true), tight(BAR_WIDTH, 100.0), vsync.clone());
    laid.pump_for(Duration::ZERO);

    laid.pump_widget(tree(false));
    laid.pump_for(Duration::ZERO);
    controller.animate_to(2).expect("no build is running");

    assert_eq!(controller.position().value(), 2.0, "settles with no clock");
}

/// The indicator paints over the bottom band of every tab but takes no
/// pointers: a tap on that band still reaches the tab under it.
pub fn a_tap_on_the_indicator_band_reaches_the_tab() {
    let controller = TabController::new(2, 0);
    let laid = lay_out(
        themed(
            ThemeData::light(),
            TabBar::secondary(two_tabs()).controller(controller.clone()),
        ),
        tight(200.0, 48.0),
    );

    // The second tab's indicator band spans y in [46, 48).
    laid.dispatch_pointer_down(150.0, 47.0);
    laid.dispatch_pointer_up(150.0, 47.0);

    assert_eq!(controller.index(), 1, "the band tap selects the tab");
}

/// A `DefaultTabController` whose `length` shrinks while its last tab is
/// selected re-creates the controller with a clamped index — end to end,
/// through a real root swap: mounting does not panic, and a subsequent tap
/// still dispatches correctly through the re-created controller.
pub fn default_tab_controller_survives_a_length_shrink_past_the_selected_index() {
    let three_tabs = vec![Tab::text("One"), Tab::text("Two"), Tab::text("Three")];
    let mut laid = lay_out(
        themed(
            ThemeData::light(),
            DefaultTabController::new(3, TabBar::secondary(three_tabs)),
        ),
        bar_constraints(300.0, 48.0),
    );

    // Select the last tab (index 2, x in [200, 300)) before the shrink.
    laid.dispatch_pointer_down(250.0, 24.0);
    laid.dispatch_pointer_up(250.0, 24.0);
    laid.pump();

    // Shrink from 3 tabs to 2 — the old index (2) is now out of range and
    // must clamp to 1, not panic or leave the bar unselectable.
    laid.pump_widget(themed(
        ThemeData::light(),
        DefaultTabController::new(2, TabBar::secondary(two_tabs())),
    ));

    // The clamp itself must already be painted before any post-shrink tap:
    // a later tap on index 1 would paint index 1 whether or not the clamp
    // ran.
    assert_eq!(
        painted_indicator(&laid),
        (150.0, 300.0),
        "the re-created controller must already select index 1 right after the shrink"
    );

    // A tap on the (new) first tab must still dispatch through the
    // re-created controller; the indicator then animates there.
    laid.dispatch_pointer_down(75.0, 24.0);
    laid.dispatch_pointer_up(75.0, 24.0);
    laid.pump_for(Duration::ZERO);
    laid.pump_for(TabController::DEFAULT_DURATION);

    assert_eq!(
        painted_indicator(&laid),
        (0.0, 150.0),
        "the post-shrink tap must move the single indicator to index 0"
    );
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
        vec![Tab::icon_only(SizedBox::new(24.0, 24.0)), Tab::text("Two")],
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
            Tab::icon_only(SizedBox::new(24.0, 24.0)).icon(SizedBox::new(16.0, 16.0)),
        ],
        74.0,
    );
    assert_mounted_tab_height(Vec::new(), 48.0);
}

fn assert_mounted_tab_height(tabs: Vec<Tab>, expected: f64) {
    use flui_sdk::widgets::PreferredSizeView;
    let tab_count = tabs.len();
    let controller = TabController::new(tab_count, 0);
    let bar = TabBar::secondary(tabs).controller(controller);
    assert_eq!(bar.preferred_size().height, expected);
    let laid = lay_out(
        themed(ThemeData::light(), bar),
        bar_constraints(200.0, 120.0),
    );
    assert_eq!(laid.size(laid.root()).height, expected);
    let indicators = painted_indicators(&laid);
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

/// A 400 px bar of four tabs on `vsync`'s clock.
fn mount_bar(
    controller: &TabController,
    animation: TabIndicatorAnimation,
    direction: TextDirection,
    vsync: &Vsync,
) -> LaidOut {
    lay_out_animated(
        VsyncScope::new(
            vsync.clone(),
            Directionality::new(
                direction,
                themed(
                    ThemeData::light(),
                    TabBar::secondary(four_tabs())
                        .controller(controller.clone())
                        .indicator_animation(animation),
                ),
            ),
        ),
        tight(BAR_WIDTH, 48.0),
        vsync.clone(),
    )
}

fn close(actual: f64, expected: f64) -> bool {
    (actual - expected).abs() < 1e-6
}

/// A tap with no `TabBarView` attached commits the index at once and
/// animates the position, and the linear indicator, through the tabs between,
/// settling on the tapped tab.
pub fn a_tap_without_a_view_animates_the_position_and_settles() {
    let vsync = Vsync::new();
    let controller = linear_controller();
    let mut laid = mount_bar(
        &controller,
        TabIndicatorAnimation::Linear,
        TextDirection::Ltr,
        &vsync,
    );
    laid.pump_for(Duration::ZERO);
    assert_eq!(painted_indicator(&laid), (0.0, TAB_WIDTH));

    // The third tab's midpoint.
    laid.dispatch_pointer_down(250.0, 24.0);
    laid.dispatch_pointer_up(250.0, 24.0);
    assert_eq!(controller.index(), 2, "the tap commits the index at once");

    laid.pump_for(Duration::ZERO);
    laid.pump_for(Duration::from_millis(150));
    let position = controller.position().value();
    assert!(
        position > 0.5 && position < 1.5,
        "half way through the run the position is between the tabs, got {position}"
    );
    let (left, right) = painted_indicator(&laid);
    assert!(
        close(left, position * TAB_WIDTH) && close(right - left, TAB_WIDTH),
        "the linear indicator is the tab-wide rect at the position: {left}..{right} at {position}"
    );

    laid.pump_for(Duration::from_millis(200));
    assert_eq!(
        controller.position().value(),
        2.0,
        "the run settles on the tab"
    );
    assert_eq!(painted_indicator(&laid), (2.0 * TAB_WIDTH, 3.0 * TAB_WIDTH));
}

/// Under `Elastic` the leading edge leads and the trailing edge follows: the
/// indicator is wider mid-way than on either tab.
pub fn the_elastic_indicator_stretches_mid_way_between_tabs() {
    let vsync = Vsync::new();
    let controller = linear_controller();
    let mut laid = mount_bar(
        &controller,
        TabIndicatorAnimation::Elastic,
        TextDirection::Ltr,
        &vsync,
    );
    laid.pump_for(Duration::ZERO);
    let (left, right) = painted_indicator(&laid);
    let at_start = right - left;

    controller.animate_to(1).expect("no build is running");
    laid.pump_for(Duration::ZERO);
    laid.pump_for(Duration::from_millis(150));
    let position = controller.position().value();
    assert!(
        position > 0.25 && position < 0.75,
        "mid-way, got {position}"
    );
    let (left, right) = painted_indicator(&laid);
    let mid_way = right - left;

    laid.pump_for(Duration::from_millis(200));
    let (left, right) = painted_indicator(&laid);
    let at_end = right - left;

    assert!(close(at_start, TAB_WIDTH) && close(at_end, TAB_WIDTH));
    assert!(
        mid_way > at_start + 10.0 && mid_way > at_end + 10.0,
        "the elastic indicator stretches mid-way: {at_start} -> {mid_way} -> {at_end}"
    );
}

/// Under a right-to-left `Directionality` the first tab is rightmost and the
/// indicator moves leftward with the position.
pub fn the_indicator_mirrors_in_a_right_to_left_row() {
    let vsync = Vsync::new();
    let controller = linear_controller();
    let mut laid = mount_bar(
        &controller,
        TabIndicatorAnimation::Linear,
        TextDirection::Rtl,
        &vsync,
    );
    laid.pump_for(Duration::ZERO);
    assert_eq!(painted_indicator(&laid), (BAR_WIDTH - TAB_WIDTH, BAR_WIDTH));

    controller.animate_to(1).expect("no build is running");
    laid.pump_for(Duration::ZERO);
    laid.pump_for(Duration::from_millis(150));
    let position = controller.position().value();
    let (left, right) = painted_indicator(&laid);
    assert!(
        position > 0.25
            && position < 0.75
            && close(right, BAR_WIDTH - position * TAB_WIDTH)
            && close(right - left, TAB_WIDTH),
        "mirrored mid-way: {left}..{right} at {position}"
    );

    laid.pump_for(Duration::from_millis(200));
    assert_eq!(
        painted_indicator(&laid),
        (BAR_WIDTH - 2.0 * TAB_WIDTH, BAR_WIDTH - TAB_WIDTH)
    );
}

/// Reduced motion settles the owned position on the first frame after a
/// tab change; with full motion the same first frame still shows the old tab.
pub fn reduced_motion_settles_the_owned_position_on_the_first_frame() {
    for (preference, expected) in [(MotionOverride::Full, 0.0), (MotionOverride::Reduce, 1.0)] {
        let vsync = Vsync::new();
        let controller = linear_controller();
        let mut laid = mount_bar(
            &controller,
            TabIndicatorAnimation::Linear,
            TextDirection::Ltr,
            &vsync,
        );
        laid.set_motion_override(preference);
        laid.pump_for(Duration::ZERO);

        controller.animate_to(1).expect("no build is running");
        laid.pump_for(Duration::ZERO);
        assert_eq!(
            controller.position().value(),
            expected,
            "first frame after the change under {preference:?}"
        );
        assert_eq!(
            painted_indicator(&laid).0,
            expected * TAB_WIDTH,
            "indicator under {preference:?}"
        );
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
    let vsync = Vsync::new();
    let outcome = Rc::new(std::cell::RefCell::new(Vec::new()));
    let notified = Rc::new(Cell::new(0));
    let heard = Rc::clone(&notified);
    let _listener = controller.listen(move || heard.set(heard.get() + 1));
    let tree = |drive: bool| {
        VsyncScope::new(
            vsync.clone(),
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
            ),
        )
    };
    let mut laid = lay_out_animated(tree(false), tight(BAR_WIDTH, 100.0), vsync.clone());
    controller
        .set_index(1)
        .expect("a change outside build is accepted");
    assert_eq!((controller.index(), notified.get()), (1, 1));

    laid.pump_widget(tree(true));

    let refused = flui_sdk::foundation::MutatedDuringBuild {
        controller: "TabController",
    };
    assert_eq!(*outcome.borrow(), vec![Err(refused), Err(refused)]);
    assert_eq!(
        (controller.index(), notified.get()),
        (1, 1),
        "a refused change neither moves the index nor notifies"
    );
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
    let mut laid = lay_out(
        SelectionReader {
            controller: TabController::new(2, 0),
            seen: Rc::clone(&seen),
        },
        tight(200.0, 48.0),
    );
    assert_eq!(seen.get(), Some((0, 0)));

    laid.dispatch_pointer_down(150.0, 24.0);
    laid.dispatch_pointer_up(150.0, 24.0);
    laid.tick();

    assert_eq!(
        seen.get(),
        Some((1, 1)),
        "the reader rebuilt with the listener's write and the new index"
    );
}

/// A tab is one node: its label and the semantics of what it holds fold
/// into it, nothing beneath it keeps a node of its own, and assistive
/// technology's click and focus on that node reach the tab's well.
///
/// Red-check: make the tab's description `Description::new` in place of `Description::merging` (the
/// label and the inner node stay nodes of their own, and the tab node
/// carries no label).
pub fn a_tab_is_one_node_that_takes_its_contents_and_their_actions() {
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

/// Selecting another tab updates the tabs' semantics in place: each tab
/// keeps its node and its label's render object, and the tree reports the
/// new selection. A selection is part of the description, whose update
/// reports semantics work alone. While the window collects no semantics a
/// selection change builds no description at all (ADR-0322 §8).
///
/// Red-check: build the selected tab's description into a different view
/// type than an unselected tab's (the tabs remount), or build the
/// description while semantics are off (the tabs carry a semantics part).
pub fn a_selection_change_keeps_every_tab_in_place() {
    use flui_testing::a11y::Role;

    let controller = TabController::new(2, 0);
    let mut laid = lay_out(
        Theme::new(
            ThemeData::light(),
            TabBar::secondary(two_tabs()).controller(controller.clone()),
        ),
        tight(400.0, 48.0),
    );
    let nodes = |laid: &LaidOut| {
        (
            laid.find_all_by_render_type("RenderInteractive"),
            laid.find_all_by_render_type("RenderParagraph"),
        )
    };
    let select = |laid: &mut LaidOut, index: usize| {
        controller.set_index(index).expect("not during a build");
        for _ in 0..30 {
            laid.pump_for(Duration::from_millis(16));
        }
    };
    let semantics_parts = |laid: &LaidOut| -> Vec<bool> {
        laid.find_all_by_render_type("RenderInteractive")
            .into_iter()
            .map(|id| {
                laid.render_node(id)
                    .get::<bool>("has_semantics_part")
                    .expect("a RenderInteractive reports its semantics part")
            })
            .collect()
    };

    let mounted = nodes(&laid);
    select(&mut laid, 1);
    assert_eq!(nodes(&laid), mounted, "every tab keeps its render objects");
    assert_eq!(
        semantics_parts(&laid),
        [false, false],
        "no window reads the tabs' semantics, so none are built"
    );

    laid.enable_semantics();
    laid.pump();
    assert_eq!(semantics_parts(&laid), [true, true]);
    select(&mut laid, 0);
    assert_eq!(nodes(&laid), mounted, "every tab keeps its render objects");
    let tree = laid.a11y_tree().expect("semantics enabled");
    let selected: Vec<Option<bool>> = tree
        .find_all(Role::Tab)
        .iter()
        .map(|tab| tab.raw().is_selected())
        .collect();
    assert_eq!(selected, [Some(true), Some(false)], "{}", tree.describe());
}
