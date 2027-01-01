//! A `Semantics` label around a control names the control's own node, whatever the control's
//! form (ADR-0407). A toggle's or a list tile's semantics join the annotation above them, as in
//! Flutter 3.50.1; a button's or a chip's node takes the annotation whose only content it is,
//! where Flutter forms the label's node above the button's, with no action on it. A control
//! keeps the identifier its author gave it either way.

use std::cell::Cell;
use std::rc::Rc;

use flui_material::{
    Checkbox, ElevatedButton, FilterChip, FloatingActionButton, InkWell, ListTile, Radio, Switch,
    Theme, ThemeData,
};
use flui_protocol::wire::Role;
use flui_sdk::view::{BoxedView, ViewExt};
use flui_sdk::widgets::{Row, Semantics, Text};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

const LABEL: &str = "Wi-Fi";
const IDENTIFIER: &str = "wifi";

fn labelled(label: Semantics, control: BoxedView) -> Theme {
    Theme::new(ThemeData::light(), label.child(control))
}

fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(200, 60))
}

/// A control that joins the label around it, built to count its taps.
struct Joins {
    control: &'static str,
    role: Role,
    /// Whether the control has a handler: a disabled one is found, not tapped.
    enabled: bool,
    build: fn(Rc<Cell<u32>>) -> BoxedView,
}

/// Each row finds the node by the label alone: one node, of the control's role, its name read
/// from the label first, with the identifier, whose tap reaches the control's handler. A disabled
/// toggle joins too, as in Flutter, and the label's node reads as that disabled toggle.
#[test]
fn a_label_around_a_control_names_the_controls_own_node() {
    let rows = [
        Joins {
            control: "Switch",
            role: Role::Switch,
            enabled: true,
            build: |taps| {
                Switch::new(false)
                    .identifier(IDENTIFIER)
                    .on_changed(move |_ctx, _| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
        Joins {
            control: "a disabled Switch",
            role: Role::Switch,
            enabled: false,
            build: |_| Switch::new(false).identifier(IDENTIFIER).boxed(),
        },
        Joins {
            control: "Checkbox",
            role: Role::CheckBox,
            enabled: true,
            build: |taps| {
                Checkbox::new(false)
                    .identifier(IDENTIFIER)
                    .on_changed(move |_ctx, _| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
        Joins {
            control: "Radio",
            role: Role::RadioButton,
            enabled: true,
            build: |taps| {
                Radio::new("summer", Some("spring"))
                    .identifier(IDENTIFIER)
                    .on_changed(move |_ctx, _| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
        // Flutter 3.50.1 `packages/flutter/lib/src/material/list_tile.dart:995`. The tile has no
        // identifier builder, so the label's own identifier names the joined node.
        Joins {
            control: "an enabled ListTile",
            role: Role::Button,
            enabled: true,
            build: |taps| {
                ListTile::new()
                    .title(Text::new("Network"))
                    .on_tap(move |_ctx| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
        // Containers in Flutter 3.50.1 (`material/button_style_button.dart:591`,
        // `material/button.dart:433`, `material/chip.dart:1503`), where the label would be a node
        // above the control. Here it names the control's node, before the name its child gives.
        Joins {
            control: "ElevatedButton",
            role: Role::Button,
            enabled: true,
            build: |taps| {
                ElevatedButton::new(Text::new("Send"))
                    .on_pressed(move |_ctx| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
        Joins {
            control: "FloatingActionButton",
            role: Role::Button,
            enabled: true,
            build: |taps| {
                FloatingActionButton::new()
                    .child(Text::new("Add"))
                    .on_pressed(move |_ctx| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
        Joins {
            control: "FilterChip",
            role: Role::Button,
            enabled: true,
            build: |taps| {
                FilterChip::new(Text::new("Spicy"))
                    .on_selected(move |_ctx, _| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
    ];

    for row in rows {
        let taps = Rc::new(Cell::new(0_u32));
        let label = Semantics::new().label(LABEL).identifier(IDENTIFIER);
        let mut t = Tester::mount_in(labelled(label, (row.build)(Rc::clone(&taps))), window());

        // Strict: a label that formed a node beside the control would match twice
        // or name a node of another role.
        let named = t.read(&find::text_containing(LABEL));
        assert_eq!(
            named.role, row.role,
            "{}: the label names the control",
            row.control
        );
        assert!(
            named
                .name
                .as_deref()
                .is_some_and(|name| name.starts_with(LABEL)),
            "{}: the label reads first, got {:?}",
            row.control,
            named.name
        );
        assert_eq!(
            named.disabled, !row.enabled,
            "{}: enabled as the control is",
            row.control
        );
        assert_eq!(
            named.identifier.as_deref(),
            Some(IDENTIFIER),
            "{}: the node carries the identifier",
            row.control
        );
        assert_eq!(
            t.read(&find::role(row.role)).id,
            named.id,
            "{}: the control has no second node",
            row.control
        );
        if row.enabled {
            t.tap(&find::text_containing(LABEL));
            assert_eq!(
                taps.get(),
                1,
                "{}: the named node's tap is the control's",
                row.control
            );
        }
        t.finish();
    }
}

/// A control named by its identifier keeps it when it joins the label's node, which has none of
/// its own; under a node named otherwise it forms its own node and keeps its id (ADR-0407 §3).
#[test]
fn a_toggle_keeps_its_identifier_whatever_names_the_node_above_it() {
    let toggle = || {
        Switch::new(false)
            .identifier(IDENTIFIER)
            .on_changed(|_ctx, _| {})
            .boxed()
    };

    let mut t = Tester::mount_in(labelled(Semantics::new().label(LABEL), toggle()), window());
    let joined = t.read(&find::id(IDENTIFIER));
    assert_eq!(joined.role, Role::Switch);
    assert_eq!(
        joined.name.as_deref(),
        Some(LABEL),
        "the toggle joined the label's node"
    );
    t.finish();

    let row = Semantics::new().label(LABEL).identifier("settings-row");
    let mut t = Tester::mount_in(labelled(row, toggle()), window());
    let switch = t.read(&find::id(IDENTIFIER));
    assert_eq!(switch.role, Role::Switch, "the toggle formed its own node");
    let row = t.read(&find::id("settings-row"));
    assert_ne!(row.id, switch.id, "two identifiers are two nodes");
    assert_eq!(row.name.as_deref(), Some(LABEL));
    // Apart from the row, nothing names the switch, and the audit says so.
    let report = t
        .try_finish()
        .expect_err("a switch outside the label's node has no name");
    assert!(
        report
            .to_string()
            .contains("this switch has no accessible name"),
        "{report}"
    );
}

/// A disabled toggle inside a tappable row does not join the row's node: folded, the node would
/// read as disabled and refuse the row's own tap (ADR-0407 §3). The row keeps its tap, and the
/// toggle is a disabled node of its own.
#[test]
fn a_disabled_toggle_does_not_join_a_row_that_taps() {
    let taps = Rc::new(Cell::new(0_u32));
    let counter = Rc::clone(&taps);
    let row = InkWell::new()
        .on_tap(move |_ctx| counter.set(counter.get() + 1))
        .child(Row::new((Text::new(LABEL), Switch::new(false))));
    let mut t = Tester::mount_in(Theme::new(ThemeData::light(), row), window());

    let named = t.read(&find::text(LABEL));
    assert!(!named.disabled, "the row reads as enabled");
    let switch = t.read(&find::role(Role::Switch));
    assert_ne!(
        switch.id, named.id,
        "the disabled toggle is a node of its own"
    );
    assert!(switch.disabled);
    t.tap(&find::text(LABEL));
    assert_eq!(taps.get(), 1, "the row's tap is not refused");

    // The toggle apart has no name of its own, and the audit says so.
    let report = t
        .try_finish()
        .expect_err("a switch outside the row's node has no name");
    assert!(
        report
            .to_string()
            .contains("this switch has no accessible name"),
        "{report}"
    );
}
