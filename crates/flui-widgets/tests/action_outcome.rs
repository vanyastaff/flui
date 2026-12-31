//! What a widget's semantics action answers to whoever asked for it, an assistive technology or an agent:
//! `Performed` where what it was asked for is so, `NotPerformed` where it is not.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::{SharedCurve, curves};
use flui_foundation::geometry::EdgeInsets;
use flui_interaction::focus::FocusNode;
use flui_semantics::{NumericRange, SemanticsActionInvocation, SemanticsRole};
use flui_testing::a11y::{
    A11yPoint, Action, ActionData, ActionRequest, NodeId, ScrollUnit as A11yScrollUnit, TreeId,
};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::{BoxedView, EventContext, EventOutcome as _, SignalError, View, ViewExt as _};
use flui_widgets::{
    ActionOutcome, Column, Disclosure, EditableText, ExpansionState, Focus, GestureDetector,
    InteractiveViewer, Padding, PageController, PageView, ScrollController, ScrollView as _,
    Semantics, SingleChildScrollView, SizedBox, Slider, TextEditingController,
    TransformationController,
};

use crate::common::{pager_alternatives, viewer_alternatives};

const TARGET: &str = "the target";

fn mounted(root: impl View) -> Tester {
    Tester::mount_in(root, TestWindow::new(WindowSpec::new(200, 200)))
}

/// `child` under the name the tests ask for.
fn named(child: impl View) -> Semantics {
    Semantics::new().label(TARGET).child(child)
}

fn request(action: Action, target_node: NodeId, data: Option<ActionData>) -> ActionRequest {
    ActionRequest {
        action,
        target_tree: TreeId::ROOT,
        target_node,
        data,
    }
}

/// The one node that offers `action`, the target among those that do.
fn node_offering(t: &mut Tester, action: Action) -> NodeId {
    let tree = t.platform().accessibility_tree();
    let mut offering = tree.nodes().filter(|node| node.supports_action(action));
    let found = offering
        .next()
        .unwrap_or_else(|| panic!("nothing offers {action:?}\n{}", tree.describe()));
    assert!(
        offering.next().is_none(),
        "one offers {action:?}\n{}",
        tree.describe()
    );
    found.id()
}

fn ask(t: &mut Tester, action: Action, data: Option<ActionData>) -> ActionOutcome {
    let request = request(action, node_offering(t, action), data);
    let did = t.platform().accessibility_action(request);
    t.pump();
    did.expect("it is offered")
}

/// Ask for the target to be brought into view.
fn reveal(t: &mut Tester) -> ActionOutcome {
    let tree = t.platform().accessibility_tree();
    let target = tree.find_by_label(TARGET).expect("the target").id();
    let request = request(Action::ScrollIntoView, target, None);
    let did = t.platform().accessibility_action(request);
    t.pump();
    did.expect("a scroll view is around it")
}

/// What was asked for while the node offered it, to be run later.
fn asked(t: &mut Tester, action: Action, data: Option<ActionData>) -> SemanticsActionInvocation {
    let node = node_offering(t, action);
    asked_of(t, node, action, data)
}

fn asked_of(
    t: &mut Tester,
    node: NodeId,
    action: Action,
    data: Option<ActionData>,
) -> SemanticsActionInvocation {
    let request = request(action, node, data);
    let action = t.platform().resolve_accessibility_action(&request);
    action.expect("it is offered")
}

/// Run what was `asked` before, and what came of it.
fn run(t: &mut Tester, asked: SemanticsActionInvocation) -> ActionOutcome {
    let did = t.platform().run_accessibility_action(asked);
    did.expect("the arguments are the action's own")
}

/// A slider at the end of its range has no step left, and the application is not told of the value it has.
#[test]
fn a_step_past_the_end_of_a_slider_is_not_performed() {
    let heard = Rc::new(RefCell::new(Vec::new()));
    let slider = |value: f64| {
        let heard = Rc::clone(&heard);
        let range = NumericRange::try_new(value, 0.0, 100.0, 10.0).expect("a range");
        named(Slider::new(range).on_changed(move |_, value| heard.borrow_mut().push(value)))
    };
    let mut t = mounted(slider(100.0));
    let node = node_offering(&mut t, Action::Decrement);
    let past = asked_of(&mut t, node, Action::Increment, None);
    assert_eq!(run(&mut t, past), ActionOutcome::NotPerformed);
    assert!(heard.borrow().is_empty(), "it keeps the value it has");
    assert_eq!(
        ask(&mut t, Action::Decrement, None),
        ActionOutcome::Performed
    );
    assert_eq!(*heard.borrow(), [90.0]);
    t.finish();
}

/// An offset that a view stands at is reached, and one past its content is its end. A step on from there goes
/// nowhere.
#[test]
fn a_scroll_answers_whether_the_view_came_to_be_there() {
    let offset = ScrollController::new();
    let mut t = mounted(
        SingleChildScrollView::new()
            .controller(offset.clone())
            .child(SizedBox::new(200.0, 500.0)),
    );
    let further = asked(&mut t, Action::ScrollDown, Some(PAGE));
    for (to, expected, reached) in [
        (0.0, ActionOutcome::Performed, 0.0),
        (120.0, ActionOutcome::Performed, 120.0),
        (120.0, ActionOutcome::Performed, 120.0),
        (900.0, ActionOutcome::Performed, 300.0),
        (900.0, ActionOutcome::Performed, 300.0),
        (300.0, ActionOutcome::Performed, 300.0),
    ] {
        let data = ActionData::SetScrollOffset(A11yPoint { x: 0.0, y: to });
        let did = ask(&mut t, Action::SetScrollOffset, Some(data));
        assert_eq!(
            (did, offset.pixels()),
            (expected, reached),
            "asked for {to}"
        );
    }
    let did = run(&mut t, further);
    assert_eq!(did, ActionOutcome::NotPerformed, "a page down at the end");
    t.finish();
}

/// A write that finds the value it was given already there did what was asked, and is no act that did nothing.
#[test]
fn a_write_of_the_value_a_signal_has_is_performed() {
    for changed in [true, false] {
        let answer = Ok::<bool, SignalError>(changed).report();
        assert_eq!(answer, ActionOutcome::Performed, "changed: {changed}");
    }
}

/// Three pages of 200 pixels, the first with a button named [`TARGET`] at its right edge.
fn pager(pages: &PageController) -> Tester {
    let button = Semantics::new()
        .container(true)
        .role(SemanticsRole::Button)
        .label(TARGET)
        .child(SizedBox::expand());
    let children = vec![
        Padding::new(EdgeInsets::only_left(140.0))
            .child(button)
            .boxed(),
        SizedBox::expand().boxed(),
        SizedBox::expand().boxed(),
    ];
    let view = PageView::new(pager_alternatives(), children).controller(pages.clone());
    let mut t = mounted(view);
    t.pump();
    t
}

fn pump_frames(t: &mut Tester, count: usize) {
    for _ in 0..count {
        t.pump_for(Duration::from_millis(16));
    }
}

fn across_to(x: f64) -> ActionData {
    ActionData::SetScrollOffset(A11yPoint { x, y: 0.0 })
}

const ITEM: ActionData = ActionData::ScrollUnit(A11yScrollUnit::Item);
const PAGE: ActionData = ActionData::ScrollUnit(A11yScrollUnit::Page);

/// A view that rests on whole pages goes on by one for a step, however short, and an offset between two pages that
/// its snap takes back is not reached.
#[test]
fn a_view_of_pages_steps_by_a_page_and_does_not_rest_between_two() {
    let pages = PageController::new();
    let mut t = pager(&pages);

    let further = asked(&mut t, Action::ScrollRight, Some(ITEM));
    for (action, data, expected, page) in [
        (
            Action::SetScrollOffset,
            across_to(5.0),
            ActionOutcome::NotPerformed,
            0.0,
        ),
        (
            Action::SetScrollOffset,
            across_to(0.0),
            ActionOutcome::Performed,
            0.0,
        ),
        (Action::ScrollRight, ITEM, ActionOutcome::Performed, 1.0),
        (Action::ScrollRight, ITEM, ActionOutcome::Performed, 2.0),
        (
            Action::SetScrollOffset,
            across_to(390.0),
            ActionOutcome::NotPerformed,
            2.0,
        ),
        (Action::ScrollLeft, ITEM, ActionOutcome::Performed, 1.0),
        (
            Action::SetScrollOffset,
            across_to(390.0),
            ActionOutcome::Performed,
            2.0,
        ),
    ] {
        let asked_for = format!("{action:?} {data:?}");
        let did = ask(&mut t, action, Some(data));
        pump_frames(&mut t, 120);
        assert_eq!((did, pages.page()), (expected, Some(page)), "{asked_for}");
    }
    let did = run(&mut t, further);
    assert_eq!(did, ActionOutcome::NotPerformed, "a step on from the last");
    t.finish();
}

/// A step asked for while the pages still settle on one goes on to the page after it.
#[test]
fn a_step_goes_on_from_the_page_a_view_settles_on() {
    let pages = PageController::new();
    let mut t = pager(&pages);
    ask(&mut t, Action::SetScrollOffset, Some(across_to(120.0)));
    let at = pages.page().expect("it is laid out");
    assert!(at > 0.5 && at < 1.0, "it settles on the second: {at}");
    let did = ask(&mut t, Action::ScrollRight, Some(ITEM));
    pump_frames(&mut t, 120);
    assert_eq!((did, pages.page()), (ActionOutcome::Performed, Some(2.0)));
    t.finish();
}

/// A reveal of what already shows stops the turning of a page, and the pages come to rest on one all the same.
#[test]
fn a_reveal_in_the_middle_of_a_turn_leaves_the_view_on_a_page() {
    let pages = PageController::new();
    let mut t = pager(&pages);
    ask(&mut t, Action::SetScrollOffset, Some(across_to(110.0)));
    let at = pages.page().expect("it is laid out");
    assert!(at > 0.5 && at < 0.7, "the button is in view: {at}");
    let did = reveal(&mut t);
    pump_frames(&mut t, 120);
    assert_eq!((did, pages.page()), (ActionOutcome::Performed, Some(1.0)));
    t.finish();
}

/// A view asked for the offset it passes stops there.
#[test]
fn a_moving_view_asked_for_where_it_is_stops() {
    let offset = ScrollController::new();
    let view = SingleChildScrollView::new()
        .controller(offset.clone())
        .child(SizedBox::new(200.0, 2000.0));
    let mut t = mounted(view);
    t.pump();
    offset
        .animate_to(
            1500.0,
            Duration::from_millis(300),
            SharedCurve::new(curves::LINEAR),
        )
        .expect("no build runs");
    for _ in 0..6 {
        t.pump_for(Duration::from_millis(16));
    }
    let passed = offset.pixels();
    assert!(passed > 0.0 && passed < 1500.0, "it is on its way");
    let data = ActionData::SetScrollOffset(A11yPoint { x: 0.0, y: passed });
    let did = ask(&mut t, Action::SetScrollOffset, Some(data));
    t.pump_for(Duration::from_millis(400));
    assert_eq!((did, offset.pixels()), (ActionOutcome::Performed, passed));
    t.finish();
}

/// An element is revealed where the view shows it, by a move or as it stood.
#[test]
fn a_reveal_is_performed_where_the_element_is_already_in_view() {
    let offset = ScrollController::new();
    let target = Semantics::new()
        .container(true)
        .role(SemanticsRole::Button)
        .label(TARGET)
        .child(SizedBox::new(40.0, 40.0));
    let mut t = mounted(
        SingleChildScrollView::new()
            .controller(offset.clone())
            .child(Column::new(vec![
                SizedBox::new(200.0, 400.0).boxed(),
                target.boxed(),
                SizedBox::new(200.0, 400.0).boxed(),
            ])),
    );
    assert_eq!(reveal(&mut t), ActionOutcome::Performed);
    let shown = offset.pixels();
    assert!(shown > 0.0, "the view moved to show it");
    assert_eq!(reveal(&mut t), ActionOutcome::Performed, "it is in view");
    assert_eq!(offset.pixels(), shown);
    t.finish();
}

/// A viewer at its largest scale zooms in no further, and one whose content stands at its edge is not panned past
/// it.
#[test]
fn a_viewer_at_its_limits_is_neither_zoomed_nor_panned() {
    let transform = TransformationController::new();
    let mut t = mounted(named(
        InteractiveViewer::new(viewer_alternatives(), SizedBox::new(200.0, 200.0))
            .controller(transform.clone())
            .max_scale(2.0)
            .boundary_margin(EdgeInsets::ZERO),
    ));
    assert_eq!(
        ask(&mut t, Action::Increment, None),
        ActionOutcome::Performed
    );
    let zoomed = transform.value();
    assert_eq!(
        ask(&mut t, Action::Increment, None),
        ActionOutcome::NotPerformed
    );
    assert_eq!(transform.value(), zoomed);
    let same = Some(ActionData::NumericValue(2.0));
    assert_eq!(
        ask(&mut t, Action::SetValue, same),
        ActionOutcome::Performed,
        "it has it"
    );
    let pans: Vec<_> = (0..8)
        .map(|_| ask(&mut t, Action::ScrollDown, None))
        .collect();
    assert_eq!(pans.first(), Some(&ActionOutcome::Performed));
    assert_eq!(
        pans.last(),
        Some(&ActionOutcome::NotPerformed),
        "at its edge"
    );
    t.finish();
}

/// A viewer that has the scale it is asked for is there, though the zoom that brought it lands a rounding off.
#[test]
fn a_viewer_asked_for_the_scale_it_has_is_there() {
    let mut t = mounted(named(
        InteractiveViewer::new(viewer_alternatives(), SizedBox::new(200.0, 200.0)).max_scale(2.0),
    ));
    for hundredths in 101..=200 {
        let scale = f64::from(hundredths) / 100.0;
        for time in ["to it", "to it again"] {
            let did = ask(
                &mut t,
                Action::SetValue,
                Some(ActionData::NumericValue(scale)),
            );
            assert_eq!(did, ActionOutcome::Performed, "{time}: {scale}");
        }
    }
    t.finish();
}

/// A section asked for the state it has is in it, though the application is not told again.
#[test]
fn a_disclosure_asked_for_the_state_it_has_is_performed() {
    let told = Rc::new(Cell::new(0));
    let section = |state| {
        let told = Rc::clone(&told);
        Disclosure::new(
            state,
            named(SizedBox::new(60.0, 24.0)),
            SizedBox::new(60.0, 30.0),
        )
        .on_changed(move |_, _| told.set(told.get() + 1))
    };
    let mut t = mounted(section(ExpansionState::Collapsed));
    let expand = asked(&mut t, Action::Expand, None);
    t.replace_root(section(ExpansionState::Expanded));
    assert_eq!(run(&mut t, expand), ActionOutcome::Performed);
    assert_eq!(told.get(), 0);
    t.finish();
}

/// An action asked for before its widget left, and run after, answers that it was not done, whatever the widget.
#[test]
fn an_action_of_a_widget_that_has_left_is_not_performed() {
    fn nothing(_: &mut EventContext<'_>) {}
    let range = NumericRange::try_new(50.0, 0.0, 100.0, 10.0).expect("a range");
    let field = FocusNode::with_debug_label("the field");
    let host = FocusNode::with_debug_label("the host");
    let cases: Vec<(&str, BoxedView, Action, Option<ActionData>)> = vec![
        (
            "a slider",
            named(Slider::new(range).on_changed(|_, _| {})).boxed(),
            Action::Increment,
            None,
        ),
        (
            "a section",
            Disclosure::new(
                ExpansionState::Collapsed,
                named(SizedBox::new(60.0, 24.0)),
                SizedBox::new(60.0, 30.0),
            )
            .on_changed(|_, _| {})
            .boxed(),
            Action::Expand,
            None,
        ),
        (
            "a tap",
            named(
                GestureDetector::new()
                    .on_tap(nothing)
                    .child(SizedBox::new(40.0, 40.0)),
            )
            .boxed(),
            Action::Click,
            None,
        ),
        (
            "a focus",
            named(Focus::new(SizedBox::new(40.0, 40.0)).focus_node(host)).boxed(),
            Action::Focus,
            None,
        ),
        (
            "a field's text",
            named(EditableText::new(
                TextEditingController::new(),
                Rc::clone(&field),
            ))
            .boxed(),
            Action::SetValue,
            Some(ActionData::Value("typed".into())),
        ),
        (
            "a field's focus",
            named(EditableText::new(TextEditingController::new(), field)).boxed(),
            Action::Focus,
            None,
        ),
        (
            "a scroll view",
            SingleChildScrollView::new()
                .child(SizedBox::new(200.0, 500.0))
                .boxed(),
            Action::ScrollDown,
            Some(PAGE),
        ),
    ];
    for (what, view, action, data) in cases {
        let mut t = mounted(view);
        let late = asked(&mut t, action, data);
        t.replace_root(SizedBox::new(10.0, 10.0));
        let did = run(&mut t, late);
        assert_eq!(did, ActionOutcome::NotPerformed, "{what}");
        t.finish();
    }
}

/// A callback that a rebuild took away between the asking and the run is not called, and the widget, still there,
/// answers that nothing was done.
#[test]
fn an_action_whose_callback_was_taken_away_is_not_performed() {
    let range = NumericRange::try_new(50.0, 0.0, 100.0, 10.0).expect("a range");
    let tap = || GestureDetector::new().child(SizedBox::new(40.0, 40.0));
    let section = || {
        Disclosure::new(
            ExpansionState::Collapsed,
            named(SizedBox::new(60.0, 24.0)),
            SizedBox::new(60.0, 30.0),
        )
    };
    let calls = Rc::new(Cell::new(0));
    let call = || {
        let calls = Rc::clone(&calls);
        move || calls.set(calls.get() + 1)
    };
    let (moved, opened, tapped) = (call(), call(), call());
    let cases: Vec<(&str, BoxedView, BoxedView, Action, Option<ActionData>)> = vec![
        (
            "a slider",
            named(Slider::new(range).on_changed(move |_, _| moved())).boxed(),
            named(Slider::new(range)).boxed(),
            Action::Increment,
            None,
        ),
        (
            "a section",
            section().on_changed(move |_, _| opened()).boxed(),
            section().boxed(),
            Action::Expand,
            None,
        ),
        (
            "a tap",
            named(tap().on_tap(move |_| tapped())).boxed(),
            named(tap()).boxed(),
            Action::Click,
            None,
        ),
    ];
    for (what, with, without, action, data) in cases {
        let mut t = mounted(with);
        let late = asked(&mut t, action, data);
        t.replace_root(without);
        let did = run(&mut t, late);
        assert_eq!(did, ActionOutcome::NotPerformed, "{what}");
        t.finish();
    }
    assert_eq!(calls.get(), 0);
}
