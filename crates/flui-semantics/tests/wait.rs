//! Wait conditions over the published tree (ADR-0238 §7, R18), through the public API: what
//! holds, what does not, and what the evaluation saw while deciding.

use flui_protocol::{events::EventFilter, events::EventName};
use flui_protocol::{
    input::InputCount, input::InputKind, locator::Locator, locator::StateFilter,
    locator::TextMatch, wait::Condition, wait::Expectation, wire::Role,
};
use flui_semantics::{
    EventSet, InputCounts, SemanticsRole, Toggled, WaitFacts, Watch, awaits_input, counts_frames,
};

use crate::fixture::{Fixture, placement};

const IDLE: WaitFacts = WaitFacts {
    frames: 0,
    settled: false,
    events: EventSet::EMPTY,
    input: InputCounts::NONE,
};

/// `IDLE` after the window emitted an event of each of `kinds`.
fn emitted(kinds: &[EventName]) -> WaitFacts {
    let mut events = EventSet::EMPTY;
    for kind in kinds {
        events.insert(*kind);
    }
    WaitFacts { events, ..IDLE }
}

/// The input of `kinds`, each key pressed typing a character.
fn delivered(kinds: &[InputKind]) -> WaitFacts {
    let mut input = InputCounts::NONE;
    for kind in kinds {
        input.count(*kind);
        input.count_text(u64::from(*kind == InputKind::KeyDown));
    }
    WaitFacts { input, ..IDLE }
}

/// A window with a "Save" button that says what it does, a "Notify" check box that is on, a
/// disabled "Later" button, a "Terms" link laid out below the window's bottom edge, and a
/// "Gap" link whose two glyph boxes lie either side of the window, so only the gap between them
/// is shown.
fn shown() -> Fixture {
    let mut f = Fixture::new();
    f.add(None, 1, (0.0, 0.0, 400.0, 300.0), |c| c.set_label("App"));
    f.add(Some(1), 2, (0.0, 0.0, 50.0, 20.0), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Save");
        c.set_hint("Writes the draft");
    });
    f.add(Some(1), 3, (0.0, 30.0, 50.0, 20.0), |c| {
        c.set_role(SemanticsRole::CheckBox);
        c.set_label("Notify");
        c.set_toggled(Some(Toggled::On));
    });
    f.add(Some(1), 4, (0.0, 60.0, 50.0, 20.0), |c| {
        c.set_role(SemanticsRole::Button);
        c.set_label("Later");
        c.set_enabled(Some(false));
    });
    f.add(Some(1), 5, (0.0, 400.0, 50.0, 20.0), |c| {
        c.set_role(SemanticsRole::Link);
        c.set_label("Terms");
    });
    f.add_wrapped_region(
        1,
        6,
        &[(410.0, 100.0, 40.0, 20.0), (-60.0, 120.0, 30.0, 20.0)],
        |c| {
            c.set_role(SemanticsRole::Link);
            c.set_label("Gap");
        },
    );
    f.flush();
    f
}

fn button(name: &str) -> Locator {
    Locator::role(Role::Button).name(name)
}

#[test]
fn a_condition_holds_or_not_against_the_published_tree() {
    let f = shown();
    let notify_on = states(|state| state.checked = Some(flui_protocol::wire::Checked::True));
    let table = [
        (
            "appears: present",
            Condition::Appears(button("Save")),
            IDLE,
            true,
        ),
        (
            "appears: absent",
            Condition::Appears(button("Missing")),
            IDLE,
            false,
        ),
        (
            "gone: absent",
            Condition::Gone(button("Missing")),
            IDLE,
            true,
        ),
        (
            "gone: present",
            Condition::Gone(button("Save")),
            IDLE,
            false,
        ),
        (
            "name matches",
            Condition::Matches {
                locator: button("Save"),
                expect: Expectation::Name(TextMatch::contains("av")),
            },
            IDLE,
            true,
        ),
        (
            "name differs",
            Condition::Matches {
                locator: button("Save"),
                expect: Expectation::Name(TextMatch::exact("Saved")),
            },
            IDLE,
            false,
        ),
        (
            "state holds",
            Condition::Matches {
                locator: Locator::role(Role::CheckBox),
                expect: Expectation::State(notify_on),
            },
            IDLE,
            true,
        ),
        (
            "disabled state",
            Condition::Matches {
                locator: button("Later"),
                expect: Expectation::State(states(|state| state.disabled = Some(true))),
            },
            IDLE,
            true,
        ),
        (
            "count of buttons",
            Condition::Matches {
                locator: Locator::role(Role::Button),
                expect: Expectation::Count(2),
            },
            IDLE,
            true,
        ),
        (
            "count of none",
            Condition::Matches {
                locator: button("Missing"),
                expect: Expectation::Count(0),
            },
            IDLE,
            true,
        ),
        (
            "an expectation on no element does not hold",
            Condition::Matches {
                locator: button("Missing"),
                expect: Expectation::Name(TextMatch::contains("")),
            },
            IDLE,
            false,
        ),
        (
            "every matched element must meet it",
            Condition::Matches {
                locator: Locator::role(Role::Button),
                expect: Expectation::Name(TextMatch::exact("Save")),
            },
            IDLE,
            false,
        ),
        (
            "description matches",
            Condition::Matches {
                locator: button("Save"),
                expect: Expectation::Description(TextMatch::prefix("Writes")),
            },
            IDLE,
            true,
        ),
        (
            "no description to match",
            Condition::Matches {
                locator: button("Later"),
                expect: Expectation::Description(TextMatch::contains("")),
            },
            IDLE,
            false,
        ),
        (
            "visible inside the window",
            Condition::Matches {
                locator: button("Save"),
                expect: Expectation::Visible,
            },
            IDLE,
            true,
        ),
        (
            "shown only between the boxes a pointer reaches it on is not visible",
            Condition::Matches {
                locator: Locator::named("Gap"),
                expect: Expectation::Visible,
            },
            IDLE,
            false,
        ),
        (
            "laid out past the window's edge is not visible",
            Condition::Matches {
                locator: Locator::named("Terms"),
                expect: Expectation::Visible,
            },
            IDLE,
            false,
        ),
        (
            "every matched element must be visible",
            Condition::Matches {
                locator: Locator::default().name_matching(TextMatch::contains("e")),
                expect: Expectation::Visible,
            },
            IDLE,
            false,
        ),
        (
            "the root",
            Condition::Matches {
                locator: Locator::root(),
                expect: Expectation::Name(TextMatch::exact("App")),
            },
            IDLE,
            true,
        ),
        (
            "not focused",
            Condition::Matches {
                locator: button("Save"),
                expect: Expectation::Focused,
            },
            IDLE,
            false,
        ),
        (
            "settled",
            Condition::Settled,
            WaitFacts {
                settled: true,
                ..IDLE
            },
            true,
        ),
        ("unsettled", Condition::Settled, IDLE, false),
        (
            "frames reached",
            Condition::Frames(3),
            WaitFacts { frames: 3, ..IDLE },
            true,
        ),
        (
            "frames short",
            Condition::Frames(3),
            WaitFacts { frames: 2, ..IDLE },
            false,
        ),
        (
            "all needs every part",
            Condition::All(vec![
                Condition::Appears(button("Save")),
                Condition::Frames(1),
            ]),
            IDLE,
            false,
        ),
        (
            "any needs one part",
            Condition::Any(vec![
                Condition::Appears(button("Save")),
                Condition::Frames(1),
            ]),
            IDLE,
            true,
        ),
        (
            "as many inputs as asked",
            Condition::Input(InputCount::new(InputKind::KeyDown, 2)),
            delivered(&[InputKind::KeyDown, InputKind::KeyUp, InputKind::KeyDown]),
            true,
        ),
        (
            "fewer inputs than asked",
            Condition::Input(InputCount::new(InputKind::KeyDown, 2)),
            delivered(&[InputKind::KeyDown, InputKind::KeyUp, InputKind::KeyUp]),
            false,
        ),
        (
            "as many characters as asked",
            Condition::Typed(2),
            delivered(&[InputKind::KeyDown, InputKind::KeyUp, InputKind::KeyDown]),
            true,
        ),
        (
            "fewer characters than asked",
            Condition::Typed(2),
            delivered(&[InputKind::KeyDown, InputKind::KeyUp, InputKind::KeyUp]),
            false,
        ),
        (
            "no input asked for",
            Condition::Input(InputCount::new(InputKind::KeyDown, 0)),
            IDLE,
            true,
        ),
        (
            "an event that was emitted",
            Condition::Event(EventFilter::new(EventName::WindowFrame)),
            emitted(&[EventName::InputEntryAdded, EventName::WindowFrame]),
            true,
        ),
        (
            "an event of another kind",
            Condition::Event(EventFilter::new(EventName::WindowClosed)),
            emitted(&[EventName::InputEntryAdded, EventName::WindowFrame]),
            false,
        ),
        (
            "an event nobody emitted",
            Condition::Event(EventFilter::new(EventName::WindowFrame)),
            WaitFacts {
                frames: 9,
                settled: true,
                ..IDLE
            },
            false,
        ),
        (
            "an event of another window",
            Condition::Event(on_window(placement().window.get() + 1)),
            emitted(&[EventName::WindowFrame]),
            false,
        ),
        (
            "an event of this window",
            Condition::Event(on_window(placement().window.get())),
            emitted(&[EventName::WindowFrame]),
            true,
        ),
        (
            "all of an event and a tree part",
            Condition::All(vec![
                Condition::Event(EventFilter::new(EventName::WindowSnapshotChanged)),
                Condition::Appears(button("Save")),
            ]),
            emitted(&[EventName::WindowSnapshotChanged]),
            true,
        ),
    ];
    for (row, condition, facts, expected) in table {
        let mut watch = Watch::new(condition);
        let holds = watch.holds(Some(&f.owner), facts, placement());
        assert_eq!(holds, expected, "{row}");
    }
}

#[test]
fn a_window_that_has_drawn_nothing_makes_nothing_disappear() {
    let f = Fixture::new();
    for (row, condition, expected) in [
        ("appears", Condition::Appears(button("Save")), false),
        ("gone", Condition::Gone(button("Save")), false),
        (
            "count of none",
            Condition::Matches {
                locator: button("Save"),
                expect: Expectation::Count(0),
            },
            false,
        ),
        ("frames", Condition::Frames(0), true),
    ] {
        let mut watch = Watch::new(condition);
        let holds = watch.holds(Some(&f.owner), IDLE, placement());
        assert_eq!(holds, expected, "{row}");
        assert_eq!(watch.observed().count, 0, "{row}");
    }
}

#[test]
fn the_observation_names_the_revision_and_the_elements_matched() {
    let f = shown();
    let mut watch = Watch::new(Condition::All(vec![
        Condition::Appears(Locator::role(Role::Button)),
        Condition::Appears(Locator::role(Role::CheckBox)),
    ]));
    let holds = watch.holds(Some(&f.owner), IDLE, placement());
    assert!(holds, "a flushed tree is read");
    let observation = watch.observed();
    assert_eq!(observation.revision, f.owner.revision());
    assert_eq!(observation.count, 3);
    let names: Vec<_> = observation
        .matched
        .iter()
        .filter_map(|node| node.name.as_deref())
        .collect();
    assert_eq!(names, ["Save", "Later", "Notify"]);
}

#[test]
fn a_composite_reports_what_it_needs_from_the_runtime() {
    let frames = Condition::Frames(2);
    let nested = Condition::All(vec![
        Condition::Settled,
        Condition::Any(vec![frames.clone()]),
    ]);
    assert!(counts_frames(&frames) && counts_frames(&nested));
    assert!(!counts_frames(&Condition::Settled));
    let input = Condition::Input(InputCount::new(InputKind::PointerUp, 1));
    let nested = Condition::All(vec![
        Condition::Settled,
        Condition::Any(vec![input.clone()]),
    ]);
    assert!(awaits_input(&input) && awaits_input(&nested));
    assert!(awaits_input(&Condition::Typed(1)));
    assert!(!awaits_input(&frames) && !counts_frames(&input));
}

/// A filter for frames of window `window`.
fn on_window(window: u64) -> EventFilter {
    let mut filter = EventFilter::new(EventName::WindowFrame);
    filter.window = Some(flui_protocol::tree::WindowId::from_u64(window).expect("a window number"));
    filter
}

/// A state filter with `set` applied (the filter is non-exhaustive).
fn states(set: impl FnOnce(&mut StateFilter)) -> StateFilter {
    let mut state = StateFilter::default();
    set(&mut state);
    state
}

/// Every name of the vocabulary has a bit of its own, so a set holds each name inserted and no
/// other.
#[test]
fn an_event_set_holds_each_name_inserted_and_only_those() {
    for (place, inserted) in EventName::ALL.iter().enumerate() {
        let mut one = EventSet::EMPTY;
        one.insert(*inserted);
        for known in EventName::ALL {
            assert_eq!(
                one.contains(*known),
                known == inserted,
                "{inserted:?} alone, {known:?}"
            );
        }
        let mut all_but = EventSet::EMPTY;
        for (other_place, other) in EventName::ALL.iter().enumerate() {
            if other_place != place {
                all_but.insert(*other);
            }
        }
        assert!(
            !all_but.contains(*inserted),
            "{inserted:?} missing from the rest"
        );
    }
    let mut every = EventSet::EMPTY;
    for known in EventName::ALL {
        every.insert(*known);
    }
    assert!(EventName::ALL.iter().all(|known| every.contains(*known)));
}
