//! A `PageView` whose pages change in number or whose size goes away stays on a page: under way,
//! at rest at the end of its range, and squeezed to nothing.

use std::rc::Rc;
use std::time::Duration;

use flui_animation::{SharedCurve, curves};
use flui_foundation::geometry::Size;
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalPoint;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{HeldPointer, Role, Tester, find, matcher::exists};
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    AnchorSnap, Center, ColoredBox, PageController, PageView, ScrollController, ScrollView,
    SingleChildScrollView, SizedBox, ViewportFraction,
};

use crate::common::{LaidOut, lay_out, pager_alternatives, tight};

const WINDOW: f64 = 400.0;
const TURN: Duration = Duration::from_millis(200);

/// An unpadded pager `width` wide of `count` pages.
fn pager(controller: &PageController, count: u8, width: f64) -> impl View + use<> {
    let page = |index| {
        let color = Color::rgb(30 * index, 20, 30);
        ColoredBox::new(color).into_view().boxed()
    };
    let pages: Vec<BoxedView> = (0..count).map(page).collect();
    let pager = PageView::new(pager_alternatives(), pages)
        .controller(controller.clone())
        .pad_ends(false);
    let pager = Center::new().child(SizedBox::new(width, WINDOW).child(pager));
    Constrain::tight(Size::new(WINDOW, WINDOW)).child(pager)
}

fn on(page: usize, fraction: f64) -> PageController {
    let fraction = ViewportFraction::try_new(fraction).expect("a positive share");
    PageController::with_params(page, fraction)
}

fn ease() -> SharedCurve {
    SharedCurve::new(curves::EASE_IN_OUT)
}

/// The turns the pager offers to assistive technology.
fn turns(laid: &LaidOut) -> Vec<String> {
    let tree = laid.a11y_tree().expect("published semantics");
    tree.nodes()
        .flat_map(|node| node.raw().custom_actions().to_vec())
        .map(|action| action.description)
        .collect()
}

fn pixels(controller: &PageController) -> f64 {
    controller.position().extents_snapshot().pixels
}

/// The end of two pages, each eight tenths of the window, is 240; the second page is at 320.
///
/// Red-check: let a leaf at rest stay where new extents leave it.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -        if leaves_it == Some(true) && is_free() {
/// +        if leaves_it == Some(false) && is_free() {
/// ```
#[test]
fn a_pager_at_its_end_comes_to_rest_on_a_page_as_more_come() {
    let controller = on(1, 0.8);
    let mut t = Tester::mount(pager(&controller, 2, WINDOW));
    t.settle();
    assert_eq!(pixels(&controller), 240.0, "premise: it rests at the end");
    t.replace_root(pager(&controller, 3, WINDOW));
    t.settle();
    assert_eq!(pixels(&controller), 320.0);
    assert_eq!(controller.page(), Some(1.0));
    t.finish();
}

/// An offset the application chose between two pages is not the pager's to change.
///
/// Red-check: settle a leaf wherever it stood.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -            failure.contain(|| is_on_target(old, &before.metrics) && !is_on_target(&new, now));
/// +            failure.contain(|| !is_on_target(&new, now));
/// ```
#[test]
fn a_pager_put_between_pages_stays_there_as_more_come() {
    let controller = on(0, 0.8);
    let mut t = Tester::mount(pager(&controller, 2, WINDOW));
    t.settle();
    let scroll = controller.scroll_controller();
    scroll.jump_to(100.0).expect("no build runs");
    t.settle();
    // Also through a time with no room at all.
    for (count, width) in [(3, WINDOW), (3, 0.0), (4, WINDOW)] {
        t.replace_root(pager(&controller, count, width));
        t.settle();
        let place = if width > 0.0 { 100.0 } else { 0.0 };
        assert_eq!(pixels(&controller), place, "{count} pages, {width} wide");
    }
    t.finish();
}

/// Anchors that change with the content, and a list turned around as it grows, leave none of them
/// behind: where the list stood is judged by the anchors it stood under.
///
/// Red-check: judge it by the anchors there are now.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -            failure.contain(|| is_on_target(old, &before.metrics) && !is_on_target(&new, now));
/// +            failure.contain(|| is_on_target(&new, &before.metrics) && !is_on_target(&new, now));
/// ```
/// Red-check: forget it as the scroll view is given another configuration.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -            successor.told.set(self.told.take());
/// +            successor.told.set(None);
/// ```
#[test]
fn a_list_at_its_last_anchor_goes_to_one_of_the_anchors_of_its_new_content() {
    for turns_around in [false, true] {
        let controller = ScrollController::new();
        let list = |last: f64, reversed| {
            let anchors = AnchorSnap::try_new([0.0, 500.0, last]).expect("finite anchors");
            let list = SingleChildScrollView::new()
                .controller(controller.clone())
                .reverse(reversed)
                .snap_policy(Rc::new(anchors))
                .child(SizedBox::new(WINDOW, WINDOW + last));
            Constrain::tight(Size::new(WINDOW, WINDOW)).child(list)
        };
        let mut t = Tester::mount(list(600.0, false));
        controller.jump_to(600.0).expect("no build runs");
        t.settle();
        t.replace_root(list(900.0, turns_around));
        t.settle();
        assert_eq!(controller.pixels(), 500.0, "turned around: {turns_around}");
        t.finish();
    }
}

/// A turn, and the settle of a drag let go, end on the page they went to once the pager has the room.
///
/// Red-check: end a turn where the content ended as it began.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -                    asked,
/// +                    target,
/// ```
/// Red-check: the same for the settle of a drag.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -                        target: if aim.is_finite() { aim } else { target },
/// +                        target,
/// ```
#[test]
fn a_pager_on_its_way_to_the_last_page_goes_on_to_it_as_more_come() {
    for dragged in [false, true] {
        let controller = on(0, 0.8);
        let mut t = Tester::mount(pager(&controller, 2, WINDOW));
        t.settle();
        if dragged {
            let finger = HeldPointer::touch();
            let at = |x| LogicalPoint::new(x, 100.0);
            finger.press(&mut t, at(300.0));
            finger.sweep(&mut t, &[at(270.0), at(200.0), at(110.0)]);
            t.pump_for(Duration::from_millis(300));
            finger.release(&mut t);
        } else {
            let turned = controller.animate_to_page(1, TURN, ease());
            turned.expect("no build runs");
        }
        t.pump_for(Duration::from_millis(48));
        let shown = pixels(&controller);
        assert!(shown > 0.0 && shown < 240.0, "premise: at {shown}");
        t.replace_root(pager(&controller, 3, WINDOW));
        t.settle();
        assert_eq!(pixels(&controller), 320.0, "dragged {dragged}");
        t.finish();
    }
}

/// Red-check: answer with the page asked for.
/// ```diff
/// src/scroll/page_view.rs
/// -                    .map_or(cached, |pages| pages.shown(cached, fraction)),
/// +                    .map_or(cached, |_pages| cached),
/// ```
#[test]
fn a_pager_squeezed_to_nothing_turns_no_further_than_its_last_page() {
    // Three pages of eight tenths end at 1.75 pages, and two of a quarter have nowhere to go.
    for (fraction, count, last) in [(1.0, 3, 2.0), (0.8, 3, 2.0), (0.25, 2, 0.0)] {
        let controller = on(0, fraction);
        let mut t = Tester::mount(pager(&controller, count, WINDOW));
        t.settle();
        t.replace_root(pager(&controller, count, 0.0));
        t.settle();
        for _ in 0..4 {
            controller.next_page(TURN, ease()).expect("no build runs");
        }
        assert_eq!(controller.page(), Some(last), "{fraction}: squeezed");
        t.replace_root(pager(&controller, count, 200.0));
        t.settle();
        assert_eq!(controller.page(), Some(last), "{fraction}: open again");
        let extents = controller.position().extents_snapshot();
        assert_eq!(extents.pixels, extents.max_scroll_extent, "{fraction}");
        t.finish();
    }
}

/// Red-check: keep the offer the last scroll made.
/// ```diff
/// src/scroll/page_view.rs
/// -        self.turns_moved();
/// +        let _ = Self::turns_moved;
/// ```
#[test]
fn the_turns_offered_follow_the_pages_a_pager_has() {
    let controller = on(1, 1.0);
    let mut laid = lay_out(pager(&controller, 2, WINDOW), tight(WINDOW, WINDOW));
    laid.enable_semantics();
    laid.tick();
    for (count, width, expected) in [
        (3, WINDOW, &["Previous page", "Next page"][..]),
        (2, WINDOW, &["Previous page"][..]),
        (2, 0.0, &["Previous page"][..]),
        (3, 0.0, &["Previous page", "Next page"][..]),
    ] {
        laid.pump_widget(pager(&controller, count, width));
        laid.tick();
        assert_eq!(turns(&laid), expected, "with {count} pages, {width} wide");
    }
}

/// The button that opens a pager's menu shows while the keyboard is used, and a finger that lands
/// above or below it turns the page.
///
/// Red-check: let the button take the whole side.
/// ```diff
/// src/interaction/gesture_alternatives.rs
/// -            let trailing = Positioned::directional(Center::new().child(control))
/// +            let trailing = Positioned::directional(control)
/// ```
#[test]
fn a_finger_beside_the_menu_button_of_a_pager_turns_the_page() {
    let controller = on(0, 1.0);
    let mut t = Tester::mount(pager(&controller, 3, WINDOW));
    t.press_keys(&["Tab"]);
    t.settle();
    let button = t.rect(&find::role(Role::Button));
    assert!(
        button.height >= 44.0 && button.height < 100.0,
        "premise: the button shows, {button:?}"
    );
    for y in [20.0, 380.0] {
        controller.jump_to_page(0).expect("no build runs");
        t.settle();
        t.press_keys(&["Shift+Tab", "Tab"]);
        t.settle();
        let finger = HeldPointer::touch();
        let at = |x| LogicalPoint::new(x, y);
        finger.press(&mut t, at(390.0));
        finger.sweep(&mut t, &[at(350.0), at(250.0), at(130.0)]);
        t.pump_for(Duration::from_millis(300));
        finger.release(&mut t);
        t.settle();
        assert_eq!(controller.page(), Some(1.0), "from {y}");
    }
    t.finish();
}

/// Red-check: keep a turn made without room to the pager.
/// ```diff
/// src/scroll/scroll_controller.rs
/// -            self.writer.notify();
/// +            let _ = &self.writer;
/// ```
#[test]
fn a_turn_of_a_pager_squeezed_to_nothing_changes_the_turns_it_offers() {
    let controller = on(0, 1.0);
    let mut laid = lay_out(pager(&controller, 3, 0.0), tight(WINDOW, WINDOW));
    laid.enable_semantics();
    laid.tick();
    assert_eq!(turns(&laid), ["Next page"]);
    for _ in 0..3 {
        controller.next_page(TURN, ease()).expect("no build runs");
    }
    laid.tick();
    assert_eq!(turns(&laid), ["Previous page"]);
    // A turn past the last page asked for none.
    laid.pump_widget(pager(&controller, 5, 0.0));
    laid.tick();
    assert_eq!(controller.page(), Some(2.0));
    assert_eq!(turns(&laid), ["Previous page", "Next page"]);
}

/// Red-check: leave who follows the pager with the page it was over.
/// ```diff
/// src/scroll/scroll_owner.rs
/// -                failure.contain(|| self.writer().notify());
/// +                let _ = self.writer();
/// ```
#[test]
fn a_pager_squeezed_to_nothing_as_it_turns_says_the_page_it_turns_to() {
    let controller = on(0, 1.0);
    let mut t = Tester::mount(pager(&controller, 3, WINDOW));
    t.settle();
    controller
        .animate_to_page(1, TURN, ease())
        .expect("no build runs");
    t.pump_for(Duration::from_millis(48));
    t.expect(&find::text("Page 1 of 3"), exists());
    t.replace_root(pager(&controller, 3, 0.0));
    t.settle();
    assert_eq!(controller.page(), Some(1.0));
    t.expect(&find::text("Page 2 of 3"), exists());
    t.replace_root(pager(&controller, 3, WINDOW));
    t.settle();
    t.finish();
}
