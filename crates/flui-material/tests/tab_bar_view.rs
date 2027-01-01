//! [`TabBarView`] mounted in a window: a page's state survives switching away
//! and back, and the attached pager drives the controller's position — a drag
//! moves it (and the indicator) without committing, a settled release commits.
//!
//! A drag is one touch contact the window's driver lease holds between steps,
//! so the test reads the tree mid-drag and lifts the contact later. A pager is
//! counted by the viewport it lays out (`RenderViewport`): a view refused the
//! controller builds an error view instead, with no viewport.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_material::{TabBar, TabBarView, TabController, Theme, ThemeData};
use flui_objects::RenderViewport;
use flui_protocol::geometry::LogicalPoint;
use flui_sdk::animation::{MotionOverride, MotionPolicy, MotionSpec, SharedCurve};
use flui_sdk::view::BoxedView;
use flui_sdk::view::environment::{MediaQuery, MediaQueryData};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Column, Expanded, Focus, SizedBox};
use flui_testing::scenario::gesture::{Gesture, Wheel};
use flui_testing::scenario::{FRAME, HeldPointer, TestWindow, Tester, WindowSpec, find};

static_assertions::assert_not_impl_any!(TabController: Send, Sync);

/// A leaf whose `create_state` is counted — proves whether a tab's content
/// element survived a visibility toggle (`Offstage`) versus being torn down
/// and rebuilt from scratch. Same fixture shape as
/// `flui-cupertino/tests/tab_scaffold.rs`'s own `Probe` (this crate cannot
/// see that one — it's private to that test binary).
#[derive(Clone)]
struct Probe(Rc<Cell<u32>>);

impl View for Probe {
    fn create_element(self: std::rc::Rc<Self>) -> flui_sdk::view::element::ElementKind {
        flui_sdk::view::element::ElementKind::stateful(self)
    }
}

impl StatefulView for Probe {
    type State = ProbeState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.0.set(self.0.get() + 1);
        ProbeState
    }
}

struct ProbeState;

impl ViewState<Probe> for ProbeState {
    fn build(&self, _view: &Probe, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(10.0, 10.0)
    }
}

/// A page's own element state survives a switch away and back: every page of
/// the view stays mounted, the one scrolled away included, so `create_state`
/// runs once across the round trip.
#[test]
fn an_inactive_tabs_state_survives_switching_away_and_back() {
    let created = Rc::new(Cell::new(0_u32));
    let created_for_tab_0 = Rc::clone(&created);

    let controller = TabController::new(2, 0);
    let view = TabBarView::new(vec![
        Probe(created_for_tab_0).into_view().boxed(),
        SizedBox::new(10.0, 10.0).into_view().boxed(),
    ])
    .controller(controller.clone());

    let mut t = Tester::mount_in(view, window());
    assert_eq!(
        created.get(),
        1,
        "tab 0's Probe must have been created once"
    );

    controller.set_index(1).expect("no build is running");
    t.pump();
    controller.set_index(0).expect("no build is running");
    t.pump();

    assert_eq!(
        created.get(),
        1,
        "switching away to tab 1 and back to tab 0 must not recreate tab 0's Probe state"
    );
    t.finish();
}

const WIDTH: f64 = 400.0;

/// The square window every view here fills.
fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(400, 400))
}

/// A four-tab bar over a four-page view sharing `controller`, 400 px wide;
/// the pages span y 48..400.
fn mount_tabs_over_pages(controller: &TabController) -> Tester {
    Tester::mount_in(tabs_tree(controller, true), window())
}

/// The bar, and the view when `with_view`, over `controller`.
fn tabs_tree(controller: &TabController, with_view: bool) -> Theme {
    let pages = (0..4)
        .map(|_| SizedBox::expand().into_view().boxed())
        .collect();
    let mut column = vec![
        TabBar::secondary(crate::tabs::four_tabs())
            .controller(controller.clone())
            .boxed(),
    ];
    if with_view {
        column.push(Expanded::new(TabBarView::new(pages).controller(controller.clone())).boxed());
    }
    Theme::new(ThemeData::light(), Column::new(column))
}

/// `count` pages that fill the view.
fn pages(count: usize) -> Vec<BoxedView> {
    (0..count)
        .map(|_| SizedBox::expand().into_view().boxed())
        .collect()
}

/// How many pagers are laid out: each lays out one viewport.
fn pagers(t: &mut Tester) -> usize {
    t.frame().render_all::<RenderViewport>().len()
}

/// The one touch contact of the tests.
fn finger() -> HeldPointer {
    HeldPointer::touch()
}

/// Drags at height `y` leftward from x 350 by `distance` px without releasing.
fn drag_left_at(t: &mut Tester, y: f64, distance: f64) {
    let start = 350.0;
    // Past the touch slop first, then back onto the exact track, so the
    // pages move by exactly the finger's travel from `start`.
    finger().play(
        t,
        finger()
            .path(LogicalPoint::new(start, y))
            .down()
            .move_to(LogicalPoint::new(start - 40.0, y), FRAME)
            .move_to(LogicalPoint::new(start - distance, y), FRAME),
    );
    t.pump();
}

/// Drags the pages leftward by `distance` px without releasing.
fn drag_left(t: &mut Tester, distance: f64) {
    drag_left_at(t, 200.0, distance);
}

/// The held contact lifts where it is.
fn release(t: &mut Tester) {
    finger().release(t);
}

/// Dragging the view a quarter page moves the position a quarter tab and the
/// linear indicator with it, while the unreleased drag leaves `index` alone.
/// Reduced motion does not hold the finger back: a drag is direct
/// manipulation, not animation.
#[test]
fn a_drag_moves_the_position_and_indicator_but_not_the_index() {
    for preference in [MotionOverride::Full, MotionOverride::Reduce] {
        let controller = TabController::new(4, 0);
        let mut t = mount_tabs_over_pages(&controller);
        t.platform().set_motion(preference);
        t.pump();

        drag_left(&mut t, WIDTH / 4.0);

        let position = controller.position().value();
        assert!(
            (position - 0.25).abs() < 1e-9,
            "a quarter-page drag is a quarter tab under {preference:?}, got {position}"
        );
        let tab = WIDTH / 4.0;
        let (left, right) = crate::tabs::painted_indicator(&mut t);
        assert!(
            (left - 0.25 * tab).abs() < 1e-9 && (right - 1.25 * tab).abs() < 1e-9,
            "the linear indicator is a quarter tab along under {preference:?}: {left}..{right}"
        );
        assert_eq!(controller.index(), 0, "an unreleased drag does not commit");
        release(&mut t);
        t.finish();
    }
}

/// Releasing a drag past half a page lets the pager settle on the next page,
/// and only then does `index` commit to it.
#[test]
fn a_released_drag_commits_the_page_it_settles_on() {
    let controller = TabController::new(4, 0);
    let mut t = mount_tabs_over_pages(&controller);

    drag_left(&mut t, 0.75 * WIDTH);
    assert_eq!(controller.index(), 0, "still dragging");
    release(&mut t);
    t.settle();

    assert_eq!(
        controller.position().value(),
        1.0,
        "the pager rests on page 1"
    );
    assert_eq!(controller.index(), 1, "the settled page commits");
    assert_eq!(controller.previous_index(), 0);
    t.finish();
}

/// A jump while the controller's own animation runs the pager stops that run
/// synchronously; the stop must not commit the page the run was interrupted
/// on over the index the jump just committed.
#[test]
fn a_jump_during_a_tab_animation_keeps_the_jumped_index() {
    let controller = TabController::new(4, 0);
    let mut t = mount_tabs_over_pages(&controller);

    controller.animate_to(3).expect("no build is running");
    t.pump();
    t.pump_for(Duration::from_millis(150));
    // Far enough along that the interrupted page rounds away from the jump's.
    let mid_run = controller.position().value();
    assert!(
        mid_run > 0.75 && mid_run < 3.0,
        "the run is under way: {mid_run}"
    );

    controller.set_index(0).expect("no build is running");
    assert_eq!(controller.index(), 0, "the jump's index survives the stop");
    t.settle();
    assert_eq!(controller.index(), 0);
    assert_eq!(
        controller.position().value(),
        0.0,
        "the pager rests on the jump"
    );
    t.finish();
}

/// A controller drives at most one `TabBarView`: a second view on it is
/// refused (its build fails into an error view) and the first keeps the
/// position.
#[test]
fn a_second_view_on_one_controller_is_refused() {
    let controller = TabController::new(2, 0);
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            Column::new(vec![
                Expanded::new(TabBarView::new(pages(2)).controller(controller.clone())).boxed(),
                Expanded::new(TabBarView::new(pages(2)).controller(controller.clone())).boxed(),
            ]),
        ),
        window(),
    );
    assert_eq!(pagers(&mut t), 1, "only the first view mounts a pager");

    // The first view, at the top, still drives the position.
    drag_left_at(&mut t, 100.0, WIDTH / 4.0);
    let position = controller.position().value();
    assert!(
        (position - 0.25).abs() < 1e-9,
        "the first view's drag moves the position, got {position}"
    );
    release(&mut t);
    t.finish();
}

/// Removing the view while the controller animates a tab change keeps the
/// committed target: tearing the pager down stops its run, and that stop is
/// not the user settling a page.
#[test]
fn unmounting_the_view_mid_animation_keeps_the_committed_index() {
    let controller = TabController::new(4, 0);
    let mut t = mount_tabs_over_pages(&controller);

    controller.animate_to(3).expect("no build is running");
    t.pump();
    t.pump_for(Duration::from_millis(150));
    let mid_run = controller.position().value();
    assert!(mid_run > 0.5 && mid_run < 2.5, "mid-run: {mid_run}");

    t.replace_root(tabs_tree(&controller, false));

    assert_eq!(controller.index(), 3, "the target survives the teardown");
    assert_eq!(controller.position().value(), 3.0);
    t.finish();
}

/// Removing the view while the user is dragging it ends the drag because the
/// pager is leaving; the page it was dragged to is not a settled choice.
#[test]
fn unmounting_the_view_mid_drag_keeps_the_index() {
    let controller = TabController::new(4, 0);
    let mut t = mount_tabs_over_pages(&controller);

    drag_left(&mut t, 0.75 * WIDTH);
    assert_eq!(controller.index(), 0, "still dragging");

    t.replace_root(tabs_tree(&controller, false));

    assert_eq!(controller.index(), 0, "the teardown commits nothing");
    assert_eq!(controller.position().value(), 0.0);
    release(&mut t);
    t.finish();
}

/// A second view refused by an attached controller leaves the holder's
/// motion policy alone. The refused view sits under a `MediaQuery` of its own
/// that reduces motion, as an application scopes a policy to one subtree.
#[test]
fn a_refused_view_does_not_change_the_holders_motion_policy() {
    let controller = TabController::new(4, 0);
    let reduced = MediaQueryData {
        motion: MotionPolicy::Reduce,
        ..MediaQueryData::default()
    };
    let mut t = Tester::mount_in(
        Column::new(vec![
            Expanded::new(TabBarView::new(pages(4)).controller(controller.clone())).boxed(),
            Expanded::new(MediaQuery::new(
                reduced,
                TabBarView::new(pages(4)).controller(controller.clone()),
            ))
            .boxed(),
        ]),
        window(),
    );

    controller.animate_to(2).expect("no build is running");
    t.pump();
    t.pump();

    assert!(
        controller.position().value() < 2.0,
        "the holder's full motion still animates, got {}",
        controller.position().value()
    );
    t.finish();
}

/// A view updated into a children mismatch fails its build; it must give its
/// claim back so a correct view can take the controller.
#[test]
fn an_updated_view_that_fails_releases_its_claim() {
    let controller = TabController::new(4, 0);
    let tree = |first: usize, second: bool| {
        let other: BoxedView = if second {
            TabBarView::new(pages(4))
                .controller(controller.clone())
                .into_view()
                .boxed()
        } else {
            SizedBox::shrink().into_view().boxed()
        };
        Column::new(vec![
            Expanded::new(TabBarView::new(pages(first)).controller(controller.clone())).boxed(),
            Expanded::new(other).boxed(),
        ])
    };
    let mut t = Tester::mount_in(tree(4, false), window());

    t.replace_root(tree(3, true));
    t.pump();

    assert_eq!(
        pagers(&mut t),
        1,
        "the correct view took over the controller"
    );
    t.finish();
}

/// A precise wheel or touchpad pulse scrolls the pages by an arbitrary
/// offset and ends without paging physics; the controller commits the page
/// nearest to where the pulse left the pager (a pulse short of half a page
/// stays, one past half a page moves on) and the view settles onto it, so the
/// position agrees with the index.
#[test]
fn a_wheel_pulse_settles_onto_the_committed_page() {
    for (pages, settled) in [(0.25, 0), (0.6, 1)] {
        let controller = TabController::new(4, 0);
        let mut t = mount_tabs_over_pages(&controller);

        t.perform(
            &Gesture::new()
                .wheel(Wheel::at(LogicalPoint::new(200.0, 200.0)).scroll(pages * WIDTH, 0.0))
                .build(),
        );
        t.settle();

        assert_eq!(
            controller.index(),
            settled,
            "a pulse of {pages} page commits the nearest page"
        );
        let position = controller.position().value();
        assert!(
            (position - settled as f64).abs() < 1e-6,
            "a pulse of {pages} page rests on page {settled}, got {position}"
        );
        t.finish();
    }
}

/// A custom curve the motion core refuses must not strand an attached pager
/// on its old page.
#[test]
fn a_refused_curve_still_moves_an_attached_pager() {
    let controller = TabController::new(4, 0).with_motion(MotionSpec::Curve {
        duration: Duration::from_millis(300),
        curve: SharedCurve::new(crate::tabs::VerticalStart),
    });
    let mut t = mount_tabs_over_pages(&controller);

    controller.animate_to(2).expect("no build is running");
    t.pump();
    t.pump();

    assert_eq!(controller.position().value(), 2.0);
    t.finish();
}

/// A pager whose viewport collapsed to nothing moves its page without
/// publishing pixels; position observers still hear the change.
#[test]
fn a_page_change_in_a_collapsed_viewport_reaches_position_observers() {
    use flui_sdk::foundation::Listenable as _;
    use flui_sdk::painting::Alignment;
    use flui_sdk::widgets::Align;

    let controller = TabController::new(4, 0);
    let tree = |width: f64| {
        Align::new(Alignment::TOP_LEFT).child(
            SizedBox::new(width, 100.0)
                .child(TabBarView::new(pages(4)).controller(controller.clone())),
        )
    };
    let mut t = Tester::mount_in(tree(300.0), window());
    t.replace_root(tree(0.0));

    let heard = Rc::new(Cell::new(0));
    let counter = Rc::clone(&heard);
    let _listening = controller
        .position()
        .listen(Rc::new(move || counter.set(counter.get() + 1)));
    controller.set_index(2).expect("no build is running");

    assert_eq!(controller.position().value(), 2.0);
    assert!(heard.get() >= 1, "the position change was published");
    t.finish();
}

/// A tab change on an attached view settles on the next frame under reduced
/// motion, as the owned position does; under full motion it is still on its
/// way.
#[test]
fn reduced_motion_settles_an_attached_view_on_the_first_frame() {
    for (preference, settled) in [
        (MotionOverride::Full, false),
        (MotionOverride::Reduce, true),
    ] {
        let controller = TabController::new(4, 0);
        let mut t = mount_tabs_over_pages(&controller);
        t.platform().set_motion(preference);
        t.pump();

        controller.animate_to(2).expect("no build is running");
        t.pump();
        t.pump();

        assert_eq!(
            controller.position().value() == 2.0,
            settled,
            "position {} under {preference:?}",
            controller.position().value()
        );
        t.finish();
    }
}

/// A view whose children do not match the controller fails its build without
/// claiming the controller, so a correct view on it still mounts.
#[test]
fn a_failed_view_does_not_claim_the_controller() {
    let controller = TabController::new(2, 0);
    let mut t = Tester::mount_in(
        Column::new(vec![
            Expanded::new(TabBarView::new(pages(3)).controller(controller.clone())).boxed(),
            Expanded::new(TabBarView::new(pages(2)).controller(controller)).boxed(),
        ]),
        window(),
    );

    assert_eq!(pagers(&mut t), 1, "the matching view mounts its pager");
    t.finish();
}

/// A view removed from a controller and mounted on it again commits a
/// released drag: the leaving of the first view's pager does not carry over
/// to the next view's.
#[test]
fn a_view_mounted_again_commits_a_released_drag() {
    let controller = TabController::new(4, 0);
    let mut t = mount_tabs_over_pages(&controller);

    t.replace_root(tabs_tree(&controller, false));
    t.replace_root(tabs_tree(&controller, true));

    drag_left(&mut t, 0.75 * WIDTH);
    assert_eq!(controller.index(), 0, "still dragging");
    release(&mut t);
    t.settle();

    assert_eq!(
        controller.position().value(),
        1.0,
        "the pager rests on page 1"
    );
    assert_eq!(
        controller.index(),
        1,
        "the second view's settled page commits"
    );
    t.finish();
}

/// Sweeps the held finger left over 0.45 of the pages as it moves, and lifts it.
fn fling_to_the_next_page(t: &mut Tester) {
    let at = |x| LogicalPoint::new(x, 200.0);
    finger().press(t, at(350.0));
    finger().sweep(t, &[at(310.0), at(250.0), at(170.0)]);
    finger().release(t);
}

/// A finger that catches the pages on their way holds them where they are, and no tab is selected
/// before it lifts.
///
/// Red-check: take pages a finger holds for pages at rest.
/// ```diff
/// src/tab_controller.rs
/// -        !position.is_scrolling() && !position.is_held()
/// +        !position.is_scrolling()
/// ```
#[test]
fn a_finger_that_catches_the_pages_holds_them() {
    let controller = TabController::new(4, 0);
    let mut t = mount_tabs_over_pages(&controller);
    fling_to_the_next_page(&mut t);
    t.pump_for(Duration::from_millis(48));

    finger().press(&mut t, LogicalPoint::new(200.0, 200.0));
    t.pump();
    let caught = controller.position().value();
    assert!(caught > 0.5 && caught < 0.99, "caught at {caught}");
    t.pump_for(Duration::from_millis(300));
    assert_eq!(
        controller.position().value(),
        caught,
        "the finger holds them"
    );
    assert_eq!(controller.index(), 0, "and nothing is selected yet");

    release(&mut t);
    t.settle();
    assert_eq!(controller.position().value(), 1.0);
    assert_eq!(controller.index(), 1);
    t.finish();
}

/// The selected tab brings its pages back from where a finger sent them.
///
/// Red-check: change nothing where the tab is selected already.
/// ```diff
/// src/tabs.rs
/// -                let _ = tap_controller.go_to(index);
/// +                let _ = tap_controller.animate_to(index);
/// ```
#[test]
fn a_tap_on_the_selected_tab_brings_its_pages_back() {
    let controller = TabController::new(4, 0);
    let mut t = mount_tabs_over_pages(&controller);
    fling_to_the_next_page(&mut t);
    t.tap(&find::text("One"));
    t.settle();
    assert_eq!(controller.position().value(), 0.0);
    assert_eq!(controller.index(), 0);
    t.finish();
}

/// A key that turns a page selects its tab once the page rests, as a finger does.
///
/// Red-check: select nothing where the pages rest.
/// ```diff
/// src/tab_controller.rs
/// -        let committed = self.commit(settled);
/// +        let committed = false;
/// ```
#[test]
fn a_key_that_turns_a_page_selects_its_tab() {
    let controller = TabController::new(4, 0);
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            TabBarView::new(
                (0..4)
                    .map(|page| {
                        Focus::new(SizedBox::expand())
                            .autofocus(page == 0)
                            .include_semantics(false)
                            .boxed()
                    })
                    .collect(),
            )
            .controller(controller.clone()),
        ),
        window(),
    );
    let told = Rc::new(Cell::new(0));
    let _listening = controller.listen({
        let told = Rc::clone(&told);
        move || told.set(told.get() + 1)
    });
    for (key, index) in [("PageDown", 1), ("ArrowRight", 2), ("PageUp", 1)] {
        t.press_keys(&[key]);
        t.settle();
        assert_eq!(controller.index(), index, "after {key}");
        assert_eq!(controller.position().value(), index as f64, "after {key}");
    }
    assert_eq!(told.get(), 3, "each selection is told once");
    t.finish();
}
