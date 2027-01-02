//! The scenario `Tester`'s verbs, matchers and reads through its public API (ADR-0400 §2): each
//! gesture reaches the element it names, a matcher lowers to the condition its name says, a
//! strict `Find<One>` holds only of one element, and the reads answer from the published tree.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use flui_interaction::pointer::HitTestBehavior;
use flui_platform::TargetPlatform;
use flui_protocol::input::{Direction, TypeMode};
use flui_protocol::locator::StateFilter;
use flui_protocol::wait::UnsettledReason;
use flui_protocol::wire::Role;
use flui_semantics::{SemanticsRole, Toggled};
use flui_testing::scenario::matcher::{self, Matcher};
use flui_testing::scenario::{Find, Locator, TestError, TestWindow, Tester, WindowSpec, find};
use flui_view::prelude::*;
use flui_widgets::{
    Column, EditableText, GestureDetector, ListView, RawButton, Semantics, SizedBox, Text,
    TextEditingController,
};

use crate::ticking::Ticking;

/// A pad named "Pad" that counts its taps and its long presses.
fn pad() -> (Tester, Rc<Cell<u32>>, Rc<Cell<u32>>) {
    let taps = Rc::new(Cell::new(0));
    let long_presses = Rc::new(Cell::new(0));
    let (tapped, held) = (Rc::clone(&taps), Rc::clone(&long_presses));
    let t = Tester::mount(
        Semantics::new().container(true).label("Pad").child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_| tapped.set(tapped.get() + 1))
                .on_long_press(move |_| held.set(held.get() + 1))
                .child(SizedBox::new(80.0, 40.0)),
        ),
    );
    (t, taps, long_presses)
}

/// A list "Items" of 100 rows 20 px tall, "Item 0" to "Item 99", in a viewport 200 px tall, on
/// a touch platform, whose primary pointer a drag scrolls with.
fn items() -> Tester {
    let rows = ListView::builder(100, 20.0, |index| {
        Some(
            SizedBox::new(200.0, 20.0)
                .child(Text::new(format!("Item {index}")))
                .into_view()
                .boxed(),
        )
    })
    .semantics_label("Items");
    Tester::mount_in(
        Column::new((SizedBox::new(200.0, 200.0).child(rows),)),
        TestWindow::new(WindowSpec::new(200, 300).platform(TargetPlatform::Android)),
    )
}

/// Whether the row `name` is built and part of it lies inside the list's viewport.
fn in_view(t: &mut Tester, name: &str) -> bool {
    if t.find_all(&find::text(name).all()).is_empty() {
        return false;
    }
    let list = t.rect(&find::text("Items"));
    let row = t.rect(&find::text(name));
    row.y + row.height > list.y && row.y < list.y + list.height
}

#[test]
fn a_tap_and_a_long_press_reach_the_element_they_name() {
    let (mut t, taps, long_presses) = pad();
    t.tap(&find::text("Pad"));
    assert_eq!((taps.get(), long_presses.get()), (1, 0), "a tap");
    t.long_press(&find::text("Pad"));
    assert_eq!(
        (taps.get(), long_presses.get()),
        (1, 1),
        "a long press, and no tap"
    );
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "its detector stands alone, with no focus of its own",
    );
    t.finish();
}

/// A secondary tap is a right click: it reaches the element's secondary-tap recognizer and not
/// its tap recognizer, and a primary tap reaches the tap recognizer alone.
///
/// Red-check: `secondary_tap` sending the primary button counts a tap and no
/// click.
/// ```diff
/// src/scenario/tester.rs
/// -        params.button = PointerButton::Secondary;
/// ```
#[test]
fn a_secondary_tap_is_a_right_click_and_a_tap_is_not() {
    let (clicks, taps) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (clicked, tapped) = (Rc::clone(&clicks), Rc::clone(&taps));
    let mut t = Tester::mount(
        Semantics::new().container(true).label("Note").child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(move |_| tapped.set(tapped.get() + 1))
                .essential_gestures("the gesture is under test")
                .on_secondary_tap(move |_| clicked.set(clicked.get() + 1))
                .child(SizedBox::new(80.0, 40.0)),
        ),
    );
    t.secondary_tap(&find::text("Note"));
    assert_eq!((clicks.get(), taps.get()), (1, 0), "a right click");
    t.tap(&find::text("Note"));
    assert_eq!((clicks.get(), taps.get()), (1, 1), "a primary tap");
    t.expect_finding(
        flui_protocol::audit::AuditRule::NoKeyboard,
        "its detector stands alone, with no focus of its own",
    );
    t.finish();
}

/// A secondary tap has no semantic form: a policy that requires the semantic path refuses the
/// step as `not_supported`, by its verb, and no click reaches the element; the panicking form
/// raises that refusal.
///
/// Red-check: `secondary_tap` dropping the error of `try_secondary_tap`
/// returns quietly.
/// ```diff
/// src/scenario/tester.rs
/// -        if let Err(error) = self.try_secondary_tap(find) {
/// -            error.raise();
/// -        }
/// +        drop(self.try_secondary_tap(find));
/// ```
/// Red-check: a step named otherwise names another verb.
/// ```diff
/// src/scenario/tester.rs
/// -        let step = self.step("secondary_tap", Location::caller());
/// +        let step = self.step("tap", Location::caller());
/// ```
/// Red-check: `gestures::tap_action` giving the secondary button an action
/// answers `action_unsupported` instead.
/// ```diff
/// /crates/flui-protocol/src/input/gestures.rs
/// -    (button == PointerButton::Primary).then_some(ActionName::Invoke)
/// +    Some(ActionName::Invoke).filter(|_| button != PointerButton::Middle)
/// ```
#[test]
fn a_secondary_tap_has_no_semantic_form() {
    use flui_protocol::error::ErrorCode;
    use flui_protocol::input::{GestureOptions, InputPath, InputPolicy};

    let clicks = Rc::new(Cell::new(0));
    let clicked = Rc::clone(&clicks);
    let mut t = Tester::mount(
        Semantics::new().container(true).label("Note").child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .on_tap(|_| {})
                .essential_gestures("the gesture is under test")
                .on_secondary_tap(move |_| clicked.set(clicked.get() + 1))
                .child(SizedBox::new(80.0, 40.0)),
        ),
    );
    let semantic = || {
        let mut options = GestureOptions::default();
        options.via = Some(InputPolicy::require(InputPath::Semantic));
        options
    };
    let refused = t.with(semantic()).try_secondary_tap(&find::text("Note"));
    let Err(TestError::NotSupported {
        error, diagnosis, ..
    }) = &refused
    else {
        panic!("a required semantic path refuses a secondary tap: {refused:?}");
    };
    assert_eq!(error.code, ErrorCode::NotSupported, "{error:?}");
    assert_eq!(diagnosis.verb, "secondary_tap");
    assert_eq!(clicks.get(), 0, "nothing reached the element");

    let payload = flui_foundation::panic::catch(|| {
        t.with(semantic()).secondary_tap(&find::text("Note"));
    })
    .expect_err("the panicking form raises the refusal");
    let message = payload.text().unwrap_or_default().to_owned();
    assert!(message.contains("`secondary_tap`"), "{message}");
    assert_eq!(clicks.get(), 0);
}

/// A drag presses on the element its first find names and drops on the second's: from "Item 4"
/// onto "Item 1" the list scrolls up by their distance, less at most the slop the recognizer
/// takes. The other way round, at the top of the list, nothing scrolls.
#[test]
fn a_drag_moves_what_it_picks_up_onto_where_it_drops_it() {
    let mut t = items();
    let before = t.rect(&find::text("Item 4"));
    let onto = t.rect(&find::text("Item 1"));
    t.drag(&find::text("Item 4"), &find::text("Item 1"));
    t.settle();
    let after = t.rect(&find::text("Item 4"));
    let scrolled = before.y - after.y;
    let distance = before.y - onto.y;
    assert!(
        scrolled > distance / 2.0 && scrolled <= distance,
        "the list scrolled up by about the drag's distance: {before:?} -> {after:?}, \
         Item 1 at {onto:?}"
    );
    t.finish();

    let mut t = items();
    t.drag(&find::text("Item 1"), &find::text("Item 4"));
    t.settle();
    assert_eq!(
        t.rect(&find::text("Item 4")),
        before,
        "a drag down at the top of the list scrolls nothing"
    );
    t.finish();
}

/// A fling ends fast, so the list runs on past its 80 px stroke: "Item 9", which the stroke
/// alone would leave in view, leaves the viewport.
#[test]
fn a_fling_runs_the_list_on_past_its_stroke() {
    let mut t = items();
    assert!(in_view(&mut t, "Item 9"));
    t.fling(&find::text("Items"), Direction::Up);
    t.settle();
    assert!(!in_view(&mut t, "Item 9"), "Item 9 left the viewport");
    t.finish();
}

/// A swipe ends slowly, so what it scrolls stops with it: the list stands where the stroke left it, short of
/// where a fling takes it.
#[test]
fn a_swipe_scrolls_the_list_no_further_than_its_stroke() {
    let mut t = items();
    let top = |t: &mut Tester| t.rect(&find::text("Item 5")).y;
    let before = top(&mut t);
    t.swipe(&find::text("Items"), Direction::Up);
    let after = top(&mut t);
    assert!(after < before, "the list went up: {before} to {after}");
    t.settle();
    assert!((top(&mut t) - after).abs() < 0.5, "and stays there");
    t.finish();
}

/// Two taps of `double_tap` are one double tap to what listens for one.
#[test]
fn a_double_tap_is_one_gesture_of_two_taps() {
    let doubles = Rc::new(Cell::new(0));
    let heard = Rc::clone(&doubles);
    let mut t = Tester::mount(
        Semantics::new().container(true).label("Pad").child(
            GestureDetector::new()
                .behavior(HitTestBehavior::Opaque)
                .essential_gestures("the gesture is under test")
                .on_double_tap(move |_| heard.set(heard.get() + 1))
                .child(SizedBox::new(80.0, 40.0)),
        ),
    );
    t.double_tap(&find::text("Pad"));
    t.settle();
    assert_eq!(doubles.get(), 1);
    t.finish();
}

/// `press_keys_on` moves the focus to the field it names and its keys go there.
#[test]
fn keys_pressed_on_a_field_go_to_it_and_not_to_the_one_in_focus() {
    let field = |name: &'static str| {
        let focus = flui_interaction::focus::FocusNode::with_debug_label(name);
        let editor = EditableText::new(TextEditingController::new(), focus).semantic_label(name);
        SizedBox::new(300.0, 40.0).child(editor)
    };
    let mut t = Tester::mount(Column::new((field("Title"), field("Body"))));
    let named = |name: &str| Find::from_locator(Locator::role(Role::TextInput).name(name));
    t.type_text(&named("Title"), "ab");
    t.type_text(&named("Body"), "cd");
    t.press_keys_on(&named("Title"), &["Backspace"]);
    t.expect(&named("Title"), matcher::focused());
    t.expect(&named("Title"), matcher::value("a"));
    t.expect(&named("Body"), matcher::value("cd"));
    let missing = t.try_press_keys_on(&find::text("Nowhere"), &["Tab"]);
    assert!(missing.is_err(), "{missing:?}");
    t.finish();
}

/// `scroll_into_view` scrolls a row built past the viewport into it, and `scroll_until_visible`
/// scrolls a scrollable a viewport at a time until a row not built yet shows.
#[test]
fn a_scroll_brings_the_element_it_names_into_view() {
    let mut t = items();
    assert!(
        !t.find_all(&find::text("Item 14").all()).is_empty() && !in_view(&mut t, "Item 14"),
        "Item 14 is built past the viewport"
    );
    t.scroll_into_view(&find::text("Item 14"));
    t.settle();
    assert!(in_view(&mut t, "Item 14"));

    assert!(
        t.find_all(&find::text("Item 60").all()).is_empty(),
        "Item 60 is not built"
    );
    t.scroll_until_visible(&find::text("Items"), &find::text("Item 60"));
    t.settle();
    assert!(in_view(&mut t, "Item 60"));
    t.finish();
}

#[test]
fn typed_text_takes_the_place_of_what_its_field_holds_or_goes_in_at_the_caret() {
    let field = EditableText::new(
        TextEditingController::new(),
        flui_interaction::focus::FocusNode::with_debug_label("title"),
    )
    .semantic_label("Title");
    let mut t = Tester::mount(SizedBox::new(300.0, 40.0).child(field));
    let title = find::role(Role::TextInput);
    t.type_text(&title, "Notes");
    t.expect(&title, matcher::value("Notes"));
    t.expect(&title, matcher::focused());
    // Typed again it takes the place of what the field holds; inserted, it goes in at the caret.
    t.type_text(&title, "Notes");
    t.expect(&title, matcher::value("Notes"));
    t.type_text_with(&title, " on Rust", TypeMode::Insert);
    t.expect(&title, matcher::value("Notes on Rust"));
    t.type_text(&title, "");
    t.expect(&title, matcher::value(""));
    t.finish();
}

/// "Once"; two "Twice"; a button "Go" and a disabled one "Off"; a checked box "Agree"; and
/// "Volume", with a value and a description; and "Tiny", laid out with no size, so never shown.
fn catalog() -> Tester {
    Tester::mount(Column::new((
        Text::new("Once"),
        Text::new("Twice"),
        Text::new("Twice"),
        RawButton::new(Text::new("Go")).on_pressed(|_| {}),
        RawButton::new(Text::new("Off")),
        Semantics::new()
            .container(true)
            .label("Agree")
            .checkbox(Toggled::On)
            .child(SizedBox::new(20.0, 20.0)),
        Semantics::new()
            .container(true)
            .label("Volume")
            .role(SemanticsRole::SpinButton)
            .value("7 of 10")
            .hint("Turn it up")
            .child(SizedBox::new(20.0, 20.0)),
        SizedBox::new(0.0, 0.0).child(
            Semantics::new()
                .container(true)
                .label("Tiny")
                .child(SizedBox::new(20.0, 20.0)),
        ),
    )))
}

/// What a row of the matcher table expects of: one element, or every match.
enum Subject {
    One(Find),
    Many(Find<flui_testing::scenario::find::Many>),
}

/// Each matcher on the catalog, holding or not as its name says. A strict `Find<One>` holds
/// only of one element: "Twice" matches two, so neither `exists` nor `name` holds of it until a
/// pick or `all` says which.
#[test]
fn each_matcher_holds_exactly_where_its_name_says() {
    use Subject::{Many, One};

    let mut disabled = StateFilter::default();
    disabled.disabled = Some(true);
    let rows: Vec<(&str, Subject, Matcher, bool)> = vec![
        (
            "one exists",
            One(find::text("Once")),
            matcher::exists(),
            true,
        ),
        (
            "two are not one",
            One(find::text("Twice")),
            matcher::exists(),
            false,
        ),
        (
            "two exist",
            Many(find::text("Twice").all()),
            matcher::exists(),
            true,
        ),
        (
            "the first of two",
            One(find::text("Twice").all().first()),
            matcher::exists(),
            true,
        ),
        (
            "a count",
            Many(find::text("Twice").all()),
            matcher::count(2),
            true,
        ),
        (
            "a wrong count",
            Many(find::text("Twice").all()),
            matcher::count(3),
            false,
        ),
        ("gone", One(find::text("Never")), matcher::gone(), true),
        ("not gone", One(find::text("Once")), matcher::gone(), false),
        (
            "a name of one",
            One(find::text("Once")),
            matcher::name("Once"),
            true,
        ),
        (
            "a name of two is not of one",
            One(find::text("Twice")),
            matcher::name("Twice"),
            false,
        ),
        (
            "a name of all",
            Many(find::text("Twice").all()),
            matcher::name("Twice"),
            true,
        ),
        ("enabled", One(find::button("Go")), matcher::enabled(), true),
        (
            "disabled",
            One(find::button("Off")),
            matcher::disabled(),
            true,
        ),
        (
            "not disabled",
            One(find::button("Go")),
            matcher::disabled(),
            false,
        ),
        (
            "a state",
            One(find::button("Off")),
            matcher::state(disabled),
            true,
        ),
        (
            "checked",
            One(find::text("Agree")),
            matcher::checked(),
            true,
        ),
        (
            "not checked",
            One(find::text("Once")),
            matcher::checked(),
            false,
        ),
        (
            "a value",
            One(find::text("Volume")),
            matcher::value("7 of 10"),
            true,
        ),
        (
            "a wrong value",
            One(find::text("Volume")),
            matcher::value("7"),
            false,
        ),
        (
            "a value containing",
            One(find::text("Volume")),
            matcher::value_contains("of"),
            true,
        ),
        (
            "a description",
            One(find::text("Volume")),
            matcher::description("Turn it up"),
            true,
        ),
        (
            "a wrong description",
            One(find::text("Volume")),
            matcher::description("Turn it down"),
            false,
        ),
        ("visible", One(find::text("Once")), matcher::visible(), true),
        (
            "published unshown",
            One(find::text("Tiny")),
            matcher::exists(),
            true,
        ),
        (
            "not visible",
            One(find::text("Tiny")),
            matcher::visible(),
            false,
        ),
        (
            "a state not held",
            One(find::button("Go")),
            matcher::state(disabled),
            false,
        ),
        (
            "not focused",
            One(find::text("Once")),
            matcher::focused(),
            false,
        ),
        (
            "all",
            One(find::button("Go")),
            matcher::all([matcher::exists(), matcher::enabled()]),
            true,
        ),
        (
            "not all",
            One(find::button("Go")),
            matcher::all([matcher::enabled(), matcher::disabled()]),
            false,
        ),
        (
            "any",
            One(find::button("Go")),
            matcher::any([matcher::disabled(), matcher::enabled()]),
            true,
        ),
        (
            "not any",
            One(find::button("Go")),
            matcher::any([matcher::disabled(), matcher::checked()]),
            false,
        ),
    ];
    let mut t = catalog();
    let wrong: Vec<&str> = rows
        .into_iter()
        .filter_map(|(row, subject, matcher, holds)| {
            let held = match &subject {
                One(find) => t.try_expect(find, matcher),
                Many(find) => t.try_expect(find, matcher),
            }
            .is_ok();
            (held != holds).then_some(row)
        })
        .collect();
    assert_eq!(
        wrong,
        Vec::<&str>::new(),
        "rows whose matcher held otherwise"
    );
    t.finish();
}

/// The reads answer from the published tree: every match of a `Find<Many>`, the one match's
/// rectangle, the whole tree, and the settled frame.
#[test]
fn the_reads_answer_from_the_published_tree() {
    let mut t = catalog();
    assert_eq!(t.find_all(&find::text("Twice").all()).len(), 2);
    let once = t.rect(&find::text("Once"));
    assert!(
        once.width > 0.0 && once.height > 0.0 && once.x >= 0.0 && once.y >= 0.0,
        "{once:?}"
    );
    let tree = t.snapshot();
    assert!(
        tree.nodes
            .iter()
            .any(|node| node.name.as_deref() == Some("Volume")),
        "{}",
        flui_protocol::tree::outline(&tree.nodes)
    );
    assert!(
        matches!(
            t.try_read(&find::text("Twice")),
            Err(TestError::Ambiguous { matched: 2, .. })
        ),
        "a strict read of two"
    );
    let settled = t.wait_settled();
    assert_eq!(
        settled.frame,
        flui_protocol::client::Connection::now(t.connection()).frame
    );
    t.finish();
}

/// `settle` ends on a still frame and fails, naming the ticker, on a repeating animation;
/// `freeze_at` holds that animation's frame at an instant and names what still runs.
#[test]
fn settle_names_a_repeating_animation_and_freeze_at_holds_its_frame() {
    let mut t = catalog();
    let still = t.settle().frame();
    assert_eq!(
        still,
        flui_protocol::client::Connection::now(t.connection()).frame
    );
    t.finish();

    let mut t = Tester::mount(Ticking);
    let Err(TestError::NotSettled { diagnosis, .. }) =
        t.try_settle().map(|settled| settled.frame())
    else {
        panic!("a repeating animation never settles");
    };
    assert!(
        diagnosis
            .unsettled
            .iter()
            .any(|cause| cause.reason == UnsettledReason::Ticker),
        "{diagnosis}"
    );
    drop(diagnosis);
    let before = flui_protocol::client::Connection::now(t.connection()).frame;
    let frozen = t.freeze_at(Duration::from_millis(500));
    assert!(frozen.frame() > before, "the clock ran to the instant");
    assert!(
        frozen.ticking(),
        "the ticker still runs at the frozen frame"
    );
    t.finish_unchecked("a repeating animation never settles");
}

/// Soft expectations inside `checks` are kept, not raised, so the body runs on; their list is
/// raised once when it returns.
#[test]
fn checks_raise_every_soft_failure_once_the_body_returns() {
    let mut t = catalog();
    let reached = Cell::new(false);
    let payload = flui_foundation::panic::catch(|| {
        t.checks(|c| {
            c.expect(&find::text("Missing"), matcher::exists());
            c.expect(&find::text("Once"), matcher::exists());
            c.expect(&find::text("Absent"), matcher::exists());
            reached.set(true);
        });
    })
    .expect_err("the soft failures are raised");
    let message = payload.text().unwrap_or_default().to_owned();
    assert!(reached.get(), "a soft failure does not stop the body");
    assert!(
        message.contains("2 soft failure(s)")
            && message.contains("Missing")
            && message.contains("Absent"),
        "{message}"
    );
}

/// Every `Tester` verb is classified by ADR-0403 §3 as either a method verb (sending one
/// protocol method whose name is its `member` or `group_member`) or a kit verb (composing
/// methods, moving the clock, or projecting an answer).
///
/// Fails if a method verb sends a protocol method whose wire name does not match the verb's
/// name (`member` or `group_member`), or if a kit verb collides with a method verb.
#[test]
fn every_method_verb_is_its_methods_member() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use flui_protocol::audit::AuditRule;
    use flui_protocol::client::{ActionReport, CallError, ClockReading, Connection, EndChecks};
    use flui_protocol::error::{ErrorCode, ErrorObject};
    use flui_protocol::input::{ActionSequence, Direction};
    use flui_protocol::inspect::InspectLevel;
    use flui_protocol::method::WindowMethod;
    use flui_protocol::report::UnpassedCheck;
    use flui_protocol::tree::WindowId;
    use flui_protocol::wait::{Condition, WaitOutcome};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum VerbKind {
        Method,
        Kit,
    }

    struct Recording {
        methods: Rc<RefCell<Vec<&'static str>>>,
    }

    impl Connection for Recording {
        fn window(&mut self) -> Result<WindowId, CallError> {
            Ok(WindowId::nth(1).expect("window id"))
        }

        fn call<M: WindowMethod>(&mut self, _params: M::Params) -> Result<M::Output, CallError> {
            self.methods.borrow_mut().push(M::NAME);
            Err(CallError::Failed(ErrorObject::new(
                ErrorCode::NotSupported,
                "recording stub",
            )))
        }

        fn wait(
            &mut self,
            condition: &Condition,
            _limit: Duration,
        ) -> Result<WaitOutcome, CallError> {
            let name = match condition {
                Condition::Settled => "wait.settled",
                _ => "wait.until",
            };
            self.methods.borrow_mut().push(name);
            Err(CallError::Failed(ErrorObject::new(
                ErrorCode::NotSupported,
                "recording stub",
            )))
        }

        fn perform(&mut self, _actions: &ActionSequence) -> Result<ActionReport, CallError> {
            self.methods.borrow_mut().push("input.inject");
            Err(CallError::Failed(ErrorObject::new(
                ErrorCode::NotSupported,
                "recording stub",
            )))
        }

        fn now(&self) -> ClockReading {
            ClockReading::new(Duration::ZERO, true)
        }

        fn finish(&mut self, _checks: &EndChecks) -> Vec<UnpassedCheck> {
            Vec::new()
        }
    }

    type Drive = fn(&mut Tester<Recording>);

    // Method verbs (ADR-0403 §3): each sends its single protocol method directly.
    let method_verbs: &[(&str, VerbKind, Drive)] = &[
        ("snapshot", VerbKind::Method, |t| {
            let _ = t.try_snapshot();
        }),
        ("inspect_widget_tree", VerbKind::Method, |t| {
            let _ = t.try_inspect_widget_tree(InspectLevel::Summary);
        }),
        ("inspect_render_tree", VerbKind::Method, |t| {
            let _ = t.try_inspect_render_tree(InspectLevel::Summary);
        }),
        ("tap", VerbKind::Method, |t| {
            let _ = t.try_tap(&find::button("Go"));
        }),
        ("double_tap", VerbKind::Method, |t| {
            let _ = t.try_double_tap(&find::button("Go"));
        }),
        ("long_press", VerbKind::Method, |t| {
            let _ = t.try_long_press(&find::button("Go"));
        }),
        ("swipe", VerbKind::Method, |t| {
            let _ = t.try_swipe(&find::button("Go"), Direction::Up);
        }),
        ("fling", VerbKind::Method, |t| {
            let _ = t.try_fling(&find::button("Go"), Direction::Down);
        }),
        ("scroll_into_view", VerbKind::Method, |t| {
            let _ = t.try_scroll_into_view(&find::button("Go"));
        }),
        ("scroll_until_visible", VerbKind::Method, |t| {
            let _ = t.try_scroll_until_visible(&find::text("List"), &find::button("Go"));
        }),
        ("type_text", VerbKind::Method, |t| {
            let _ = t.try_type_text(&find::text("Field"), "abc");
        }),
        ("press_keys", VerbKind::Method, |t| {
            let _ = t.try_press_keys(&["Enter"]);
        }),
        ("wait_settled", VerbKind::Method, |t| {
            let _ = t.try_wait_settled();
        }),
        ("audit", VerbKind::Method, |t| {
            let _ = t.try_audit(&[AuditRule::Unnamed]);
        }),
    ];

    // Kit verbs (ADR-0403 §3): compose methods, move the clock, or project an answer.
    let kit_verbs: &[(&str, VerbKind)] = &[
        ("read", VerbKind::Kit),
        ("find_all", VerbKind::Kit),
        ("is_visible", VerbKind::Kit),
        ("rect", VerbKind::Kit),
        ("explain", VerbKind::Kit),
        ("explain_against", VerbKind::Kit),
        ("expect_centred", VerbKind::Kit),
        ("expect_even_gaps", VerbKind::Kit),
        ("secondary_tap", VerbKind::Kit),
        ("drag", VerbKind::Kit),
        ("semantics_action", VerbKind::Kit),
        ("semantics_action_with", VerbKind::Kit),
        ("command", VerbKind::Kit),
        ("set_value", VerbKind::Kit),
        ("audit_text_scale", VerbKind::Kit),
        ("emulate", VerbKind::Kit),
        ("type_text_with", VerbKind::Kit),
        ("press_keys_on", VerbKind::Kit),
        ("compose", VerbKind::Kit),
        ("commit_composition", VerbKind::Kit),
        ("cancel_composition", VerbKind::Kit),
        ("expect", VerbKind::Kit),
        ("checks", VerbKind::Kit),
        ("pump", VerbKind::Kit),
        ("pump_for", VerbKind::Kit),
        ("settle", VerbKind::Kit),
        ("freeze_at", VerbKind::Kit),
        ("perform", VerbKind::Kit),
        ("replace_root", VerbKind::Kit),
        ("resize", VerbKind::Kit),
        ("measure", VerbKind::Kit),
        ("kill", VerbKind::Kit),
        ("storage", VerbKind::Kit),
        ("is_closed", VerbKind::Kit),
    ];

    let methods = Rc::new(RefCell::new(Vec::new()));
    let mut t = Tester::attach_any(Recording {
        methods: Rc::clone(&methods),
    });

    for &(verb, kind, drive) in method_verbs {
        assert_eq!(kind, VerbKind::Method);
        methods.borrow_mut().clear();
        drive(&mut t);
        let sent = methods.borrow();
        let method = sent
            .first()
            .copied()
            .unwrap_or_else(|| panic!("method verb `{verb}` sent no protocol method"));
        let (group, member) = method
            .split_once('.')
            .unwrap_or_else(|| panic!("protocol method `{method}` has no group.member form"));
        let group_member = format!("{group}_{member}");
        // `audit` maps to `audit.screen` (the group is the verb; `screen` is its only target).
        let matches_rule =
            verb == member || verb == group_member || (verb == "audit" && group == "audit");
        assert!(
            matches_rule,
            "method verb `{verb}` sent `{method}`, which is neither `{member}` nor `{group_member}`"
        );
    }

    for &(kit_verb, kind) in kit_verbs {
        assert_eq!(kind, VerbKind::Kit);
        assert!(
            !method_verbs.iter().any(|&(mv, _, _)| mv == kit_verb),
            "verb `{kit_verb}` cannot be both a method verb and a kit verb"
        );
    }

    t.finish_unchecked("recording stub has no live window");
}
