//! Activation from the keyboard does what a click does, once per physical
//! press; the navigation keys reach their intents; a panicking callback
//! leaves the keyboard working.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;

use flui_interaction::focus::FocusNode;
use flui_platform::TargetPlatform;
use flui_platform::input::keyboard::{Key, KeyPress, KeyState, Modifiers, NamedKey};
use flui_view::EventContext;
use flui_widgets::{
    Action, ActionOutcome, Actions, ActivateIntent, BackIntent, CallbackAction, DismissIntent,
    Focus,
};
use flui_widgets::{RawButton, Row, SizedBox, Text};

use super::{chord, down, key, press, tab, up};
use flui_protocol::wire::Role;
use flui_testing::scenario::{Tester, find};

/// A control a test can activate: how it is built decides what answers
/// [`ActivateIntent`].
#[derive(Clone, Copy, Debug)]
enum Control {
    /// `RawButton` with an `on_pressed`.
    RawButton,
    /// An app's own `Focus` + `Actions` control.
    Custom,
    /// A `Focus` + `Actions` control whose activation is disabled.
    Disabled,
}

/// An activation action that is declared but disabled: resolution stops at
/// it, so the key keeps bubbling.
struct DisabledActivate;

impl Action<ActivateIntent> for DisabledActivate {
    fn is_enabled(&self, _intent: &ActivateIntent) -> bool {
        false
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, _intent: &ActivateIntent) -> ActionOutcome {
        panic!("a disabled activation must never be invoked");
    }
}

/// The face of a button named `name`, 40 × 40.
fn face(name: &'static str) -> SizedBox {
    SizedBox::new(40.0, 40.0).child(Text::new(name))
}

/// `control` alone in the tree, 40 × 40 at the origin, and the activation
/// count it bumps.
fn mount_control(control: Control) -> (Tester, Rc<Cell<u32>>) {
    let activations = Rc::new(Cell::new(0));
    let counted = Rc::clone(&activations);
    let t = match control {
        Control::RawButton => Tester::mount(
            RawButton::new(face("Go")).on_pressed(move |_ctx| counted.set(counted.get() + 1)),
        ),
        Control::Custom => {
            Tester::mount(Actions::new(Focus::new(SizedBox::new(40.0, 40.0))).action(
                CallbackAction::new(move |_ctx, _: &ActivateIntent| counted.set(counted.get() + 1)),
            ))
        }
        Control::Disabled => Tester::mount(
            Actions::new(Focus::new(SizedBox::new(40.0, 40.0))).action(DisabledActivate),
        ),
    };
    (t, activations)
}

/// Press `pressed`, hold it through five auto-repeats, release it. Returns
/// whether the key-down was consumed.
fn hold(t: &mut Tester, pressed: &Key, count: impl Fn() -> u32) -> (bool, u32) {
    let consumed = down(t, pressed);
    for _ in 0..5 {
        let _ = t
            .platform()
            .key(key(KeyState::Down(KeyPress::AutoRepeat), pressed.clone()));
    }
    let held = count();
    up(t, pressed);
    (consumed, held)
}

/// Enter and Select activate on key-down, Space on its release; holding any
/// of them activates once. Each keyboard sequence ends with the activation
/// count a click gives. A disabled control activates nothing and leaves the
/// key unconsumed for whatever encloses it.
pub(crate) fn keyboard_activation_matches_click() {
    let enter = Key::Named(NamedKey::Enter);
    let select = Key::Named(NamedKey::Select);
    let space = Key::character(" ");
    // (row, key, held through repeats, activations before the release)
    let rows: [(&str, &Key, bool, u32); 5] = [
        ("enter", &enter, false, 1),
        ("select", &select, false, 1),
        ("space", &space, false, 0),
        ("held enter", &enter, true, 1),
        ("held space", &space, true, 0),
    ];

    // The baseline: one click is one activation.
    let (mut click, clicks) = mount_control(Control::RawButton);
    click.tap(&find::role(Role::Button));
    assert_eq!(clicks.get(), 1, "a click activates once");

    for control in [Control::RawButton, Control::Custom, Control::Disabled] {
        for (name, pressed, held, before_release) in rows {
            let (mut t, activations) = mount_control(control);
            assert!(tab(&mut t), "{control:?}: Tab focuses the control");
            let count = || activations.get();
            let (consumed, while_held) = if held {
                hold(&mut t, pressed, count)
            } else {
                let consumed = down(&mut t, pressed);
                let while_held = count();
                up(&mut t, pressed);
                (consumed, while_held)
            };
            let expected = match control {
                Control::Disabled => 0,
                Control::RawButton | Control::Custom => clicks.get(),
            };
            assert_eq!(
                activations.get(),
                expected,
                "{control:?} × {name}: the keys activate as a click does"
            );
            if !matches!(control, Control::Disabled) {
                assert_eq!(
                    while_held, before_release,
                    "{control:?} × {name}: Space activates on its release, the others on key-down"
                );
            }
            if matches!(control, Control::Disabled) {
                assert!(
                    !consumed,
                    "{name}: a disabled control leaves the key to its host"
                );
            } else if before_release > 0 {
                assert!(
                    consumed,
                    "{control:?} × {name}: the activating key-down is consumed"
                );
            }
        }
    }
}

/// Escape asks to dismiss, the platform's back chord and `BrowserBack` ask to
/// go back, once per press; the other platform's back chord does nothing.
pub(crate) fn navigation_keys_reach_back_and_dismiss_once() {
    let backs = Rc::new(Cell::new(0));
    let dismissals = Rc::new(Cell::new(0));
    let (counted_back, counted_dismiss) = (Rc::clone(&backs), Rc::clone(&dismissals));
    let mut t = Tester::mount(
        Actions::new(Focus::new(SizedBox::new(40.0, 40.0)))
            .action(CallbackAction::new(move |_ctx, _: &BackIntent| {
                counted_back.set(counted_back.get() + 1);
            }))
            .action(CallbackAction::new(move |_ctx, _: &DismissIntent| {
                counted_dismiss.set(counted_dismiss.get() + 1);
            })),
    );
    assert!(tab(&mut t));

    let escape = Key::Named(NamedKey::Escape);
    assert!(
        press(&mut t, &escape),
        "Escape is consumed by the dismiss action"
    );
    let _ = hold(&mut t, &escape, || 0);
    assert_eq!(dismissals.get(), 2, "Escape dismisses once per press");

    let apple = matches!(
        TargetPlatform::Unknown,
        TargetPlatform::MacOS | TargetPlatform::iOS
    );
    let (back, back_modifiers, foreign, foreign_modifiers) = if apple {
        (
            Key::character("["),
            Modifiers::META,
            Key::Named(NamedKey::ArrowLeft),
            Modifiers::ALT,
        )
    } else {
        (
            Key::Named(NamedKey::ArrowLeft),
            Modifiers::ALT,
            Key::character("["),
            Modifiers::META,
        )
    };
    assert!(
        chord(&mut t, &back, back_modifiers),
        "the platform's back chord is consumed"
    );
    assert!(press(&mut t, &Key::Named(NamedKey::BrowserBack)));
    assert!(press(&mut t, &Key::Named(NamedKey::GoBack)));
    assert_eq!(
        backs.get(),
        3,
        "the back chord, BrowserBack and GoBack each go back once"
    );
    let _ = chord(&mut t, &foreign, foreign_modifiers);
    assert_eq!(
        backs.get(),
        3,
        "the other platform's back chord does not go back"
    );
    assert_eq!(dismissals.get(), 2, "and nothing else dismissed");
    t.finish();
}

/// Typing a space or pressing Escape in a field inside an activatable,
/// dismissible control neither activates nor dismisses it: the field keeps
/// those keys.
pub(crate) fn keys_typed_in_a_field_stay_in_the_field() {
    use flui_widgets::{EditableText, TextEditingController};

    let commands = Rc::new(Cell::new(0));
    let (activated, dismissed) = (Rc::clone(&commands), Rc::clone(&commands));
    let field = FocusNode::with_debug_label("field");
    let mut t = Tester::mount(
        Actions::new(
            EditableText::new(TextEditingController::new(), Rc::clone(&field))
                .semantic_label("Field"),
        )
        .action(CallbackAction::new(move |_ctx, _: &ActivateIntent| {
            activated.set(activated.get() + 1);
        }))
        .action(CallbackAction::new(move |_ctx, _: &DismissIntent| {
            dismissed.set(dismissed.get() + 1);
        })),
    );
    let _ = field.request_focus();
    assert!(field.has_primary_focus());
    let _ = press(&mut t, &Key::character(" "));
    let _ = press(&mut t, &Key::Named(NamedKey::Escape));
    assert_eq!(commands.get(), 0, "the enclosing control saw neither key");
    assert!(field.has_primary_focus(), "and the field keeps the focus");
    t.finish();
}

/// Space pressed on one button and released after Tab moved the focus to the
/// next activates neither: the release belongs to the press, not to the
/// focus. A fresh press on the next button activates it once.
pub(crate) fn a_space_released_after_tab_activates_nothing() {
    let (first, second) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(0)));
    let (counted_first, counted_second) = (Rc::clone(&first), Rc::clone(&second));
    let mut t = Tester::mount(Row::new((
        RawButton::new(face("Go"))
            .on_pressed(move |_ctx| counted_first.set(counted_first.get() + 1)),
        RawButton::new(face("Next"))
            .on_pressed(move |_ctx| counted_second.set(counted_second.get() + 1)),
    )));
    let manager = t.platform().focus_manager();
    let space = Key::character(" ");
    assert!(tab(&mut t), "Tab focuses the first button");
    let pressed = manager.primary_focus().expect("the first button");
    let _ = down(&mut t, &space);
    assert!(tab(&mut t), "Tab moves on while Space is held");
    assert!(!Rc::ptr_eq(
        &pressed,
        &manager.primary_focus().expect("the second button")
    ));
    up(&mut t, &space);
    assert_eq!(
        (first.get(), second.get()),
        (0, 0),
        "the release activates neither button"
    );
    let _ = press(&mut t, &space);
    assert_eq!((first.get(), second.get()), (0, 1), "a fresh press does");
    t.finish();
}

/// A panic in a button's press or in a focus listener reaches the caller of
/// that dispatch; the next Tab still moves the focus and the next button still
/// activates.
pub(crate) fn keyboard_continues_after_callback_panic() {
    // A press that panics.
    let activations = Rc::new(Cell::new(0));
    let counted = Rc::clone(&activations);
    let mut t = Tester::mount(Row::new((
        RawButton::new(face("Go")).on_pressed(|_ctx| -> () { panic!("on_pressed failed") }),
        RawButton::new(face("Next")).on_pressed(move |_ctx| counted.set(counted.get() + 1)),
    )));
    let manager = t.platform().focus_manager();
    let enter = Key::Named(NamedKey::Enter);
    assert!(tab(&mut t));
    let first = manager
        .primary_focus()
        .expect("Tab focused the first button");
    // Whether the panic reaches this caller is the runtime boundary's
    // business; what is pinned is the next operation.
    drop(catch_unwind(AssertUnwindSafe(|| down(&mut t, &enter))));
    up(&mut t, &enter);
    assert!(tab(&mut t), "Tab after the panicking press moves the focus");
    let second = manager.primary_focus().expect("the second button");
    assert!(!Rc::ptr_eq(&first, &second));
    assert!(press(&mut t, &enter));
    assert_eq!(activations.get(), 1, "and the next button activates");
    t.finish_unchecked("the press that panicked went through the tester");

    // A focus listener that panics on gaining focus.
    let failing = FocusNode::with_debug_label("panicking listener");
    let next = FocusNode::with_debug_label("after the panicking listener");
    let mut t = Tester::mount(Row::new((
        Focus::new(SizedBox::new(40.0, 40.0))
            .focus_node(Rc::clone(&failing))
            .on_focus_change(|_ctx, focused| assert!(!focused, "focus listener failed")),
        Focus::new(SizedBox::new(40.0, 40.0)).focus_node(Rc::clone(&next)),
    )));
    drop(catch_unwind(AssertUnwindSafe(|| tab(&mut t))));
    up(&mut t, &Key::Named(NamedKey::Tab));
    assert!(
        failing.has_primary_focus(),
        "the focus moved before its listener failed"
    );
    assert!(tab(&mut t), "the next Tab is handled");
    assert!(next.has_primary_focus(), "and moves the focus on");
    t.finish_unchecked("the focus listener panicked through the tester");
}
