//! [`ListWheelScrollView`]: every scroll rests on an item, the wheel keeps its item when the data
//! changes under it, and the application hears of each selected item once (ADR-0544 §3, §4).

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use crate::common::{LaidOut, lay_out, tight};
use flui_animation::{MotionOverride, SharedCurve, curves};
use flui_foundation::geometry::{Axis, Size};
use flui_foundation::{TextDirection, ValueKey, ViewKey as _};
use flui_interaction::focus::FocusNode;
use flui_objects::{WheelItemExtent, WheelShape};
use flui_painting::DrawOp;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::ActionSequence;
use flui_protocol::locator::Locator;
use flui_protocol::wire::{self, ActionName};
use flui_testing::a11y::{Action, ActionData, ActionRequest, NodeId, Role, TreeId};
use flui_testing::fixture::Constrain;
use flui_testing::scenario::gesture::{Gesture, Keys, Wheel};
use flui_testing::scenario::{FRAME, Find, HeldPointer, Tester, find, matcher};
use flui_view::prelude::*;
use flui_view::{BuildContext, IntoView};
use flui_widgets::{
    ActionOutcome, BouncingScrollPhysics, Column, Directionality, Focus, GestureDetector,
    ListWheelController, ListWheelScrollView, Semantics, SizedBox, Text,
};

/// The length of the viewport along the axis, and across it.
const VIEW: f64 = 216.0;
const ITEM: f64 = 32.0;

fn pt(x: f64, y: f64) -> LogicalPoint {
    LogicalPoint::new(x, y)
}

/// A wheel of `count` numbered items of `extent` on `controller`.
fn wheel(controller: &ListWheelController, count: usize, extent: f64) -> ListWheelScrollView {
    ListWheelScrollView::builder(count, extent, named).controller(controller.clone())
}

/// Item `index`, named so that [`stands_at`] finds it.
fn named(index: usize) -> impl IntoView {
    Text::new(format!("item {index}"))
}

fn root(view: impl IntoView) -> Constrain {
    Constrain::tight(Size::new(VIEW, VIEW)).child(view)
}

fn mount(view: impl IntoView) -> Tester {
    Tester::mount(root(view))
}

fn show(t: &mut Tester, view: impl IntoView) {
    t.replace_root(root(view));
    t.pump();
}

/// How far item `index` stands from the middle of the view.
fn off_centre(t: &mut Tester, index: usize) -> f64 {
    let rect = t.rect(&find::text(format!("item {index}")));
    rect.y + (rect.height - VIEW) / 2.0
}

/// The wheel rests with item `index` selected.
#[track_caller]
fn rests_on(t: &mut Tester, controller: &ListWheelController, index: usize) {
    assert_eq!(controller.selected_item(), Some(index));
    let off = off_centre(t, index);
    assert!(off.abs() < 0.5, "item {index} stands {off} px off");
}

fn notch() -> ActionSequence {
    Gesture::new()
        .wheel(Wheel::at(pt(100.0, 100.0)).notched().scroll(0.0, 100.0))
        .build()
}

fn key(key: &str) -> ActionSequence {
    Gesture::new().keys(Keys::new().down(key).up(key)).build()
}

fn fling(t: &mut Tester, speed: f64) {
    let step = speed * FRAME.as_secs_f64();
    let finger = HeldPointer::touch();
    finger.press(t, pt(100.0, 200.0));
    let points: Vec<_> = (1..=4)
        .map(|frame| pt(100.0, 200.0 - step * f64::from(frame)))
        .collect();
    finger.flick(t, &points);
}

const LONG: Duration = Duration::from_secs(4);

fn turn(controller: &ListWheelController, item: usize) {
    controller
        .animate_to_item(
            item,
            Duration::from_millis(400),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build runs");
}

#[test]
fn a_wheel_opens_on_its_item_and_goes_where_it_is_told() {
    let controller = ListWheelController::with_initial_item(7);
    assert_eq!(controller.selected_item(), None, "no wheel is mounted");
    let mut t = mount(wheel(&controller, 60, ITEM));
    rests_on(&mut t, &controller, 7);

    controller.jump_to_item(40).expect("no build runs");
    t.pump();
    rests_on(&mut t, &controller, 40);

    turn(&controller, 20);
    t.pump_for(Duration::from_millis(200));
    let midway = controller.selected_item().expect("it has items");
    assert!((21..40).contains(&midway), "it turns: {midway}");
    t.pump_for(LONG);
    rests_on(&mut t, &controller, 20);

    controller.jump_to_item(1000).expect("no build runs");
    t.pump();
    rests_on(&mut t, &controller, 59);
    t.finish();
}

#[test]
fn a_notch_an_arrow_and_a_fling_leave_a_wheel_on_an_item() {
    let controller = ListWheelController::new();
    let mut t = mount(wheel(&controller, 1000, ITEM).autofocus(true));
    t.pump();
    t.perform(&notch());
    t.pump_for(Duration::from_millis(200));
    rests_on(&mut t, &controller, 1);
    t.perform(&key("ArrowDown"));
    t.pump();
    rests_on(&mut t, &controller, 2);
    t.perform(&key("ArrowUp"));
    t.pump();
    rests_on(&mut t, &controller, 1);

    fling(&mut t, 2000.0);
    let let_go = controller.selected_item().expect("it has items");
    t.pump_for(LONG);
    let rested = controller.selected_item().expect("it has items");
    // 2000 px/s under a friction of 0.135 is 31 items.
    assert!(
        (let_go + 25..let_go + 38).contains(&rested),
        "{let_go} to {rested}"
    );
    rests_on(&mut t, &controller, rested);
    t.finish();
}

#[test]
fn a_wheel_slow_between_two_items_springs_to_the_nearer() {
    let controller = ListWheelController::with_initial_item(10);
    let mut t = mount(wheel(&controller, 60, ITEM));
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(100.0, 150.0));
    finger.move_to(&mut t, pt(100.0, 120.0));
    finger.move_to(&mut t, pt(100.0, 88.0));
    t.pump_for(Duration::from_millis(300));
    finger.release(&mut t);
    t.pump_for(LONG);
    let rested = controller.selected_item().expect("it has items");
    assert!((11..=12).contains(&rested), "{rested}");
    rests_on(&mut t, &controller, rested);
    t.finish();
}

/// What the wheel does while its extent changes.
#[derive(Debug, Clone, Copy)]
enum During {
    Rest,
    Notch,
    Turn,
    Fling,
    Drag,
}

#[test]
fn a_wheel_keeps_its_item_when_its_extent_changes() {
    for (during, looping) in [
        During::Rest,
        During::Notch,
        During::Turn,
        During::Fling,
        During::Drag,
    ]
    .into_iter()
    .flat_map(|during| [(during, false), (during, true)])
    {
        // The last items too: their offsets lie past the range of the old extent.
        let start = if matches!(during, During::Fling) {
            10
        } else {
            98
        };
        let controller = ListWheelController::with_initial_item(start);
        let mut t = mount(wheel(&controller, 100, ITEM).looping(looping));
        let finger = HeldPointer::touch();
        let expected = match during {
            During::Rest => Some(98),
            During::Notch => {
                t.perform(&notch());
                t.pump_for(Duration::from_millis(50));
                Some(99)
            }
            During::Turn => {
                turn(&controller, 60);
                t.pump_for(Duration::from_millis(100));
                Some(60)
            }
            During::Fling => {
                fling(&mut t, 1500.0);
                t.pump_for(Duration::from_millis(100));
                None
            }
            During::Drag => {
                finger.press(&mut t, pt(100.0, 60.0));
                finger.move_to(&mut t, pt(100.0, 90.0));
                finger.move_to(&mut t, pt(100.0, 135.0));
                None
            }
        };
        let before = controller.selected_item().expect("it has items");
        let off = off_centre(&mut t, before);
        show(&mut t, wheel(&controller, 100, 40.0).looping(looping));
        let after = controller.selected_item().expect("it has items");
        match during {
            During::Fling => {
                assert!(after > before + 5, "{before} to {after}");
                rests_on(&mut t, &controller, after);
            }
            During::Drag => {
                assert_eq!(after, before, "the item under the finger");
                let now = off_centre(&mut t, after);
                assert!(
                    off.abs() > 0.5 && now * off > 0.0,
                    "as far between two items: {off} then {now}"
                );
                finger.move_to(&mut t, pt(100.0, 175.0));
                assert_eq!(controller.selected_item(), Some(before - 1), "it drags on");
                finger.release(&mut t);
            }
            _ => rests_on(&mut t, &controller, expected.expect("it is known")),
        }
        t.pump_for(LONG);
        let rested = controller.selected_item().expect("it has items");
        if !matches!(during, During::Drag) {
            assert_eq!(
                rested, after,
                "{during:?}, looping {looping}: nothing moves it on"
            );
        }
        rests_on(&mut t, &controller, rested);
        t.finish();
    }
}

#[test]
fn a_motion_goes_on_where_the_change_leaves_its_item_its_place() {
    for looping in [false, true] {
        let controller = ListWheelController::with_initial_item(10);
        let view = |count| wheel(&controller, count, ITEM).looping(looping);
        let mut t = mount(view(100));
        turn(&controller, 20);
        t.pump_for(Duration::from_millis(100));
        let midway = controller.selected_item().expect("it has items");
        show(&mut t, view(200));
        assert!(
            (midway..20).contains(&controller.selected_item().expect("it has items")),
            "it is still on its way, looping {looping}"
        );
        t.pump_for(LONG);
        rests_on(&mut t, &controller, 20);
        t.finish();
    }
}

#[test]
fn a_wheel_whose_items_arrive_late_stands_on_its_initial_item() {
    let controller = ListWheelController::with_initial_item(5);
    let told = Rc::new(RefCell::new(Vec::new()));
    let view = |count| {
        let told = Rc::clone(&told);
        wheel(&controller, count, ITEM)
            .on_selected_item_changed(move |_ctx, item| told.borrow_mut().push(item))
    };
    let mut t = mount(view(0));
    assert_eq!(controller.selected_item(), None);
    show(&mut t, view(7));
    rests_on(&mut t, &controller, 5);

    show(&mut t, view(0));
    assert_eq!(controller.selected_item(), None);
    show(&mut t, view(7));
    rests_on(&mut t, &controller, 5);
    assert!(told.borrow().is_empty(), "it stood on 5 all along");

    show(&mut t, view(0));
    controller.jump_to_item(2).expect("no build runs");
    show(&mut t, view(7));
    rests_on(&mut t, &controller, 2);
    t.pump();
    assert_eq!(*told.borrow(), [2]);
    t.finish();
}

#[test]
fn a_wheel_that_loses_its_item_stands_on_its_last() {
    let controller = ListWheelController::with_initial_item(50);
    let mut t = mount(wheel(&controller, 100, ITEM));
    show(&mut t, wheel(&controller, 20, ITEM));
    rests_on(&mut t, &controller, 19);
    show(&mut t, wheel(&controller, 100, ITEM));
    rests_on(&mut t, &controller, 19);
    t.finish();
}

/// An item with a key of its own.
#[derive(Clone, StatelessView)]
struct Keyed {
    name: u32,
    #[view(key)]
    key: ValueKey<u32>,
}

impl StatelessView for Keyed {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        named(self.name as usize)
    }
}

/// A wheel over `names`, which finds them by their keys, or panics looking.
fn keyed(
    controller: &ListWheelController,
    names: &'static [u32],
    is_broken: bool,
) -> ListWheelScrollView {
    ListWheelScrollView::builder(names.len(), ITEM, move |index| Keyed {
        name: names[index],
        key: ValueKey::new(names[index]),
    })
    .controller(controller.clone())
    .find_index_by_key(move |key| {
        assert!(!is_broken, "the lookup fails");
        names
            .iter()
            .position(|name| ValueKey::new(*name).key_eq(key))
    })
}

#[test]
fn a_wheel_follows_its_items_key_when_the_order_changes() {
    let controller = ListWheelController::with_initial_item(1);
    let mut t = mount(keyed(&controller, &[0, 1, 2, 3], false));
    show(&mut t, keyed(&controller, &[3, 2, 0, 1], false));
    assert_eq!(controller.selected_item(), Some(3));
    assert!(
        off_centre(&mut t, 1).abs() < 0.5,
        "item 1 is still selected"
    );

    // Gone from the data: the wheel keeps the index.
    show(&mut t, keyed(&controller, &[3, 2, 0, 4], false));
    assert_eq!(controller.selected_item(), Some(3));
    show(&mut t, keyed(&controller, &[4, 3, 2, 0], true));
    assert_eq!(controller.selected_item(), Some(3), "no lookup answered");
    t.finish();
}

#[test]
fn a_wheel_reports_its_selected_item_once_per_change() {
    let controller = ListWheelController::new();
    let told = Rc::new(RefCell::new(Vec::new()));
    let view = |controller: &ListWheelController, count| {
        let told = Rc::clone(&told);
        wheel(controller, count, ITEM)
            .on_selected_item_changed(move |_ctx, item| told.borrow_mut().push(item))
    };
    let mut t = mount(view(&controller, 60));
    t.pump();
    assert!(told.borrow().is_empty(), "the application chose the first");
    controller.jump_to_item(3).expect("no build runs");
    assert!(told.borrow().is_empty(), "after the frame that shows it");
    t.pump();
    t.pump();
    assert_eq!(told.take(), [3]);

    turn(&controller, 9);
    t.pump_for(LONG);
    assert_eq!(told.take(), [4, 5, 6, 7, 8, 9]);

    show(&mut t, view(&controller, 5));
    t.pump();
    assert_eq!(told.take(), [4], "the last item left");

    let other = ListWheelController::with_initial_item(2);
    show(&mut t, view(&other, 5));
    t.pump();
    rests_on(&mut t, &other, 2);
    assert_eq!(told.take(), [2]);
    assert_eq!(controller.selected_item(), None, "it lost its wheel");
    t.finish();
}

#[test]
fn a_controller_takes_its_item_to_the_next_wheel() {
    let controller = ListWheelController::with_initial_item(4);
    let mut t = mount(wheel(&controller, 60, ITEM));
    controller.jump_to_item(30).expect("no build runs");
    t.pump();
    show(&mut t, SizedBox::new(10.0, 10.0));
    assert_eq!(controller.selected_item(), None);
    show(&mut t, wheel(&controller, 60, ITEM));
    rests_on(&mut t, &controller, 30);

    // Without the controller the wheel goes on from where it stands, a turn under way included.
    turn(&controller, 40);
    t.pump_for(Duration::from_millis(100));
    show(&mut t, ListWheelScrollView::builder(60, ITEM, named));
    assert_eq!(controller.selected_item(), None);
    t.pump_for(LONG);
    assert!(off_centre(&mut t, 40).abs() < 0.5);

    // It took the item it was heading for.
    show(&mut t, SizedBox::new(10.0, 10.0));
    show(&mut t, wheel(&controller, 60, ITEM));
    rests_on(&mut t, &controller, 40);
    t.finish();
}

/// Two wheels, one over the other, of items named `a …` and `b …`.
fn pair(upper: Option<&ListWheelController>, lower: Option<&ListWheelController>) -> Constrain {
    let half = |name: &'static str, controller: Option<&ListWheelController>| {
        let mut wheel = ListWheelScrollView::builder(60, ITEM, move |index| {
            Text::new(format!("{name} {index}"))
        });
        if let Some(controller) = controller {
            wheel = wheel.controller(controller.clone());
        }
        SizedBox::new(VIEW, VIEW / 2.0).child(wheel)
    };
    root(Column::new((half("a", upper), half("b", lower))))
}

/// How far `item` stands from the middle of the upper or the lower wheel of a [`pair`].
fn off_half(t: &mut Tester, item: &str, is_lower: bool) -> f64 {
    let rect = t.rect(&find::text(item));
    let middle = if is_lower { 0.75 * VIEW } else { 0.25 * VIEW };
    rect.y + rect.height / 2.0 - middle
}

#[test]
fn a_controller_moved_to_another_mounted_wheel_drives_that_one() {
    let first = ListWheelController::with_initial_item(10);
    let second = ListWheelController::with_initial_item(20);
    let mut t = Tester::mount(pair(Some(&first), Some(&second)));
    first.jump_to_item(12).expect("no build runs");
    second.jump_to_item(22).expect("no build runs");
    t.pump();

    // Swapped in one rebuild.
    t.replace_root(pair(Some(&second), Some(&first)));
    t.pump();
    assert!(off_half(&mut t, "a 22", false).abs() < 0.5);
    assert!(off_half(&mut t, "b 12", true).abs() < 0.5);
    second.jump_to_item(25).expect("no build runs");
    t.pump();
    assert!(off_half(&mut t, "a 25", false).abs() < 0.5);

    // Handed down, then up, past a wheel that is left with none.
    t.replace_root(pair(None, Some(&second)));
    t.pump();
    assert!(off_half(&mut t, "b 25", true).abs() < 0.5);
    t.replace_root(pair(Some(&second), None));
    t.pump();
    second.jump_to_item(5).expect("no build runs");
    t.pump();
    assert!(off_half(&mut t, "a 5", false).abs() < 0.5);
    assert!(off_half(&mut t, "b 25", true).abs() < 0.5);
    t.finish();
}

#[test]
fn a_wheel_under_reduced_motion_jumps() {
    let controller = ListWheelController::new();
    let mut t = mount(wheel(&controller, 60, ITEM));
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    turn(&controller, 20);
    t.pump();
    rests_on(&mut t, &controller, 20);
    t.finish();
}

/// Asks the controller for another item in its build.
#[derive(Clone, StatelessView)]
struct Moves {
    controller: ListWheelController,
    refused: Rc<Cell<Option<bool>>>,
}

impl StatelessView for Moves {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.refused
            .set(Some(self.controller.jump_to_item(3).is_err()));
        SizedBox::new(10.0, 10.0)
    }
}

#[test]
fn a_build_does_not_move_a_mounted_wheel() {
    let controller = ListWheelController::with_initial_item(12);
    let refused = Rc::new(Cell::new(None));
    let child = Moves {
        controller: controller.clone(),
        refused: Rc::clone(&refused),
    };
    let t = mount(
        ListWheelScrollView::builder(60, ITEM, move |_| child.clone())
            .controller(controller.clone()),
    );
    assert_eq!(refused.get(), Some(true));
    assert_eq!(controller.selected_item(), Some(12));
    t.finish();
}

#[test]
fn a_wheel_pulled_past_its_end_stays_pulled_when_its_extent_changes() {
    let controller = ListWheelController::new();
    let view =
        |extent| wheel(&controller, 60, extent).physics(Rc::new(BouncingScrollPhysics::new()));
    let mut t = mount(view(ITEM));
    let finger = HeldPointer::touch();
    finger.press(&mut t, pt(100.0, 60.0));
    finger.move_to(&mut t, pt(100.0, 90.0));
    finger.move_to(&mut t, pt(100.0, 150.0));
    let pulled = off_centre(&mut t, 0);
    assert!(pulled > 5.0, "the first item is pulled down: {pulled}");
    show(&mut t, view(40.0));
    let now = off_centre(&mut t, 0);
    assert!(now > 5.0, "{pulled} then {now}");
    finger.release(&mut t);
    t.pump_for(LONG);
    rests_on(&mut t, &controller, 0);
    t.finish();
}

#[test]
fn a_selected_item_the_data_loses_before_the_frame_is_not_told() {
    let controller = ListWheelController::new();
    let told = Rc::new(RefCell::new(Vec::new()));
    let view = |count| {
        let told = Rc::clone(&told);
        wheel(&controller, count, ITEM)
            .on_selected_item_changed(move |_ctx, item| told.borrow_mut().push(item))
    };
    let mut t = mount(view(60));
    controller.jump_to_item(50).expect("no build runs");
    show(&mut t, view(5));
    t.pump();
    assert_eq!(*told.borrow(), [4]);
    t.finish();
}

#[derive(Clone, StatelessView)]
struct Reads {
    controller: ListWheelController,
    seen: Rc<RefCell<Vec<Option<usize>>>>,
}

impl StatelessView for Reads {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.seen.borrow_mut().push(self.controller.selected_item());
        SizedBox::new(10.0, 10.0)
    }
}

#[test]
fn a_wheel_child_reads_the_selected_item_in_its_first_build() {
    let controller = ListWheelController::with_initial_item(12);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let child = Reads {
        controller: controller.clone(),
        seen: Rc::clone(&seen),
    };
    let t = mount(
        ListWheelScrollView::builder(60, ITEM, move |_| child.clone()).controller(controller),
    );
    assert_eq!(seen.borrow().first(), Some(&Some(12)));
    t.finish();
}

#[test]
fn a_tap_on_a_wheel_item_reaches_its_detector() {
    let controller = ListWheelController::with_initial_item(10);
    let taps = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&taps);
    let mut t = mount(
        ListWheelScrollView::builder(60, ITEM, move |index| {
            let heard = Rc::clone(&heard);
            GestureDetector::new()
                .on_tap(move |_| heard.borrow_mut().push(index))
                .child(named(index))
        })
        .controller(controller),
    );
    t.tap(&find::text("item 10"));
    t.tap(&find::text("item 12"));
    assert_eq!(*taps.borrow(), [10, 12]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "its detector stands alone, with no focus of its own",
    );
    t.finish();
}

#[test]
fn a_horizontal_wheel_turns_along_its_axis() {
    // Reversed in one direction of the text, as it is in the other.
    for (direction, is_reversed) in [(TextDirection::Ltr, true), (TextDirection::Rtl, false)] {
        let controller = ListWheelController::with_initial_item(10);
        let mut t = mount(Directionality::new(
            direction,
            wheel(&controller, 60, ITEM)
                .scroll_direction(Axis::Horizontal)
                .reverse(is_reversed),
        ));
        let finger = HeldPointer::touch();
        finger.press(&mut t, pt(60.0, 100.0));
        finger.move_to(&mut t, pt(90.0, 100.0));
        finger.move_to(&mut t, pt(150.0, 100.0));
        t.pump_for(Duration::from_millis(300));
        finger.release(&mut t);
        t.pump_for(LONG);
        let rested = controller.selected_item().expect("it has items");
        assert!(
            (12..=13).contains(&rested),
            "{direction:?}: a pull to the right brings later items: {rested}"
        );
        t.finish();
    }
}

#[test]
fn a_wheel_builds_what_is_in_sight() {
    let built = Rc::new(RefCell::new(std::collections::BTreeSet::new()));
    let record = Rc::clone(&built);
    let t = mount(
        ListWheelScrollView::builder(1_000_000, ITEM, move |index| {
            record.borrow_mut().insert(index);
            named(index)
        })
        .shape(WheelShape::default())
        .controller(ListWheelController::with_initial_item(500_000)),
    );
    let built = built.borrow().clone();
    assert!(built.len() <= 10, "{built:?}");
    assert!(built.contains(&500_000));
    t.finish();
}

#[test]
#[should_panic(expected = "a wheel's item extent is 0")]
fn an_extent_no_wheel_takes_is_refused_where_it_is_written() {
    assert!(WheelItemExtent::try_new(0.0).is_err());
    let _ = ListWheelScrollView::builder(3, 0.0, named);
}

#[test]
fn a_wheel_has_its_controller_back_when_the_one_after_it_leaves() {
    let controller = ListWheelController::with_initial_item(10);
    let mut t = Tester::mount(pair(Some(&controller), Some(&controller)));
    controller.jump_to_item(12).expect("no build runs");
    t.pump();
    assert!(off_half(&mut t, "a 10", false).abs() < 0.5);
    assert!(off_half(&mut t, "b 12", true).abs() < 0.5);
    t.replace_root(pair(Some(&controller), None));
    t.pump();
    assert_eq!(controller.selected_item(), Some(10));
    controller.jump_to_item(5).expect("no build runs");
    t.pump();
    assert!(off_half(&mut t, "a 5", false).abs() < 0.5);
    assert!(off_half(&mut t, "b 12", true).abs() < 0.5);
    t.finish();
}

#[test]
fn a_callback_that_moves_the_wheel_hears_of_it_after_the_next_frame() {
    let controller = ListWheelController::new();
    let told = Rc::new(RefCell::new(Vec::new()));
    let (heard, moves) = (Rc::clone(&told), controller.clone());
    let mut t = mount(
        wheel(&controller, 60, ITEM).on_selected_item_changed(move |_ctx, item| {
            heard.borrow_mut().push(item);
            if item == 20 {
                moves.jump_to_item(21).expect("no build runs");
            }
        }),
    );
    controller.jump_to_item(50).expect("no build runs");
    controller.jump_to_item(20).expect("no build runs");
    t.pump();
    assert_eq!(*told.borrow(), [20], "21 is not on the screen yet");
    t.pump();
    assert_eq!(*told.borrow(), [20, 21]);
    t.finish();
}

/// How far each copy of `item` in sight stands from the middle of the view, in order.
fn copies(t: &mut Tester, item: usize) -> Vec<f64> {
    let copy = || find::text(format!("item {item}"));
    let count = t.find_all(&copy().all()).len();
    let mut off: Vec<_> = (0..count)
        .map(|index| {
            let index = u32::try_from(index).expect("a few");
            let rect = t.rect(&copy().all().nth(index));
            rect.y + (rect.height - VIEW) / 2.0
        })
        .collect();
    off.sort_by(f64::total_cmp);
    off
}

/// The wheel stands with a copy of item `index` selected.
#[track_caller]
fn stands_on_copy(t: &mut Tester, controller: &ListWheelController, index: usize) {
    assert_eq!(controller.selected_item(), Some(index));
    let off = copies(t, index);
    assert!(
        off.iter().any(|off| off.abs() < 0.5),
        "item {index} stands {off:?} px off"
    );
}

#[test]
fn a_looping_wheel_scrolls_past_its_last_item_to_its_first() {
    let controller = ListWheelController::with_initial_item(58);
    let mut t = mount(wheel(&controller, 60, ITEM).looping(true).autofocus(true));
    t.pump();
    stands_on_copy(&mut t, &controller, 58);
    for expected in [59, 0, 1] {
        t.perform(&key("ArrowDown"));
        t.pump();
        stands_on_copy(&mut t, &controller, expected);
    }

    // By the shorter way: 11 items back, not 49 on.
    turn(&controller, 50);
    t.pump_for(Duration::from_millis(200));
    let midway = controller.selected_item().expect("it has items");
    assert!((51..60).contains(&midway), "{midway}");
    t.pump_for(LONG);
    stands_on_copy(&mut t, &controller, 50);
    // An item past the last one is counted round.
    controller.jump_to_item(123).expect("no build runs");
    t.pump();
    stands_on_copy(&mut t, &controller, 3);

    fling(&mut t, 2000.0);
    t.pump_for(LONG);
    let rested = controller.selected_item().expect("it has items");
    stands_on_copy(&mut t, &controller, rested);
    t.finish();
}

#[test]
fn home_and_end_go_to_the_first_and_last_item_of_a_looping_wheels_turn() {
    let controller = ListWheelController::with_initial_item(3);
    let told = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&told);
    let mut t = mount(
        wheel(&controller, 7, ITEM)
            .looping(true)
            .autofocus(true)
            .on_selected_item_changed(move |_ctx, item| heard.borrow_mut().push(item)),
    );
    t.pump();
    for (name, expected) in [("Home", 0), ("End", 6), ("End", 6), ("Home", 0)] {
        t.perform(&key(name));
        t.pump_for(LONG);
        stands_on_copy(&mut t, &controller, expected);
    }
    // Neither passed the seam: one back from the first item is the last one.
    t.perform(&key("ArrowUp"));
    t.pump_for(LONG);
    stands_on_copy(&mut t, &controller, 6);
    assert_eq!(told.borrow().last(), Some(&6));
    t.finish();
}

#[test]
fn a_looping_wheel_keeps_its_item_when_its_extent_count_or_loop_changes() {
    let controller = ListWheelController::with_initial_item(40);
    let view = |count, extent, looping| wheel(&controller, count, extent).looping(looping);
    let mut t = mount(view(60, ITEM, true));
    for (count, extent, looping, expected) in [
        (60, 40.0, true, 40),
        (50, 40.0, true, 40),
        (70, 25.0, true, 40),
        (70, 25.0, false, 40),
        (60, ITEM, true, 40),
        // Gone: counted round, as an item asked for is.
        (30, ITEM, true, 10),
        (0, ITEM, true, 10),
        (60, ITEM, true, 10),
    ] {
        show(&mut t, view(count, extent, looping));
        if count == 0 {
            assert_eq!(controller.selected_item(), None);
        } else {
            stands_on_copy(&mut t, &controller, expected);
        }
    }
    t.finish();
}

#[test]
fn a_looping_wheel_of_three_items_shows_each_copy_a_whole_item_apart() {
    let controller = ListWheelController::with_initial_item(1);
    let mut t = mount(wheel(&controller, 3, ITEM).looping(true));
    let off = copies(&mut t, 1);
    assert_eq!(off.len(), 3, "{off:?}");
    assert!(off[1].abs() < 0.5, "{off:?}");
    assert!((off[0] + off[2]).abs() < 0.5, "{off:?}");
    controller.jump_to_item(2).expect("no build runs");
    t.pump();
    stands_on_copy(&mut t, &controller, 2);
    t.finish();
}

/// Counts its builds under its key: a state of its own per copy.
#[derive(Clone, StatefulView)]
struct Stamped {
    name: u32,
    minted: Rc<Cell<u32>>,
    #[view(key)]
    key: ValueKey<u32>,
}

struct Stamp(u32);

impl StatefulView for Stamped {
    type State = Stamp;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        self.minted.set(self.minted.get() + 1);
        Stamp(self.minted.get())
    }
}

impl ViewState<Stamped> for Stamp {
    fn build(&self, view: &Stamped, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(format!("item {} stamp {}", view.name, self.0))
    }
}

#[test]
fn a_looping_wheel_of_three_items_keeps_a_state_for_each_copy() {
    let controller = ListWheelController::with_initial_item(0);
    let minted = Rc::new(Cell::new(0));
    let view = |names: &'static [u32]| {
        let minted = Rc::clone(&minted);
        ListWheelScrollView::builder(names.len(), ITEM, move |index| Stamped {
            name: names[index],
            minted: Rc::clone(&minted),
            key: ValueKey::new(names[index]),
        })
        .controller(controller.clone())
        .looping(true)
        .find_index_by_key(move |key| {
            names
                .iter()
                .position(|name| ValueKey::new(*name).key_eq(key))
        })
    };
    let shown = |t: &mut Tester| -> Vec<String> {
        (1..=minted.get())
            .flat_map(|stamp| (0..3).map(move |item| format!("item {item} stamp {stamp}")))
            .filter(|text| !t.find_all(&find::text(text.as_str()).all()).is_empty())
            .collect()
    };
    let mut t = mount(view(&[0, 1, 2]));
    let before = shown(&mut t);
    assert!(before.len() >= 7, "{before:?}");
    show(&mut t, view(&[1, 0, 2]));
    assert_eq!(controller.selected_item(), Some(1), "item 0 has moved");
    let after = shown(&mut t);
    let kept = before.iter().filter(|text| after.contains(text)).count();
    assert!(kept >= 5, "{before:?} then {after:?}");
    t.finish();
}

#[test]
fn a_replaced_controller_keeps_its_item_of_the_old_data() {
    let first = ListWheelController::with_initial_item(50);
    let second = ListWheelController::with_initial_item(3);
    let mut t = mount(wheel(&first, 60, ITEM));
    show(&mut t, wheel(&second, 5, ITEM));
    rests_on(&mut t, &second, 3);
    show(&mut t, wheel(&first, 60, ITEM));
    rests_on(&mut t, &first, 50);
    t.finish();
}

#[test]
fn a_wheel_pulled_past_its_last_item_stays_on_it_when_more_follow() {
    for extent in [ITEM, 40.0] {
        let controller = ListWheelController::with_initial_item(9);
        let view = |count, extent| {
            wheel(&controller, count, extent).physics(Rc::new(BouncingScrollPhysics::new()))
        };
        let mut t = mount(view(10, ITEM));
        let finger = HeldPointer::touch();
        finger.press(&mut t, pt(100.0, 210.0));
        finger.move_to(&mut t, pt(100.0, 180.0));
        finger.move_to(&mut t, pt(100.0, 5.0));
        let pulled = off_centre(&mut t, 9);
        assert!(pulled < -ITEM, "more than an item past: {pulled}");
        show(&mut t, view(60, extent));
        rests_on(&mut t, &controller, 9);
        finger.release(&mut t);
        t.finish();
    }
}

#[test]
fn a_looping_wheel_of_three_items_announces_each_copy_as_its_item() {
    let mut laid = lay_out(
        ListWheelScrollView::builder(3, ITEM, |index| {
            Semantics::new()
                .container(true)
                .label(format!("item {index}"))
                .child(SizedBox::new(100.0, ITEM))
        })
        .looping(true),
        tight(VIEW, VIEW),
    );
    laid.enable_semantics();
    laid.tick();
    laid.tick();
    let tree = laid.a11y_tree().expect("semantics are enabled");
    let mut announced = [0; 3];
    for node in tree.nodes() {
        let Some(item) = node.label().and_then(|label| label.strip_prefix("item ")) else {
            continue;
        };
        let item: usize = item.parse().expect("a number");
        let set = (node.position_in_set(), node.size_of_containing_set());
        assert_eq!(set, (Some(item), Some(3)), "{}", tree.describe());
        announced[item] += 1;
    }
    assert!(announced.iter().all(|&copies| copies >= 2), "{announced:?}");
}

#[test]
fn home_in_a_notch_past_the_seam_goes_to_the_turn_the_notch_goes_to() {
    let controller = ListWheelController::with_initial_item(59);
    let told = Rc::new(RefCell::new(Vec::new()));
    let heard = Rc::clone(&told);
    let mut t = mount(
        wheel(&controller, 60, ITEM)
            .looping(true)
            .autofocus(true)
            .on_selected_item_changed(move |_ctx, item| heard.borrow_mut().push(item)),
    );
    t.pump();
    t.perform(&notch());
    t.perform(&key("Home"));
    t.pump_for(LONG);
    stands_on_copy(&mut t, &controller, 0);
    assert_eq!(*told.borrow(), [0], "one item on, not 59 back");
    t.finish();
}

const TARGET: &str = "the target";

/// A wheel of 60 on `controller` whose item `target` alone is named, under semantics.
fn named_target(controller: &ListWheelController, target: usize, looping: bool) -> LaidOut {
    let mut laid = lay_out(
        ListWheelScrollView::builder(60, ITEM, move |index| {
            let item = Semantics::new()
                .container(true)
                .child(SizedBox::new(100.0, ITEM));
            if index == target {
                item.label(TARGET)
            } else {
                item
            }
        })
        .controller(controller.clone())
        .looping(looping),
        tight(VIEW, VIEW),
    );
    laid.enable_semantics();
    laid.pump();
    laid
}

fn ask(laid: &mut LaidOut, target: NodeId, action: Action, data: Option<ActionData>) {
    let did = laid.invoke_semantics_action(ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node: target,
        data,
    });
    assert_eq!(did.expect("it is offered"), ActionOutcome::Performed);
    laid.pump_for(LONG);
}

/// Asks the item `target` of a wheel on `controller` into view, as assistive technology does.
fn ask_into_view(t: &mut Tester, target: usize) {
    let item = find::text(format!("item {target}"));
    t.semantics_action(&item, ActionName::ScrollIntoView);
    t.pump_for(LONG);
}

#[test]
fn an_assistive_reveal_centres_a_cut_off_wheel_item() {
    for looping in [false, true] {
        // The fourth item past the centre is cut by the edge of the viewport, either way; the
        // second one shows whole, and moves nothing.
        for (from, target, expected) in [(10, 14, 14), (30, 26, 26), (10, 12, 10)] {
            let controller = ListWheelController::with_initial_item(from);
            let mut t = mount(wheel(&controller, 60, ITEM).looping(looping));
            t.pump();
            ask_into_view(&mut t, target);
            stands_on_copy(&mut t, &controller, expected);
            t.finish();
        }
    }
}

#[test]
fn an_assistive_reveal_of_an_item_that_shows_stops_the_wheel() {
    let controller = ListWheelController::with_initial_item(10);
    let mut t = mount(wheel(&controller, 60, ITEM));
    t.pump();
    turn(&controller, 50);
    t.pump_for(Duration::from_millis(1));
    ask_into_view(&mut t, 10);
    stands_on_copy(&mut t, &controller, 10);
    t.finish();
}

#[test]
fn an_assistive_reveal_on_a_moving_wheel_leaves_its_item_in_sight() {
    // A tenth of an item a millisecond: the item is on its way out over the edge, which it
    // crosses between the third and the fourth item from the centre.
    for moved in 30..44 {
        let controller = ListWheelController::with_initial_item(10);
        let mut t = mount(wheel(&controller, 60, ITEM));
        t.pump();
        turn(&controller, 50);
        t.pump();
        t.pump_for(Duration::from_millis(moved));
        ask_into_view(&mut t, 10);
        let at = controller.selected_item().expect("a wheel is mounted");
        assert!(
            (10..=13).contains(&at),
            "after {moved} ms it stands on {at}"
        );
        t.finish();
    }
}

#[test]
fn focus_on_a_cut_off_wheel_item_centres_it() {
    for looping in [false, true] {
        for (target, expected) in [(14, 14), (6, 6), (11, 10)] {
            let controller = ListWheelController::with_initial_item(10);
            let node = FocusNode::new();
            let focus = Rc::clone(&node);
            let mut t = mount(
                ListWheelScrollView::builder(60, ITEM, move |index| {
                    if index == target {
                        Focus::new(named(index))
                            .focus_node(Rc::clone(&focus))
                            .boxed()
                    } else {
                        named(index).into_view().boxed()
                    }
                })
                .controller(controller.clone())
                .looping(looping),
            );
            t.pump();
            // Focus is shown, and so revealed, once a key was pressed.
            t.press_keys(&["x"]);
            let _ = node.request_focus();
            t.pump_for(LONG);
            assert!(node.has_focus());
            stands_on_copy(&mut t, &controller, expected);
            t.finish();
        }
    }
}

#[test]
fn a_wheel_publishes_its_item_and_a_looping_one_no_pixel_position() {
    for looping in [false, true] {
        let controller = ListWheelController::with_initial_item(10);
        let mut laid = named_target(&controller, 12, looping);
        let numbers = |laid: &LaidOut| {
            let tree = laid.a11y_tree().expect("semantics are on");
            let slider = tree.find(Role::Slider).expect("the position").raw();
            [
                slider.numeric_value(),
                slider.min_numeric_value(),
                slider.max_numeric_value(),
                slider.numeric_value_step(),
            ]
        };
        assert_eq!(
            numbers(&laid),
            [Some(10.0), Some(0.0), Some(59.0), Some(1.0)]
        );

        let tree = laid.a11y_tree().expect("semantics are on");
        let slider = tree.find(Role::Slider).expect("the position").id();
        let view = tree.find(Role::ScrollView).expect("the viewport").raw();
        assert_eq!(view.scroll_y(), (!looping).then_some(10.0 * ITEM));
        assert_eq!(view.scroll_y_max(), (!looping).then_some(59.0 * ITEM));
        assert_eq!(
            view.supports_action(Action::SetScrollOffset),
            !looping,
            "a place on the run is none in the content"
        );

        ask(&mut laid, slider, Action::Increment, None);
        assert_eq!(controller.selected_item(), Some(11));
        let to = Some(ActionData::NumericValue(58.0));
        ask(&mut laid, slider, Action::SetValue, to);
        assert_eq!(controller.selected_item(), Some(58));
        assert_eq!(numbers(&laid)[0], Some(58.0));

        // At its last item a loop goes on.
        ask(&mut laid, slider, Action::Increment, None);
        let tree = laid.a11y_tree().expect("semantics are on");
        let last = tree.find(Role::Slider).expect("the position");
        assert_eq!(controller.selected_item(), Some(59));
        assert_eq!(last.supports_action(Action::Increment), looping);
    }
}

#[test]
fn an_assistive_reveal_judges_an_item_where_the_wheel_is_now() {
    let controller = ListWheelController::with_initial_item(10);
    let mut laid = named_target(&controller, 8, false);
    let tree = laid.a11y_tree().expect("semantics are on");
    let node = tree.find_by_label(TARGET).expect("it is announced").id();
    // The item showed whole in what was published last, and does no longer.
    controller.jump_to_item(14).expect("no build is running");
    ask(&mut laid, node, Action::ScrollIntoView, None);
    assert_eq!(controller.selected_item(), Some(8));
}

#[test]
fn an_empty_wheel_has_no_numeric_position() {
    let mut laid = lay_out(
        ListWheelScrollView::builder(0, ITEM, named),
        tight(VIEW, VIEW),
    );
    laid.enable_semantics();
    laid.pump();
    let tree = laid.a11y_tree().expect("semantics are on");
    let slider = tree.find(Role::Slider).expect("the position");
    assert_eq!(slider.raw().numeric_value(), None);
    assert!(!slider.supports_action(Action::SetValue));
}

#[test]
fn tab_stops_at_each_wheel_and_the_arrows_turn_the_one_it_stops_at() {
    let hours = ListWheelController::with_initial_item(7);
    let minutes = ListWheelController::with_initial_item(30);
    let half = |controller: &ListWheelController, label| {
        let wheel = wheel(controller, 60, ITEM).semantic_label(label);
        SizedBox::new(VIEW, VIEW / 2.0).child(wheel)
    };
    let mut t = mount(Column::new((
        half(&hours, "Hours"),
        half(&minutes, "Minutes"),
    )));
    t.pump();
    let bands = |t: &mut Tester| {
        let list = t.frame().draw_list();
        list.iter()
            .filter(|op| matches!(op.op, DrawOp::DRRect { .. }))
            .count()
    };
    assert_eq!(bands(&mut t), 0, "nothing has the focus");
    let named = |label| Find::from_locator(Locator::role(wire::Role::Slider).name(label));

    t.press_keys(&["Tab"]);
    t.expect(&named("Hours"), matcher::focused());
    assert_eq!(bands(&mut t), 2, "the two bands of a ring");
    t.press_keys(&["ArrowDown"]);
    t.pump_for(LONG);
    assert_eq!(hours.selected_item(), Some(8));

    t.press_keys(&["Tab"]);
    t.expect(&named("Minutes"), matcher::focused());
    t.press_keys(&["End"]);
    t.pump_for(LONG);
    let selected = [&hours, &minutes].map(ListWheelController::selected_item);
    assert_eq!(selected, [Some(8), Some(59)]);

    // Assistive technology focuses a wheel by the node that has its value.
    t.semantics_action(&named("Hours"), ActionName::Focus);
    t.pump();
    t.expect(&named("Hours"), matcher::focused());
}
