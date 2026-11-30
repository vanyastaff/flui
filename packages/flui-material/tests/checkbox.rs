//! `Checkbox` mounted in a window: a tap reaches [`Checkbox::on_changed`], the tristate cycle
//! survives a root replacement between taps, an indeterminate box announces mixed, and each
//! toggle and pressable chip is one node with its state.
//!
//! **Not covered here** (see `checkbox.rs`'s own unit test instead, since
//! it needs no render tree): `active_color`'s `!Disabled && Selected` gate,
//! exercised directly against `resolve_checkbox_fill_color` (extracted out
//! of `build` specifically so this cascade is unit-testable without
//! mounting a widget tree; see
//! `widget_override_is_ignored_when_disabled_even_if_selected`). The illegal
//! `(None, tristate: false)` pair is unrepresentable at the type level
//! (`CheckboxMode`); the a11y case below proves indeterminate still exports
//! a mixed checked state.
//!
//! Each toggle here is named the way an application names one, by a `Semantics` label around
//! it that its own node joins (ADR-0407), and found by that name.

use crate::common;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_material::{Checkbox, Theme, ThemeData};
use flui_protocol::wire::{ActionName, Checked, Role};
use flui_sdk::widgets::Semantics;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The window a checkbox fills: its full tap target, the minimum interactive dimension
/// (`48.0`), the branch `Checkbox` always takes in this crate (no `materialTapTargetSize`
/// override yet).
fn checkbox_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(48, 48))
}

/// Every `Checkbox` needs a [`Theme`] ancestor (`Theme::of` panics without
/// one) — this wraps the M3 light baseline around `checkbox`, matching how
/// every other themed-widget integration test in this crate mounts its
/// subject (see e.g. `tests/card.rs`), and names it with a `Semantics` label.
fn themed(label: &str, checkbox: Checkbox) -> Theme {
    Theme::new(
        ThemeData::light(),
        Semantics::new().label(label).child(checkbox),
    )
}

/// The tristate cycle is false -> true -> null -> false. Each tap replaces the root with the
/// previously observed value (as a caller's rebuild renders `Checkbox` with the new `value` from
/// `on_changed`), proving the cycle end to end through a tap, not just `Checkbox::next_value`'s
/// unit-level pure function.
pub fn tristate_cycle_survives_a_rebuild_between_each_tap() {
    let observed: Rc<RefCell<Option<bool>>> = Rc::new(RefCell::new(None));

    let build = |value: Option<bool>| {
        let sink = Rc::clone(&observed);
        themed(
            "Agree",
            Checkbox::tristate(value).on_changed(move |_ctx, next| {
                *sink.borrow_mut() = next;
            }),
        )
    };
    let checkbox = find::text("Agree");

    let mut t = Tester::mount_in(build(Some(false)), checkbox_window());
    t.tap(&checkbox);
    let after_first_tap = *observed.borrow();
    assert_eq!(after_first_tap, Some(true), "false -> true");

    t.replace_root(build(after_first_tap));
    t.tap(&checkbox);
    let after_second_tap = *observed.borrow();
    assert_eq!(after_second_tap, None, "true -> null (indeterminate)");

    t.replace_root(build(after_second_tap));
    t.tap(&checkbox);
    assert_eq!(*observed.borrow(), Some(false), "null -> false");
    t.finish();
}

/// Issue #1102 AC: valid tristate `None` paints the dash AND exports mixed — never the old
/// release hole of dash + unchecked. The node the label names is the checkbox's own.
pub fn indeterminate_tristate_exports_mixed_semantics() {
    let mut t = Tester::mount_in(
        themed(
            "indeterminate",
            Checkbox::tristate(None).on_changed(|_ctx, _| {}),
        ),
        checkbox_window(),
    );
    let node = t.read(&find::text("indeterminate"));
    assert_eq!(node.role, Role::CheckBox, "{node:?}");
    assert_eq!(node.checked, Some(Checked::Mixed), "{node:?}");
    t.finish();
}

/// Each toggle and each pressable chip is one node, whatever its state: its role, its checked
/// state, its label, disabled without a handler, and with one the focus a screen reader moves
/// and the click it acts on, which reaches the handler. `Switch`, `Radio` and the chips
/// describe themselves on their well as `Checkbox` does, so they are rows here too.
///
/// Every toggle row names its control by a `Semantics` label around it, as an application does,
/// and a chip by its text, since the end's audit refuses a control without a name: the label's
/// annotation and the toggle are that one node, and the click finds it by that name. That a
/// bare toggle invents no label of its own is read by
/// [`a_bare_toggle_invents_no_label_and_the_audit_names_it`]. A disabled toggle's lack of a
/// click is not on the wire: a toggle lists its `toggle` action from its checked state whatever
/// its click, as UI Automation's Toggle pattern does, so a disabled toggle's row reads
/// `disabled` and no focus, and a disabled chip's row also reads that it offers no `invoke`. A
/// radio reports its state as `selected`, the selection item UI Automation reads it through.
pub fn toggles_and_chips_are_one_node_with_their_state() {
    use flui_material::{Chip, FilterChip, Radio, Switch};
    use flui_protocol::act::ActParams;
    use flui_protocol::client::Connection as _;
    use flui_protocol::method::SemanticsAct;
    use flui_protocol::tree::outline;
    use flui_sdk::view::prelude::*;
    use flui_sdk::widgets::Text;

    /// Counts the calls of a row's handler.
    type Calls = Rc<Cell<u32>>;

    /// What the row is, the node it must form, the action that clicks it, and the control.
    struct Row {
        name: &'static str,
        role: Role,
        checked: Option<Checked>,
        selected: Option<bool>,
        enabled: bool,
        label: &'static str,
        click: ActionName,
        /// The calls one click makes of the handler, when the control is enabled.
        clicks: u32,
        view: fn(Calls) -> BoxedView,
    }
    fn count(calls: &Calls) {
        calls.set(calls.get() + 1);
    }
    let rows = [
        Row {
            name: "checkbox off",
            role: Role::CheckBox,
            checked: Some(Checked::False),
            selected: None,
            enabled: true,
            label: "Remember",
            click: ActionName::Toggle,
            clicks: 1,
            view: |calls| {
                Semantics::new()
                    .label("Remember")
                    .child(Checkbox::new(false).on_changed(move |_ctx, _value| count(&calls)))
                    .boxed()
            },
        },
        Row {
            name: "checkbox labelled",
            role: Role::CheckBox,
            checked: Some(Checked::True),
            selected: None,
            enabled: true,
            label: "Agree",
            click: ActionName::Toggle,
            clicks: 1,
            view: |calls| {
                Semantics::new()
                    .label("Agree")
                    .child(Checkbox::new(true).on_changed(move |_ctx, _value| count(&calls)))
                    .boxed()
            },
        },
        Row {
            name: "checkbox disabled",
            role: Role::CheckBox,
            checked: Some(Checked::True),
            selected: None,
            enabled: false,
            label: "Agree",
            click: ActionName::Toggle,
            clicks: 1,
            view: |_calls| {
                Semantics::new()
                    .label("Agree")
                    .child(Checkbox::new(true))
                    .boxed()
            },
        },
        Row {
            name: "switch on",
            role: Role::Switch,
            checked: Some(Checked::True),
            selected: None,
            enabled: true,
            label: "Wi-Fi",
            click: ActionName::Toggle,
            clicks: 1,
            view: |calls| {
                Semantics::new()
                    .label("Wi-Fi")
                    .child(Switch::new(true).on_changed(move |_ctx, _value| count(&calls)))
                    .boxed()
            },
        },
        Row {
            name: "switch disabled",
            role: Role::Switch,
            checked: Some(Checked::False),
            selected: None,
            enabled: false,
            label: "Wi-Fi",
            click: ActionName::Toggle,
            clicks: 1,
            view: |_calls| {
                Semantics::new()
                    .label("Wi-Fi")
                    .child(Switch::new(false))
                    .boxed()
            },
        },
        Row {
            name: "radio selected",
            role: Role::RadioButton,
            checked: None,
            selected: Some(true),
            enabled: true,
            label: "Option A",
            click: ActionName::Select,
            // A selected radio is not deselected by a click: as Flutter 3.50.1's `Radio`
            // (`onChanged`, not invoked when already selected and not `toggleable`).
            clicks: 0,
            view: |calls| {
                Semantics::new()
                    .label("Option A")
                    .child(Radio::new("a", Some("a")).on_changed(move |_ctx, _value| count(&calls)))
                    .boxed()
            },
        },
        Row {
            name: "radio disabled",
            role: Role::RadioButton,
            checked: None,
            selected: Some(false),
            enabled: false,
            label: "Option A",
            click: ActionName::Select,
            clicks: 1,
            view: |_calls| {
                Semantics::new()
                    .label("Option A")
                    .child(Radio::new("a", Some("b")))
                    .boxed()
            },
        },
        Row {
            name: "chip",
            role: Role::Button,
            checked: None,
            selected: None,
            enabled: true,
            label: "Tag",
            click: ActionName::Invoke,
            clicks: 1,
            view: |calls| {
                Chip::new(Text::new("Tag"))
                    .on_pressed(move |_ctx| count(&calls))
                    .boxed()
            },
        },
        Row {
            name: "chip disabled",
            role: Role::Button,
            checked: None,
            selected: None,
            enabled: false,
            label: "Tag",
            click: ActionName::Invoke,
            clicks: 1,
            view: |calls| {
                Chip::new(Text::new("Tag"))
                    .on_pressed(move |_ctx| count(&calls))
                    .enabled(false)
                    .boxed()
            },
        },
        Row {
            name: "filter chip selected",
            role: Role::Button,
            checked: Some(Checked::True),
            selected: None,
            enabled: true,
            label: "Tag",
            click: ActionName::Toggle,
            clicks: 1,
            view: |calls| {
                FilterChip::new(Text::new("Tag"))
                    .selected(true)
                    .on_selected(move |_ctx, _selected| count(&calls))
                    .boxed()
            },
        },
        Row {
            name: "filter chip disabled",
            role: Role::Button,
            checked: Some(Checked::False),
            selected: None,
            enabled: false,
            label: "Tag",
            click: ActionName::Toggle,
            clicks: 1,
            view: |_calls| FilterChip::new(Text::new("Tag")).boxed(),
        },
    ];

    let mut failed = Vec::new();
    for row in rows {
        let calls: Calls = Rc::new(Cell::new(0));
        let mut t = Tester::mount_in(
            Theme::new(ThemeData::light(), (row.view)(Rc::clone(&calls))),
            TestWindow::new(WindowSpec::new(200, 56)),
        );
        let tree = t.snapshot();

        let nodes = common::nodes_below_window(&tree);
        let [node] = nodes.as_slice() else {
            failed.push(format!(
                "{}: {} nodes\n{}",
                row.name,
                nodes.len(),
                outline(&tree.roots)
            ));
            t.finish();
            continue;
        };
        let formed = (
            node.role,
            node.checked,
            node.selected,
            node.name.as_deref(),
            node.disabled,
            node.actions.contains(&ActionName::Focus),
            node.children.len(),
        );
        let wanted = (
            row.role,
            row.checked,
            row.selected,
            Some(row.label),
            !row.enabled,
            row.enabled,
            0,
        );
        if formed != wanted {
            failed.push(format!("{}: {formed:?}, not {wanted:?}", row.name));
        }
        if row.enabled {
            let clicked = t.connection_mut().call::<SemanticsAct>(ActParams::new(
                find::text(row.label).locator().clone(),
                row.click,
            ));
            if let Err(error) = clicked {
                failed.push(format!("{}: the click is refused: {error:?}", row.name));
            } else if calls.get() != row.clicks {
                failed.push(format!(
                    "{}: the click called the handler {} times, not {}",
                    row.name,
                    calls.get(),
                    row.clicks
                ));
            }
        } else if node.actions.contains(&ActionName::Invoke) {
            failed.push(format!("{}: a disabled control offers invoke", row.name));
        }
        t.finish();
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A toggle given no label invents none: its node has no name, and the end's audit refuses
/// exactly that node as unnamed. The end is read through `Tester::try_finish`, whose report must
/// hold the audit's one finding and nothing else, so the other end checks still pass.
pub fn a_bare_toggle_invents_no_label_and_the_audit_names_it() {
    use flui_material::{Radio, Switch};
    use flui_protocol::audit::AuditRule;
    use flui_protocol::report::{Check, UnpassedCheck};
    use flui_protocol::tree::{ElementRef, outline};
    use flui_sdk::view::prelude::*;

    /// A toggle without a label, and how to build it.
    type Bare = (&'static str, fn() -> BoxedView);
    let rows: [Bare; 6] = [
        ("checkbox", || {
            Checkbox::new(false).on_changed(|_ctx, _value| {}).boxed()
        }),
        ("checkbox disabled", || Checkbox::new(true).boxed()),
        ("switch", || {
            Switch::new(true).on_changed(|_ctx, _value| {}).boxed()
        }),
        ("switch disabled", || Switch::new(false).boxed()),
        ("radio", || {
            Radio::new("a", Some("a"))
                .on_changed(|_ctx, _value| {})
                .boxed()
        }),
        ("radio disabled", || Radio::new("a", Some("b")).boxed()),
    ];

    let mut failed = Vec::new();
    for (name, view) in rows {
        let mut t = Tester::mount_in(
            Theme::new(ThemeData::light(), view()),
            TestWindow::new(WindowSpec::new(200, 56)),
        );
        let tree = t.snapshot();
        let nodes = common::nodes_below_window(&tree);
        let [node] = nodes.as_slice() else {
            failed.push(format!(
                "{name}: {} nodes\n{}",
                nodes.len(),
                outline(&tree.roots)
            ));
            let _report = t.try_finish();
            continue;
        };
        if node.name.as_deref().is_some_and(|label| !label.is_empty()) {
            failed.push(format!("{name}: invents the label {:?}", node.name));
        }
        let finding = format!(
            "{:?} at {}: ",
            AuditRule::Unnamed,
            ElementRef::new(t.window(), node.id)
        );
        let Err(report) = t.try_finish() else {
            failed.push(format!(
                "{name}: the end passes, so the audit refused nothing"
            ));
            continue;
        };
        let audits: Vec<&Check> = report.unpassed.iter().map(UnpassedCheck::check).collect();
        let named_exactly_this = matches!(
            audits.as_slice(),
            [check] if check.name == "audit"
                && matches!(check.evidence.as_slice(), [only] if only.starts_with(&finding))
        );
        if !named_exactly_this || !report.soft.is_empty() || report.skipped.is_some() {
            failed.push(format!(
                "{name}: the end reports more or other than `{finding}…`:\n{report}"
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
