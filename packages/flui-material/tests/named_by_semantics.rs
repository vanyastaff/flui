//! A `Semantics` label around a control names the control's own node, as in Flutter 3.50.1, where
//! a toggle's `Semantics` is no container and joins the annotation above it (ADR-0407). A control
//! whose Flutter counterpart is a container keeps a node of its own beneath the label.
//!
//! Each row mounts `Semantics::new().label(LABEL)` around a control that carries its own
//! identifier, then finds the node by that label alone: one node, of the control's role, with the
//! control's identifier, whose tap reaches the control's handler.

use std::cell::Cell;
use std::rc::Rc;

use flui_material::{Checkbox, ElevatedButton, Radio, Switch, Theme, ThemeData};
use flui_protocol::wire::Role;
use flui_sdk::view::{BoxedView, ViewExt};
use flui_sdk::widgets::{Semantics, Text};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

const LABEL: &str = "Wi-Fi";
const IDENTIFIER: &str = "wifi";

/// One control, built to count its taps.
struct Row {
    control: &'static str,
    role: Role,
    build: fn(Rc<Cell<u32>>) -> BoxedView,
}

fn labelled(control: BoxedView) -> Theme {
    Theme::new(
        ThemeData::light(),
        Semantics::new().label(LABEL).child(control),
    )
}

fn window() -> TestWindow {
    TestWindow::new(WindowSpec::new(120, 60))
}

pub fn a_label_around_a_toggle_names_the_toggles_own_node() {
    let rows = [
        Row {
            control: "Switch",
            role: Role::Switch,
            build: |taps| {
                Switch::new(false)
                    .identifier(IDENTIFIER)
                    .on_changed(move |_ctx, _| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
        Row {
            control: "Checkbox",
            role: Role::CheckBox,
            build: |taps| {
                Checkbox::new(false)
                    .identifier(IDENTIFIER)
                    .on_changed(move |_ctx, _| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
        Row {
            control: "Radio",
            role: Role::RadioButton,
            build: |taps| {
                Radio::new("summer", Some("spring"))
                    .identifier(IDENTIFIER)
                    .on_changed(move |_ctx, _| taps.set(taps.get() + 1))
                    .boxed()
            },
        },
    ];

    for row in rows {
        let taps = Rc::new(Cell::new(0_u32));
        let mut t = Tester::mount_in(labelled((row.build)(Rc::clone(&taps))), window());

        // Strict: a label that formed a node beside the control would match twice
        // or name a node of another role.
        let named = t.read(&find::text(LABEL));
        assert_eq!(
            named.role, row.role,
            "{}: the label names the control",
            row.control
        );
        assert_eq!(
            named.identifier.as_deref(),
            Some(IDENTIFIER),
            "{}: the node keeps the control's identifier",
            row.control
        );
        assert_eq!(
            t.read(&find::id(IDENTIFIER)).id,
            named.id,
            "{}: the identifier and the label find one node",
            row.control
        );
        assert_eq!(
            t.read(&find::role(row.role)).id,
            named.id,
            "{}: the control has no second node",
            row.control
        );

        t.tap(&find::text(LABEL));
        assert_eq!(
            taps.get(),
            1,
            "{}: the named node's tap is the control's",
            row.control
        );
        t.finish();
    }
}

/// `ButtonStyleButton` is `Semantics(container: true, button: …)` in Flutter 3.50.1
/// (`packages/flutter/lib/src/material/button_style_button.dart:591`): a label around it is a
/// node of its own, and the button keeps the name its child gives it.
pub fn a_label_around_a_container_control_is_a_node_above_it() {
    let mut t = Tester::mount_in(
        labelled(
            ElevatedButton::new(Text::new("Send"))
                .identifier(IDENTIFIER)
                .on_pressed(|_ctx| {})
                .boxed(),
        ),
        window(),
    );

    let button = t.read(&find::button("Send"));
    assert_eq!(button.identifier.as_deref(), Some(IDENTIFIER));
    let label = t.read(&find::text(LABEL));
    assert_ne!(label.id, button.id, "the label is a node above the button");
    assert_ne!(label.role, Role::Button);
    t.finish();
}
