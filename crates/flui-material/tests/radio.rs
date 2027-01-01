//! `Radio` mounted in a window: it announces as a radio button, and a tap reaches
//! [`Radio::on_changed`] with the tapped radio's own value.
//!
//! Complements `radio.rs`'s own unit tests (M3 default token-table probes,
//! `is_selected` equality, painter `should_repaint`). Exercised with a concrete
//! `T = &'static str`, proving the generic `Radio<T>` mounts and takes a tap for a
//! non-trivial `T` (not just the primitive `u32` the unit tests use) — see the `Radio` docs for
//! why no monomorphic fallback was needed. Each radio here is named the way an application names
//! one, by a `Semantics` label around it that its own node joins (ADR-0407), and found by it,
//! since the end of a test audits the window and refuses an unnamed control.
//!
//! **Not covered here:** the M3 default token-table branch
//! order/combined-state values, the widget -> theme -> default tier
//! precedence and `active_color`'s `!Disabled && Selected` gate (computed by
//! `resolve_radio_ring_color`). No test asserts them. The colours of each state
//! are read in `selection_states_at_paint.rs`.

use std::cell::RefCell;
use std::rc::Rc;

use flui_material::{Radio, Theme, ThemeData};
use flui_protocol::wire::Role;
use flui_sdk::widgets::Semantics;
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find};

/// The window a radio fills: its full tap target, the minimum interactive dimension.
fn radio_window() -> TestWindow {
    TestWindow::new(WindowSpec::new(48, 48))
}

/// Every `Radio` needs a [`Theme`] ancestor (`Theme::of` panics without
/// one) — mirrors `tests/checkbox.rs`'s own `themed` helper — and a name.
fn themed(radio: Radio<&'static str>) -> Theme {
    Theme::new(
        ThemeData::light(),
        Semantics::new().label("Season").child(radio),
    )
}

/// Issue #1117: `Radio::new(value, group_value)` makes a radio a mutually-exclusive group
/// member by construction (`is_selected` derives from `group_value`), so a node announcing as a
/// checkbox is announcing the wrong control to assistive technology. The node is read through
/// the window's agent, from the tree a platform adapter consumes.
#[test]
fn a_mounted_radio_announces_as_a_radio_button() {
    let mut t = Tester::mount_in(
        themed(Radio::new("spring", Some("spring")).on_changed(|_ctx, _| {})),
        radio_window(),
    );
    let node = t.read(&find::text("Season"));
    assert_eq!(
        node.role,
        Role::RadioButton,
        "a mounted Radio must announce as a radio button, got {node:?}",
    );
    t.finish();
}

#[test]
fn tap_on_an_unselected_radio_fires_on_changed_with_its_own_value() {
    let observed = Rc::new(RefCell::new(None));
    let recorder = Rc::clone(&observed);
    let mut t = Tester::mount_in(
        themed(
            Radio::new("summer", Some("spring")).on_changed(move |_ctx, next| {
                *recorder.borrow_mut() = Some(next);
            }),
        ),
        radio_window(),
    );

    t.tap(&find::text("Season"));

    assert_eq!(
        *observed.borrow(),
        Some("summer"),
        "tapping an unselected radio must fire on_changed with its own value",
    );
    t.finish();
}
