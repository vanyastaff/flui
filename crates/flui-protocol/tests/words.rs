//! How a locator and a condition read in a message: in words, with the terms of the outline.

use flui_protocol::events::{EventFilter, EventName};
use flui_protocol::geometry::LogicalPoint;
use flui_protocol::input::{InputCount, InputKind};
use flui_protocol::locator::{Locator, Pick, StateFilter, Target, TextMatch};
use flui_protocol::tree::{ElementId, ElementRef, WindowId};
use flui_protocol::wait::{Condition, Expectation};
use flui_protocol::wire::{CheckedState, Role};

/// The `nth` window's handle.
fn window(nth: u32) -> WindowId {
    WindowId::nth(nth).expect("the handle is nonzero")
}

/// The states `set` asks for.
fn state(set: fn(&mut StateFilter)) -> StateFilter {
    let mut state = StateFilter::default();
    set(&mut state);
    state
}

#[test]
fn a_locator_reads_as_the_element_it_asks_for() {
    let button = || Locator::role(Role::Button);

    let table = [
        (Locator::named("Buy"), r#"element "Buy""#),
        (button().name("Buy"), r#"button "Buy""#),
        (
            button().name_matching(TextMatch::contains("uy").ignoring_case()),
            r#"button [name containing "uy" in any case]"#,
        ),
        (
            button().name_matching(TextMatch::exact("buy").ignoring_case()),
            r#"button "buy" in any case"#,
        ),
        (Locator::identifier("buy"), r#"element [identifier="buy"]"#),
        (
            Locator::role(Role::TextInput)
                .value(TextMatch::exact("3"))
                .description(TextMatch::prefix("How")),
            r#"text_input [value="3"] [description starting with "How"]"#,
        ),
        (
            button().state(state(|state| {
                state.checked = Some(CheckedState::Mixed);
                state.disabled = Some(false);
                state.focused = Some(true);
                state.expanded = Some(false);
                state.selected = Some(false);
            })),
            "button [mixed] [enabled] [focused] [collapsed] [not selected]",
        ),
        (
            button()
                .name("Buy")
                .within(Locator::role(Role::List).name("Cart").in_window(window(2))),
            r#"button "Buy" in list "Cart" in w2"#,
        ),
        (
            Locator::role(Role::ListItem).has(button().name("Remove")),
            r#"list_item with button "Remove" inside"#,
        ),
        (
            Locator::role(Role::ListItem)
                .has(button().within(Locator::named("Tools")))
                .within(Locator::named("Cart")),
            r#"list_item with (button in element "Tools") inside in element "Cart""#,
        ),
        (Locator::root(), "root"),
        (button().pick(Pick::First), "the first button"),
        (button().pick(Pick::Last), "the last button"),
        (button().pick(Pick::Nth(2)), "number 3 of button"),
        (
            button().name("A\u{1b}[2J\n\"B\""),
            r#"button "A\u{1b}[2J\n\"B\"""#,
        ),
    ];
    for (locator, words) in table {
        assert_eq!(locator.to_string(), words, "{locator:?}");
    }
}

#[test]
fn a_target_reads_as_the_handle_the_words_or_the_place() {
    let element = ElementRef::new(window(1), ElementId::nth(12).expect("nonzero"));
    assert_eq!(Target::from(element).to_string(), "w1/e12");
    let named = Target::from(Locator::named("Buy"));
    assert_eq!(named.to_string(), r#"element "Buy""#);
    let point = Target::Point {
        window: window(1),
        at: LogicalPoint::new(120.5, 48.0),
    };
    assert_eq!(point.to_string(), "120.5, 48 in w1");
}

#[test]
fn a_condition_reads_as_what_is_waited_for() {
    let saved = || Locator::named("Saved");
    let expects = |expect| Condition::Matches {
        locator: saved(),
        expect,
    };
    let table = [
        (Condition::Appears(saved()), r#"element "Saved" appears"#),
        (Condition::Gone(saved()), r#"element "Saved" is gone"#),
        (
            expects(Expectation::Name(TextMatch::contains("a"))),
            r#"element "Saved" has name containing "a""#,
        ),
        (
            expects(Expectation::Value(TextMatch::exact("3"))),
            r#"element "Saved" has value "3""#,
        ),
        (
            expects(Expectation::Description(TextMatch::exact("3"))),
            r#"element "Saved" has description "3""#,
        ),
        (
            expects(Expectation::State(state(|state| {
                state.checked = Some(CheckedState::False);
                state.disabled = Some(true);
            }))),
            r#"element "Saved" is unchecked, disabled"#,
        ),
        (
            expects(Expectation::Count(3)),
            r#"element "Saved" matches 3 elements"#,
        ),
        (
            expects(Expectation::Count(1)),
            r#"element "Saved" matches 1 element"#,
        ),
        (
            expects(Expectation::State(StateFilter::default())),
            r#"element "Saved" is in any state"#,
        ),
        (
            expects(Expectation::Focused),
            r#"element "Saved" is focused"#,
        ),
        (
            expects(Expectation::Visible),
            r#"element "Saved" is visible"#,
        ),
        (Condition::Settled, "the app is settled"),
        (Condition::Frames(1), "1 frame is shown"),
        (Condition::Frames(3), "3 frames are shown"),
        (
            Condition::Event(EventFilter::new(EventName::WindowOpened)),
            "`window.opened` comes",
        ),
        (
            Condition::Input(InputCount::new(InputKind::PointerDown, 2)),
            "`pointer_down` has come 2 times",
        ),
        (Condition::Typed(4), "4 units of text are typed"),
        (
            Condition::All(vec![
                Condition::Settled,
                Condition::Any(vec![Condition::Appears(saved()), Condition::Frames(3)]),
            ]),
            r#"the app is settled and (element "Saved" appears or 3 frames are shown)"#,
        ),
    ];
    for (condition, words) in table {
        assert_eq!(condition.to_string(), words, "{condition:?}");
    }
}
