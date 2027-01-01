//! `ToolbarPages`: a toolbar's commands in pages of one row, stepped by a
//! back and a next button the toolbar names and taps for any look. Buttons
//! are found and pressed as assistive technology reads them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::MotionOverride;
use flui_foundation::TextDirection;

use flui_interaction::focus::FocusNode;
use flui_interaction::pointer::HitTestBehavior;
use flui_objects::{RenderAnimatedOpacity, RenderAnimatedSize};
use flui_painting::Alignment;
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_semantics::SemanticsRole;
use flui_testing::scenario::tree::nodes_below_window;
use flui_testing::scenario::{HeldPointer, TestWindow, Tester, WindowSpec, find};
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Align, Directionality, Focus, GestureDetector, Semantics, SizedBox, ToolbarItems,
    ToolbarPageStep, ToolbarPages, WidgetState, WidgetStatesController, WidgetsApp,
};

/// A button 40 wide, heard as `label`, that does nothing.
fn item(label: &str) -> BoxedView {
    Semantics::new()
        .container(true)
        .role(SemanticsRole::Button)
        .label(label)
        .child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(|_ctx| {})
                .child(SizedBox::new(40.0, 20.0)),
        )
        .boxed()
}

/// The first `count` of the items "a" to "e".
fn items(count: usize) -> Vec<BoxedView> {
    ["a", "b", "c", "d", "e"][..count]
        .iter()
        .map(|label| item(label))
        .collect::<Vec<BoxedView>>()
}

/// Page buttons 10 wide, so a page of the 100-wide window holds two items.
fn narrow_buttons(toolbar: ToolbarPages) -> ToolbarPages {
    toolbar.page_button(|_step, _states, _ctx| SizedBox::new(10.0, 20.0).boxed())
}

/// `toolbar` at the top left of a window 100 wide.
fn app(toolbar: ToolbarPages) -> WidgetsApp {
    WidgetsApp::new(Align::new(Alignment::TOP_LEFT).child(toolbar))
}

fn mount(toolbar: ToolbarPages) -> Tester {
    Tester::mount_in(app(toolbar), TestWindow::new(WindowSpec::new(100, 200)))
}

/// The buttons that show, in tree order.
fn shown(t: &mut Tester) -> Vec<String> {
    let tree = t.snapshot();
    nodes_below_window(&tree)
        .into_iter()
        .filter(|node| node.role == Role::Button)
        .filter_map(|node| node.name.clone())
        .collect::<Vec<String>>()
}

/// The page buttons of a look of the app's own are heard as "Back" and
/// "More" and step the toolbar a page at a time.
///
/// Red-check: schedule no rebuild on a step (the first page stays); give
/// the look a label of its own in place of the toolbar's (the buttons are not
/// found).
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
///              self.settle_on(page);
/// -            self.handle.schedule(RebuildReason::StateChange);
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        .label(label)
/// +        .label("page")
/// ```
#[test]
pub(crate) fn a_toolbar_s_page_buttons_step_between_its_pages() {
    let looks: Rc<std::cell::RefCell<Vec<ToolbarPageStep>>> = Rc::default();
    let built = Rc::clone(&looks);
    let mut t = mount(
        ToolbarPages::new(items(5)).page_button(move |step, _states, _ctx| {
            built.borrow_mut().push(step);
            SizedBox::new(10.0, 20.0).boxed()
        }),
    );
    assert!(
        looks.borrow().contains(&ToolbarPageStep::Back)
            && looks.borrow().contains(&ToolbarPageStep::Next),
        "the toolbar asks the look for both buttons"
    );
    assert_eq!(shown(&mut t), ["a", "b", "More"]);

    t.tap(&find::button("More"));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    t.tap(&find::button("More"));
    assert_eq!(shown(&mut t), ["Back", "e"]);
    t.tap(&find::button("Back"));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    t.tap(&find::button("Back"));
    assert_eq!(shown(&mut t), ["a", "b", "More"]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// A toolbar rebuilt with another number of items starts from its first
/// page, and one whose items all fit shows no page button.
///
/// Red-check: keep the page across the change of items (the second page
/// still shows).
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -            self.pager.settle_on(0);
/// ```
#[test]
pub(crate) fn a_toolbar_starts_from_its_first_page_when_its_items_change() {
    let mut t = mount(narrow_buttons(ToolbarPages::new(items(5))));
    t.tap(&find::button("More"));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);

    t.replace_root(app(narrow_buttons(ToolbarPages::new(items(4)))));
    assert_eq!(shown(&mut t), ["a", "b", "More"]);

    t.replace_root(app(narrow_buttons(ToolbarPages::new(items(2)))));
    assert_eq!(shown(&mut t), ["a", "b"]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// Nothing in a paged toolbar takes the focus, so a field under it keeps
/// the focus and its input session.
///
/// Red-check: build the row without `ExcludeFocus` (the item's node takes
/// the focus).
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        ExcludeFocus::new(row)
/// +        row
/// ```
#[test]
pub(crate) fn nothing_in_a_paged_toolbar_takes_the_focus() {
    let node = FocusNode::with_debug_label("item");
    let focusable = Focus::new(SizedBox::new(40.0, 20.0))
        .focus_node(Rc::clone(&node))
        .boxed();
    let mut t = mount(ToolbarPages::new(vec![focusable]));
    let _outcome = node.request_focus();
    t.pump();
    assert!(!node.has_focus(), "the toolbar's item takes no focus");
    t.finish();
}

/// Under a right-to-left `Directionality` the toolbar mirrors its page:
/// Back stands at the right edge and More at the left.
///
/// Red-check: build the row left to right whatever the ambient direction
/// (Back stands at the left edge).
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
/// +        let direction = TextDirection::Ltr;
/// ```
#[test]
pub(crate) fn a_right_to_left_toolbar_mirrors_its_page() {
    let toolbar = narrow_buttons(ToolbarPages::new(items(5)));
    let mut t = Tester::mount_in(
        WidgetsApp::new(Directionality::new(
            TextDirection::Rtl,
            Align::new(Alignment::TOP_LEFT).child(toolbar),
        )),
        TestWindow::new(WindowSpec::new(100, 200)),
    );
    t.tap(&find::button("More"));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    assert_eq!(t.rect(&find::button("Back")).x, 90.0);
    assert_eq!(t.rect(&find::button("c")).x, 50.0);
    assert_eq!(t.rect(&find::button("More")).x, 0.0);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// The plain arrow of a page button stands in the middle of a toolbar taller than it.
///
/// Red-check: take the `Center` out of `plain_button_look`.
/// ```diff
/// src/text/selection_menu/mod.rs
/// -    let glyph = Center::new()
/// -        .width_factor(1.0)
/// -        .height_factor(1.0)
/// -        .child(Text::new(glyph));
/// +    let glyph = Text::new(glyph);
/// ```
#[test]
pub(crate) fn a_plain_page_button_centres_its_arrow_in_a_tall_toolbar() {
    let tall = (items(5).into_iter())
        .map(|item| SizedBox::height(48.0).child(item).boxed())
        .collect::<Vec<BoxedView>>();
    let mut t = mount(ToolbarPages::new(tall));
    assert_eq!(t.rect(&find::button("More")).height, 48.0);
    t.expect_centred(&find::button("More"));
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// Each page button writes its press to the states its look was given, and to no other's.
///
/// Red-check: write the presses of both to one controller, or to none.
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -                ToolbarPageStep::Back => &self.back,
/// +                ToolbarPageStep::Back => &self.next,
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -                .states(states.clone()),
/// +                ,
/// ```
#[test]
pub(crate) fn a_page_button_s_look_is_given_its_states() {
    let seen: Rc<RefCell<Vec<(ToolbarPageStep, WidgetStatesController)>>> = Rc::default();
    let built = Rc::clone(&seen);
    let mut t = mount(
        ToolbarPages::new(items(5)).page_button(move |step, states, _ctx| {
            built.borrow_mut().push((step, states.clone()));
            SizedBox::new(10.0, 20.0).boxed()
        }),
    );
    t.tap(&find::button("More"));
    let pressed = || {
        [ToolbarPageStep::Back, ToolbarPageStep::Next].map(|step| {
            let seen = seen.borrow();
            let (_, states) = seen
                .iter()
                .rfind(|(built, _)| *built == step)
                .expect("both looks are built");
            states.value().contains_state(WidgetState::Pressed)
        })
    };
    assert_eq!(pressed(), [false, false], "a tap leaves nothing pressed");
    for (label, expected) in [("Back", [true, false]), ("More", [false, true])] {
        let at = t.rect(&find::button(label)).center();
        let finger = HeldPointer::touch();
        finger.press(&mut t, at);
        t.pump_for(Duration::from_millis(150));
        assert_eq!(pressed(), expected, "{label} is held");
        finger.cancel(&mut t);
        assert_eq!(pressed(), [false, false], "{label} is let go");
    }
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// A finger on the button named `label` moves `by` a frame along x for `frames`
/// frames, and lifts while it still moves.
fn stroke(t: &mut Tester, label: &str, by: f64, frames: u32) {
    let from = t.rect(&find::button(label)).center();
    let points = (1..=frames)
        .map(|frame| LogicalPoint {
            x: from.x + by * f64::from(frame),
            ..from
        })
        .collect::<Vec<LogicalPoint>>();
    let finger = HeldPointer::touch();
    finger.press(t, from);
    finger.flick(t, &points);
}

/// A fling over the toolbar turns its page the way the finger goes, mirrored
/// right to left, stops at the first and the last page, and runs no command; a
/// slow swipe turns none.
///
/// Red-check: hear the drag along the other axis; keep the direction of a
/// left-to-right row; let the step pass the last page.
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -            .drag(DragSlot::horizontal().on_end(move |_ctx, details| {
/// +            .drag(DragSlot::vertical().on_end(move |_ctx, details| {
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        TextDirection::Rtl => -velocity,
/// +        TextDirection::Rtl => velocity,
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -                let velocity = details.fling_velocity().pixels_per_second.dx;
/// +                let velocity = details.velocity.pixels_per_second.dx;
/// ```
#[test]
pub(crate) fn a_fling_over_a_toolbar_turns_its_page() {
    for (direction, on, back) in [
        (TextDirection::Ltr, -20.0, 20.0),
        (TextDirection::Rtl, 20.0, -20.0),
    ] {
        let chosen = Rc::new(Cell::new(0));
        let commands = ["a", "b", "c", "d", "e"].map(|label| {
            let chosen = Rc::clone(&chosen);
            Semantics::new()
                .container(true)
                .role(SemanticsRole::Button)
                .label(label)
                .child(
                    GestureDetector::new()
                        .behavior(HitTestBehavior::Opaque)
                        .on_tap(move |_ctx| chosen.set(chosen.get() + 1))
                        .child(SizedBox::new(40.0, 20.0)),
                )
                .boxed()
        });
        let toolbar = narrow_buttons(ToolbarPages::new(commands.to_vec()));
        let mut t = Tester::mount_in(
            WidgetsApp::new(Directionality::new(
                direction,
                Align::new(Alignment::TOP_LEFT).child(toolbar),
            )),
            TestWindow::new(WindowSpec::new(100, 200)),
        );
        let first = ["a", "b", "More"];
        let second = ["Back", "c", "d", "More"];
        let last = ["Back", "e"];
        stroke(&mut t, "a", back, 5);
        assert_eq!(shown(&mut t), first, "{direction:?}: none before the first");
        stroke(&mut t, "a", on / 40.0, 60);
        assert_eq!(shown(&mut t), first, "{direction:?}: too slow to turn");
        stroke(&mut t, "a", on, 5);
        assert_eq!(shown(&mut t), second, "{direction:?}");
        stroke(&mut t, "c", on, 5);
        assert_eq!(shown(&mut t), last, "{direction:?}");
        stroke(&mut t, "e", on, 5);
        assert_eq!(shown(&mut t), last, "{direction:?}: none after the last");
        stroke(&mut t, "e", back, 5);
        assert_eq!(shown(&mut t), second, "{direction:?}");
        assert_eq!(chosen.get(), 0, "{direction:?}: a fling is no tap");
        t.expect_finding(
            flui_protocol::audit::AuditRule::NoKeyboard,
            "a toolbar alone, without the text whose keys do the same",
        );
        t.finish();
    }
}

/// The opacity of the toolbar's page and the width its box runs through.
fn fade_and_width(t: &mut Tester) -> (f64, f64) {
    let fades = t
        .frame()
        .read_all::<Mounted<RenderAnimatedOpacity>, f64>(|fade| fade.configuration().opacity());
    let [(_, opacity)] = <[_; 1]>::try_from(fades).expect("one fade");
    let sized = t
        .frame()
        .only::<Mounted<RenderAnimatedSize>>()
        .expect("one animated size");
    (opacity, sized.size.expect("the box is laid out").width)
}

/// Presses the middle of the button named `label` and lets it go, with no time
/// passing after.
fn quick_tap(t: &mut Tester, label: &str) {
    let at = t.rect(&find::button(label)).center();
    let finger = HeldPointer::touch();
    finger.press(t, at);
    finger.release(t);
}

/// With a transition a page fades out over its duration while it is still the
/// one shown, then the next fades in while the box runs to its width.
///
/// Red-check: turn the page as the fade begins; leave the next page faded out;
/// size the box at once.
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -            self.fade.reverse()
/// +            self.show_wanted(); self.fade.reverse()
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -                        .duration(view.transition)
/// +                        .duration(Duration::ZERO)
/// ```
#[test]
pub(crate) fn a_toolbar_with_a_transition_fades_between_its_pages() {
    let mut t =
        mount(narrow_buttons(ToolbarPages::new(items(5))).transition(Duration::from_millis(100)));
    assert_eq!(fade_and_width(&mut t), (1.0, 90.0), "at rest");
    stroke(&mut t, "a", -20.0, 5);
    t.pump_for(Duration::from_millis(300));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    assert_eq!(fade_and_width(&mut t), (1.0, 100.0));

    quick_tap(&mut t, "More");
    t.pump_for(Duration::from_millis(50));
    let (opacity, width) = fade_and_width(&mut t);
    assert!((0.2..0.8).contains(&opacity), "half faded out: {opacity}");
    assert_eq!(width, 100.0, "the width waits for the page");
    assert_eq!(
        shown(&mut t),
        ["Back", "c", "d", "More"],
        "the page that fades out is the one shown"
    );

    t.pump_for(Duration::from_millis(100));
    let (opacity, width) = fade_and_width(&mut t);
    assert!((0.1..0.9).contains(&opacity), "half faded in: {opacity}");
    assert!(width > 50.0 && width < 100.0, "on its way to 50: {width}");
    assert_eq!(shown(&mut t), ["Back", "e"]);

    t.pump_for(Duration::from_millis(200));
    assert_eq!(fade_and_width(&mut t), (1.0, 50.0));
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// Every step within one fade counts: two on turn two pages, one on and one
/// back bring the page back with no turn, and new items show their first page at
/// full strength.
///
/// Red-check: count a step from the page still shown; fade out toward the page
/// that is shown; leave a new toolbar's page faded.
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        let from = self.wanted.get().min(last);
/// +        let from = self.shown.get().min(last);
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        let run = if page == self.shown.get().min(last) {
/// +        let run = if false {
/// ```
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -            self.pager.settle_on(0);
/// +            self.pager.turn_to(0, 0);
/// ```
#[test]
pub(crate) fn steps_within_a_toolbar_s_fade_all_count() {
    let toolbar = |count| {
        narrow_buttons(ToolbarPages::new(items(count))).transition(Duration::from_millis(100))
    };
    let mut t = mount(toolbar(5));
    quick_tap(&mut t, "More");
    t.pump_for(Duration::from_millis(30));
    quick_tap(&mut t, "More");
    t.pump_for(Duration::from_millis(400));
    assert_eq!(shown(&mut t), ["Back", "e"], "two steps turn two pages");

    quick_tap(&mut t, "Back");
    t.pump_for(Duration::from_millis(400));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    quick_tap(&mut t, "More");
    t.pump_for(Duration::from_millis(50));
    quick_tap(&mut t, "Back");
    let (faded, _) = fade_and_width(&mut t);
    t.pump_for(Duration::from_millis(40));
    let (opacity, _) = fade_and_width(&mut t);
    assert!(opacity > faded, "the page comes back at once: {opacity}");
    t.pump_for(Duration::from_millis(400));
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);

    quick_tap(&mut t, "More");
    t.pump_for(Duration::from_millis(50));
    t.replace_root(app(toolbar(4)));
    assert_eq!(fade_and_width(&mut t).0, 1.0, "new items show at once");
    t.pump_for(Duration::from_millis(400));
    assert_eq!(shown(&mut t), ["a", "b", "More"]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// A step back and one on within a fade bring the page back where a wider
/// toolbar shows its last page in place of a later one.
///
/// Red-check: compare with the page asked for, not the one that shows.
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -        let run = if page == self.shown.get().min(last) {
/// +        let run = if page == self.shown.get() {
/// ```
#[test]
pub(crate) fn a_widened_toolbar_keeps_the_page_two_steps_return_to() {
    let root = |width| {
        let toolbar =
            narrow_buttons(ToolbarPages::new(items(5))).transition(Duration::from_millis(400));
        let room = SizedBox::width(width).child(toolbar);
        WidgetsApp::new(Align::new(Alignment::TOP_LEFT).child(room))
    };
    let mut t = Tester::mount_in(root(100.0), TestWindow::new(WindowSpec::new(200, 200)));
    for _ in 0..2 {
        quick_tap(&mut t, "More");
        t.pump_for(Duration::from_millis(1000));
    }
    assert_eq!(shown(&mut t), ["Back", "e"], "the third page");
    t.replace_root(root(130.0));
    t.pump_for(Duration::from_millis(1000));
    assert_eq!(shown(&mut t), ["Back", "d", "e"], "two pages hold them");

    quick_tap(&mut t, "Back");
    t.pump_for(Duration::from_millis(30));
    // "More" is not on the last page: a fling steps on.
    stroke(&mut t, "d", -20.0, 5);
    let (faded, _) = fade_and_width(&mut t);
    t.pump_for(Duration::from_millis(40));
    let (opacity, _) = fade_and_width(&mut t);
    assert!(opacity > faded, "the page comes back: {faded} to {opacity}");
    t.pump_for(Duration::from_millis(1000));
    assert_eq!(shown(&mut t), ["Back", "d", "e"]);
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// Under reduced motion a step turns the page at once, with no frame of an
/// empty bar and at the page's own width.
///
/// Red-check: fade whatever the user asked for.
/// ```diff
/// src/text/selection_menu/toolbar_pages.rs
/// -            !view.transition.is_zero() && MediaQuery::motion_of(ctx) != Some(MotionPolicy::Reduce);
/// +            !view.transition.is_zero();
/// ```
#[test]
pub(crate) fn under_reduced_motion_a_toolbar_turns_its_page_at_once() {
    let mut t =
        mount(narrow_buttons(ToolbarPages::new(items(5))).transition(Duration::from_millis(100)));
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    quick_tap(&mut t, "More");
    assert_eq!(shown(&mut t), ["Back", "c", "d", "More"]);
    assert!(
        t.frame()
            .render_all::<Mounted<RenderAnimatedOpacity>>()
            .is_empty(),
        "nothing fades"
    );
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "a toolbar alone, without the text whose keys do the same",
    );
    t.finish();
}

/// The plain buttons of a toolbar are as wide and as tall as a finger needs, though their glyph is
/// narrower.
///
/// Red-check: let a button be as small as its glyph and the room around it.
/// ```diff
/// src/text/selection_menu/mod.rs
/// -const MIN_TARGET: f64 = 44.0;
/// +const MIN_TARGET: f64 = 0.0;
/// ```
#[test]
pub(crate) fn a_plain_button_is_as_large_as_a_finger_needs() {
    let mut pages = mount(ToolbarPages::new(items(5)));
    let mut row = Tester::mount_in(
        WidgetsApp::new(Align::new(Alignment::TOP_LEFT).child(ToolbarItems::new(items(5)))),
        TestWindow::new(WindowSpec::new(100, 200)),
    );
    for (t, label) in [(&mut pages, "More"), (&mut row, "More")] {
        let button = t.rect(&find::button(label));
        assert!(
            button.width >= 44.0 && button.height >= 44.0,
            "{label}: {button:?}"
        );
    }
    for t in [pages, row] {
        t.finish_unchecked("a toolbar alone, without the text whose keys do the same");
    }
}
