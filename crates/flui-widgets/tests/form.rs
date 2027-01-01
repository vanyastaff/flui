//! [`Form`], [`FormField`] and [`RawTextFormField`] against a mounted tree:
//! validation and its autovalidate modes, save, reset, Tab traversal between
//! fields, the form's semantics, and the clipboard in a form field.
//!
//! Frames are driven with `tick`, which does not dirty the root: an error
//! appears only if the field itself scheduled the rebuild that shows it.
//!
//! The cases here cover validate, save, reset and autovalidate through FLUI's
//! handles.

use std::cell::Cell;
use std::rc::Rc;

use flui_interaction::events::{Code, Key, KeyEvent, KeyPress, KeyState, Modifiers, NamedKey};
use flui_interaction::focus::FocusNode;
use flui_interaction::testing::input::KeyEventBuilder;
use flui_widgets::{
    AutovalidateMode, Form, FormFieldHandle, FormHandle, FormHandleAlreadyAttached,
    RawTextFormField, SizedBox, TextEditingController,
};

use crate::common::{LaidOut, SignalProbe, lay_out, tight};

fn character(ch: char) -> KeyEvent {
    KeyEventBuilder::new(Code::KeyA)
        .key(Key::character(ch.to_string()))
        .state(KeyState::Down(KeyPress::First))
        .build()
}

fn named(key: NamedKey, modifiers: Modifiers) -> KeyEvent {
    KeyEventBuilder::new(Code::Tab)
        .key(Key::Named(key))
        .state(KeyState::Down(KeyPress::First))
        .modifiers(modifiers)
        .build()
}

fn type_text(laid: &LaidOut, text: &str) {
    for ch in text.chars() {
        let _ = laid
            .focus_manager()
            .dispatch_key_event(&character(ch))
            .is_handled();
    }
}

fn required(message: &'static str) -> impl Fn(&String) -> Option<String> {
    move |value: &String| value.is_empty().then(|| message.to_owned())
}

fn mount(form: Form) -> LaidOut {
    lay_out(form, tight(400.0, 300.0))
}

/// [`mount`] below a probe, whose writer source opens the `ctx` that
/// `FormHandle::save` and `reset` take, as a submit button's press would.
fn mount_probed(form: Form) -> (LaidOut, SignalProbe) {
    let probe = SignalProbe::new(move |_| form.clone());
    (lay_out(probe.view(), tight(400.0, 300.0)), probe)
}

/// `validate()` shows the validator's message, and a valid value clears it
/// on the next `validate()`.
///
/// Also fails if the error is stored but the field never schedules its
/// rebuild: `tick` would then keep painting the old frame.
#[test]
pub(crate) fn validate_shows_the_validator_error_and_revalidating_a_valid_value_clears_it() {
    let form = FormHandle::new();
    let node = FocusNode::with_debug_label("name");
    let mut laid = mount(
        Form::new(
            RawTextFormField::with_initial_value("")
                .validator(required("Required"))
                .focus_node(Rc::clone(&node)),
        )
        .handle(form.clone()),
    );
    assert!(
        laid.find_text("Required").is_none(),
        "no error before validate"
    );
    laid.enable_semantics();
    // The field's own node, which a screen reader hears as invalid while
    // the validator's error stands.
    let invalid = |laid: &LaidOut| {
        let tree = laid.a11y_tree().expect("semantics enabled");
        let field = tree
            .find(flui_testing::a11y::Role::TextInput)
            .unwrap_or_else(|error| panic!("{error}\n{}", tree.describe()));
        field.raw().invalid().is_some()
    };
    laid.tick();
    assert!(!invalid(&laid), "valid before validate");

    assert!(!form.validate());
    laid.tick();
    assert!(
        laid.find_text("Required").is_some(),
        "validate shows the error"
    );
    assert!(invalid(&laid), "a validation error marks the field invalid");

    let _ = node.request_focus();
    type_text(&laid, "x");
    assert!(form.validate());
    laid.tick();
    assert!(
        laid.find_text("Required").is_none(),
        "a valid value clears it"
    );
    assert!(
        !invalid(&laid),
        "clearing the error clears the invalid state"
    );
}

/// `reset()` puts the text back, clears the error and the interaction; the
/// next edit then validates again under `OnUserInteraction`.
///
/// Also fails if writing the initial text back into the controller counted
/// as the user's edit: the field would stay interacted and show the error.
#[test]
pub(crate) fn reset_restores_initial_values_and_clears_errors_and_interaction() {
    let form = FormHandle::new();
    let field = FormFieldHandle::new();
    let controller = TextEditingController::with_text("init");
    let node = FocusNode::with_debug_label("reset");
    let (mut laid, probe) = mount_probed(
        Form::new(
            RawTextFormField::new(controller.clone())
                .validator(required("Required"))
                .autovalidate_mode(AutovalidateMode::OnUserInteraction)
                .focus_node(Rc::clone(&node))
                .handle(field.clone()),
        )
        .handle(form.clone()),
    );
    let backspace = named(NamedKey::Backspace, Modifiers::NONE);
    let _ = node.request_focus();
    for _ in 0..4 {
        let _ = laid
            .focus_manager()
            .dispatch_key_event(&backspace)
            .is_handled();
    }
    laid.tick();
    assert!(
        laid.find_text("Required").is_some(),
        "precondition: error up"
    );

    probe
        .write(|ctx| form.reset(ctx))
        .expect("same presentation");
    laid.tick();

    assert_eq!(controller.text(), "init");
    assert_eq!(field.value(), "init");
    assert!(laid.find_text("Required").is_none(), "the error is cleared");
    assert!(!field.has_interacted_by_user());
    assert!(!form.has_interacted_by_user());

    for _ in 0..4 {
        let _ = laid
            .focus_manager()
            .dispatch_key_event(&backspace)
            .is_handled();
    }
    laid.tick();
    assert!(
        laid.find_text("Required").is_some(),
        "an edit after the reset validates again"
    );
}

/// A text form field's value is the committed text (ADR-0090): what an input
/// method is still composing is neither validated nor saved, and the field
/// reporting the committed text does not write it back over the preedit.
///
/// Red-check: read the field's value from `TextEditingController::text` —
/// the value includes "おおさか"; or push every reported value back into the
/// controller with `set_text` — the preedit is deleted.
/// ```diff
/// src/form/text_form_field_core.rs
/// -            Rc::new(move || source.committed_text()),
/// +            Rc::new(move || source.text()),
/// ```
/// ```diff
/// src/form/text_form_field_core.rs
/// -                if write == ValueWrite::Change && sink.committed_text() == *value {
/// -                    return;
/// -                }
/// +                let _ = write;
/// +                sink.set_text(value.clone());
/// ```
#[test]
pub(crate) fn a_text_form_field_validates_and_saves_the_committed_text() {
    use std::cell::RefCell;

    use flui_platform::text::store::{
        Composition, LockGrant, LockOutcome, LockTiming,
        utf16::{Utf16Offset, Utf16Range},
    };

    let form = FormHandle::new();
    let field = FormFieldHandle::new();
    let controller = TextEditingController::new();
    let node = FocusNode::with_debug_label("composing");
    let validated = Rc::new(RefCell::new(Vec::new()));
    let seen = Rc::clone(&validated);
    let mut harness = crate::common::harness::mount_with_ime(
        Form::new(
            RawTextFormField::new(controller.clone())
                .validator(move |value: &String| {
                    seen.borrow_mut().push(value.clone());
                    None
                })
                .autovalidate_mode(AutovalidateMode::Always)
                .focus_node(Rc::clone(&node))
                .handle(field.clone()),
        )
        .handle(form.clone()),
    );
    let _ = node.request_focus();
    harness.tick();
    validated.borrow_mut().clear();
    let store = harness
        .active_text_store()
        .expect("the focused field is the active IME client");
    let composing = Utf16Range::try_new(Utf16Offset::new(2), Utf16Offset::new(6)).expect("ordered");
    let outcome = store.request_lock(
        LockGrant::read_write(move |session| {
            session.insert_at_selection("東京").expect("in range");
            session.insert_at_selection("おおさか").expect("in range");
            session
                .set_composition(Some(Composition {
                    range: composing,
                    hides_caret: false,
                }))
                .expect("in range");
        }),
        LockTiming::Sync,
    );
    assert_eq!(outcome, Ok(LockOutcome::Granted));
    harness.tick();

    assert_eq!(controller.text(), "東京おおさか", "the preedit stays");
    assert_eq!(controller.composing_range(), Some(6..18), "still composing");
    assert_eq!(
        field.value(),
        "東京",
        "the field's value is the committed text"
    );
    assert!(form.validate());
    assert!(
        !validated.borrow().is_empty() && validated.borrow().iter().all(|value| value == "東京"),
        "the validator saw only the committed text: {:?}",
        validated.borrow()
    );
}

// ============================================================================
// Event context (ADR-0086): the handle methods take the caller's `ctx` and
// hand it to the callbacks they run; a field's edit hands on its own.
// ============================================================================

/// The caller drops its controller while an input method composes in it:
/// the field's own controller starts from the committed text, so the
/// preedit is not committed into the form's value by the reconfiguration.
///
/// Red-check: build the field's controller from `TextEditingController::text`
/// — the value and the validator include "おおさか".
/// ```diff
/// src/form/text_form_field_core.rs
/// -                    TextEditingController::with_text(self.controller.committed_text());
/// +                    TextEditingController::with_text(self.controller.text());
/// ```
#[test]
pub(crate) fn dropping_a_composing_controller_keeps_the_preedit_out_of_the_value() {
    use std::cell::RefCell;

    use flui_platform::text::store::{
        Composition, LockGrant, LockOutcome, LockTiming,
        utf16::{Utf16Offset, Utf16Range},
    };

    let form = FormHandle::new();
    let field = FormFieldHandle::new();
    let controller = TextEditingController::new();
    let node = FocusNode::with_debug_label("composing, then internalized");
    let validated = Rc::new(RefCell::new(Vec::new()));
    let configure = |text_field: RawTextFormField| {
        let seen = Rc::clone(&validated);
        Form::new(
            text_field
                .validator(move |value: &String| {
                    seen.borrow_mut().push(value.clone());
                    None
                })
                .focus_node(Rc::clone(&node))
                .handle(field.clone()),
        )
        .handle(form.clone())
    };
    let mut harness =
        crate::common::harness::mount_with_ime(configure(RawTextFormField::new(controller)));
    let _ = node.request_focus();
    harness.tick();
    let store = harness
        .active_text_store()
        .expect("the focused field is the active IME client");
    let composing = Utf16Range::try_new(Utf16Offset::new(2), Utf16Offset::new(6)).expect("ordered");
    let outcome = store.request_lock(
        LockGrant::read_write(move |session| {
            session
                .insert_at_selection("東京おおさか")
                .expect("in range");
            session
                .set_composition(Some(Composition {
                    range: composing,
                    hides_caret: false,
                }))
                .expect("in range");
        }),
        LockTiming::Sync,
    );
    assert_eq!(outcome, Ok(LockOutcome::Granted));
    harness.tick();
    assert_eq!(field.value(), "東京", "the committed text before the swap");

    harness.swap_root(configure(RawTextFormField::with_initial_value("")));
    harness.tick();
    validated.borrow_mut().clear();
    assert!(form.validate());
    assert_eq!(
        field.value(),
        "東京",
        "the field's own controller holds the committed text, not the preedit"
    );
    assert_eq!(
        *validated.borrow(),
        ["東京"],
        "the validator saw only the committed text"
    );
}

/// An input method reconverts "abc" and shows "xyz" while still composing,
/// and the application sets the field's value to "xyz": the visible text is
/// already the value, so the composition ends and "xyz" is the committed
/// text, the value the field reports.
///
/// Red-check: write the value with `set_text` alone — the equal buffer makes
/// it a no-op, the composition stays, and the field still reports "abc".
/// ```diff
/// src/form/text_form_field_core.rs
/// -                    sink.end_composition();
/// +                    sink.set_text(value.clone());
/// ```
#[test]
pub(crate) fn setting_the_shown_text_as_the_value_ends_a_reconversion() {
    use flui_platform::text::store::{
        Composition, LockGrant, LockOutcome, LockTiming,
        utf16::{Utf16Offset, Utf16Range},
    };

    let form = FormHandle::new();
    let field = FormFieldHandle::new();
    let controller = TextEditingController::with_text("abc");
    let node = FocusNode::with_debug_label("reconverting");
    let mut harness = crate::common::harness::mount_with_ime(
        Form::new(
            RawTextFormField::new(controller.clone())
                .focus_node(Rc::clone(&node))
                .handle(field.clone()),
        )
        .handle(form),
    );
    let _ = node.request_focus();
    harness.tick();
    let store = harness
        .active_text_store()
        .expect("the focused field is the active IME client");
    let whole = Utf16Range::try_new(Utf16Offset::new(0), Utf16Offset::new(3)).expect("ordered");
    let composing = Some(Composition {
        range: whole,
        hides_caret: false,
    });
    let outcome = store.request_lock(
        LockGrant::read_write(move |session| {
            session.set_composition(composing).expect("in range");
            session.replace(whole, "xyz").expect("in range");
            session.set_composition(composing).expect("in range");
        }),
        LockTiming::Sync,
    );
    assert_eq!(outcome, Ok(LockOutcome::Granted));
    harness.tick();
    assert_eq!(controller.text(), "xyz");
    assert_eq!(field.value(), "abc", "the reconversion stands for \"abc\"");

    field.set_value("xyz".to_owned());
    harness.tick();
    assert_eq!(controller.composing_range(), None, "the composition ended");
    assert_eq!(controller.text(), "xyz");
    assert_eq!(field.value(), "xyz", "the requested value is the field's");
}

/// An input method composes a new "X" after "ab", and the application sets
/// the field's value to the "abX" the field shows: the composition ends, so
/// "abX" is committed and is the field's value.
///
/// Red-check: write the value with `set_text` alone — the equal buffer makes
/// it a no-op and the field keeps reporting "ab".
/// ```diff
/// src/form/text_form_field_core.rs
/// -                    sink.end_composition();
/// +                    sink.set_text(value.clone());
/// ```
#[test]
pub(crate) fn setting_the_shown_preedit_as_the_value_commits_it() {
    use flui_platform::text::store::{
        Composition, LockGrant, LockOutcome, LockTiming,
        utf16::{Utf16Offset, Utf16Range},
    };

    let field = FormFieldHandle::new();
    let controller = TextEditingController::with_text("ab");
    let node = FocusNode::with_debug_label("composing new text");
    let mut harness = crate::common::harness::mount_with_ime(Form::new(
        RawTextFormField::new(controller.clone())
            .focus_node(Rc::clone(&node))
            .handle(field.clone()),
    ));
    let _ = node.request_focus();
    harness.tick();
    let store = harness
        .active_text_store()
        .expect("the focused field is the active IME client");
    let outcome = store.request_lock(
        LockGrant::read_write(|session| {
            session.insert_at_selection("X").expect("in range");
            session
                .set_composition(Some(Composition {
                    range: Utf16Range::try_new(Utf16Offset::new(2), Utf16Offset::new(3))
                        .expect("ordered"),
                    hides_caret: false,
                }))
                .expect("in range");
        }),
        LockTiming::Sync,
    );
    assert_eq!(outcome, Ok(LockOutcome::Granted));
    harness.tick();
    assert_eq!(controller.text(), "abX");
    assert_eq!(field.value(), "ab", "the preedit is not committed yet");

    field.set_value("abX".to_owned());
    harness.tick();
    assert_eq!(controller.composing_range(), None, "the composition ended");
    assert_eq!(field.value(), "abX", "the requested value is the field's");
}

/// A form reset while an input method composes "X" after the committed "ab"
/// puts the field back to its initial value without the preedit, though the
/// committed text already equals that value.
///
/// Red-check: write the reset through the change path — the committed text
/// equals the value, so nothing is written and "abX" stays composing.
/// ```diff
/// src/form/text_form_field_core.rs
/// -                if write == ValueWrite::Change && sink.committed_text() == *value {
/// +                let _ = write;
/// +                if sink.committed_text() == *value {
/// ```
#[test]
pub(crate) fn a_reset_mid_composition_removes_the_preedit() {
    use flui_platform::text::store::{
        Composition, LockGrant, LockOutcome, LockTiming,
        utf16::{Utf16Offset, Utf16Range},
    };

    let form = FormHandle::new();
    let field = FormFieldHandle::new();
    let controller = TextEditingController::with_text("ab");
    let node = FocusNode::with_debug_label("reset mid-composition");
    let probe = SignalProbe::new({
        let (form, field, controller, node) = (
            form.clone(),
            field.clone(),
            controller.clone(),
            Rc::clone(&node),
        );
        move |_| {
            Form::new(
                RawTextFormField::new(controller.clone())
                    .focus_node(Rc::clone(&node))
                    .handle(field.clone()),
            )
            .handle(form.clone())
        }
    });
    let mut harness = crate::common::harness::mount_with_ime(probe.view());
    let _ = node.request_focus();
    harness.tick();
    let store = harness
        .active_text_store()
        .expect("the focused field is the active IME client");
    let outcome = store.request_lock(
        LockGrant::read_write(|session| {
            session.insert_at_selection("X").expect("in range");
            session
                .set_composition(Some(Composition {
                    range: Utf16Range::try_new(Utf16Offset::new(2), Utf16Offset::new(3))
                        .expect("ordered"),
                    hides_caret: false,
                }))
                .expect("in range");
        }),
        LockTiming::Sync,
    );
    assert_eq!(outcome, Ok(LockOutcome::Granted));
    harness.tick();
    assert_eq!(controller.text(), "abX", "precondition: composing");
    assert_eq!(field.value(), "ab");

    probe
        .write(|ctx| form.reset(ctx))
        .expect("same presentation");
    harness.tick();
    assert_eq!(controller.composing_range(), None, "the preedit is gone");
    assert_eq!(controller.text(), "ab", "the initial value is shown");
    assert_eq!(field.value(), "ab");
}

#[test]
pub(crate) fn a_panicking_reset_callback_does_not_disable_later_form_validation() {
    let form = FormHandle::new();
    let field = FormFieldHandle::new();
    let controller = TextEditingController::with_text("valid");
    let (mut laid, probe) = mount_probed(
        Form::new(
            RawTextFormField::new(controller.clone())
                .handle(field.clone())
                .validator(required("Required"))
                .on_reset(|_ctx| -> () { panic!("test callback failure") }),
        )
        .handle(form.clone())
        .autovalidate_mode(AutovalidateMode::OnUserInteraction),
    );
    probe
        .write(|ctx| field.did_change(ctx, String::new()))
        .expect("same presentation");
    laid.tick();
    assert!(
        laid.find_text("Required").is_some(),
        "precondition: the edited field shows its error"
    );

    let result = flui_foundation::panic::catch(|| {
        probe
            .write(|ctx| form.reset(ctx))
            .expect("same presentation");
    });
    assert!(result.is_err(), "callback panic propagates");
    assert_eq!(controller.text(), "valid", "the controller was reset");
    assert_eq!(field.error_text(), None, "the error state was reset");
    laid.tick();
    assert!(
        laid.find_text("Required").is_none(),
        "the committed reset remains dirty when on_reset panics"
    );

    probe
        .write(|ctx| field.did_change(ctx, String::new()))
        .expect("same presentation");
    assert_eq!(field.error_text().as_deref(), Some("Required"));
}

/// One handle names one mounted form. A second simultaneous mount must fail
/// before its configuration can replace the first form's callback or owner.
///
/// Fails without an attachment lease because `Form::create_state` configures
/// the shared handle and the second `init_state` replaces its writer.
#[test]
pub(crate) fn a_form_handle_refuses_a_second_simultaneous_mount_before_mutating_the_first() {
    let form = FormHandle::new();
    let field = FormFieldHandle::new();
    let first_changes = Rc::new(Cell::new(0));
    let observed_first = Rc::clone(&first_changes);
    let mounted_form = form.clone();
    let mounted_field = field.clone();
    let first_probe = SignalProbe::new(move |_| {
        let observed_first = Rc::clone(&observed_first);
        Form::new(RawTextFormField::with_initial_value("first").handle(mounted_field.clone()))
            .handle(mounted_form.clone())
            .on_changed(move |_ctx| observed_first.set(observed_first.get() + 1))
    });
    let _first_tree = lay_out(first_probe.view(), tight(400.0, 300.0));

    let duplicate_changes = Rc::new(Cell::new(0));
    let observed_duplicate = Rc::clone(&duplicate_changes);
    let duplicate_form = form.clone();
    let (duplicate_tree, log) = flui_testing::log_capture::capture(|| {
        lay_out(
            Form::new(SizedBox::shrink())
                .handle(duplicate_form)
                .on_changed(move |_ctx| {
                    observed_duplicate.set(observed_duplicate.get() + 1);
                }),
            tight(400.0, 300.0),
        )
    });
    assert!(
        log.contains("FormHandle is already attached"),
        "the caller-triggerable refusal is reported without unwinding: {log}"
    );
    assert_eq!(
        form.take_attachment_error(),
        Some(FormHandleAlreadyAttached),
        "the refusal is available as a typed diagnostic"
    );

    first_probe
        .write(|ctx| field.did_change(ctx, "edited".to_owned()))
        .expect("the original form remains attached");
    assert_eq!(first_changes.get(), 1);
    assert_eq!(
        duplicate_changes.get(),
        0,
        "the refused form cannot replace the original callback"
    );

    drop(duplicate_tree);
    first_probe
        .write(|ctx| field.did_change(ctx, "still attached".to_owned()))
        .expect("disposing the refused form cannot detach the original form");
    assert_eq!(first_changes.get(), 2);
}

/// A disabled field skips form-level autovalidation on mount, on sibling edits,
/// on form reconfiguration, and on focus loss, while an explicit `validate()`
/// still runs on it.
#[test]
pub(crate) fn disabled_fields_skip_form_autovalidation_across_modes_and_rebuilds() {
    use flui_testing::scenario::Tester;
    use flui_view::prelude::*;
    use flui_widgets::{Column, Focus, FormField, Semantics, Text};

    // 1. Form with AutovalidateMode::Always on mount: enabled validates, disabled does not.
    let always_form = FormHandle::new();
    let enabled_always = FormFieldHandle::new();
    let disabled_always = FormFieldHandle::new();
    let t = Tester::mount(
        Form::new(Column::new(vec![
            Semantics::new()
                .label("Enabled field")
                .child(
                    RawTextFormField::with_initial_value("")
                        .handle(enabled_always.clone())
                        .validator(required("Enabled required")),
                )
                .boxed(),
            Semantics::new()
                .label("Disabled field")
                .child(
                    RawTextFormField::with_initial_value("")
                        .handle(disabled_always.clone())
                        .enabled(false)
                        .validator(required("Disabled required")),
                )
                .boxed(),
        ]))
        .handle(always_form.clone())
        .autovalidate_mode(AutovalidateMode::Always),
    );
    assert_eq!(
        enabled_always.error_text().as_deref(),
        Some("Enabled required"),
        "enabled field autovalidates on mount under Form::Always"
    );
    assert_eq!(
        disabled_always.error_text(),
        None,
        "disabled field must not autovalidate on mount under Form::Always"
    );
    assert!(
        !always_form.validate(),
        "explicit FormHandle::validate() still validates disabled fields"
    );
    assert_eq!(
        disabled_always.error_text().as_deref(),
        Some("Disabled required"),
        "explicit validate() surfaces the disabled field's error"
    );
    t.finish();

    // 2. Form with OnUserInteraction, OnUserInteractionIfError, and reconfiguration to Always.
    let edit_form = FormHandle::new();
    let active_field = FormFieldHandle::new();
    let disabled_field = FormFieldHandle::new();

    type ModeSlot =
        Rc<std::cell::RefCell<Option<(Signal<AutovalidateMode>, flui_view::WriterSource)>>>;

    // Use a lightweight StatefulView so we can switch the form's AutovalidateMode cleanly.
    #[derive(Clone)]
    struct SwitchableForm {
        form: FormHandle,
        active: FormFieldHandle<String>,
        disabled: FormFieldHandle<String>,
        mode: ModeSlot,
    }
    struct SwitchableFormState {
        mode: Signal<AutovalidateMode>,
        writer: flui_view::WriterSource,
    }
    impl View for SwitchableForm {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }
    impl StatefulView for SwitchableForm {
        type State = SwitchableFormState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
            let mode = ctx.signal(AutovalidateMode::OnUserInteraction);
            let writer = ctx.writer_source();
            *self.mode.borrow_mut() = Some((mode, writer.clone()));
            SwitchableFormState { mode, writer }
        }
    }
    impl ViewState<SwitchableForm> for SwitchableFormState {
        fn build(&self, view: &SwitchableForm, ctx: &dyn BuildContext) -> impl IntoView {
            let _ = &self.writer;
            Form::new(Column::new(vec![
                Semantics::new()
                    .label("Active field")
                    .child(
                        RawTextFormField::with_initial_value("ok")
                            .handle(view.active.clone())
                            .validator(required("Active required")),
                    )
                    .boxed(),
                Semantics::new()
                    .label("Disabled sibling")
                    .child(
                        RawTextFormField::with_initial_value("")
                            .handle(view.disabled.clone())
                            .enabled(false)
                            .validator(required("Disabled required")),
                    )
                    .boxed(),
            ]))
            .handle(view.form.clone())
            .autovalidate_mode(self.mode.get(ctx))
        }
    }

    let switch_slot = Rc::new(std::cell::RefCell::new(None));
    let mut t = Tester::mount(SwitchableForm {
        form: edit_form,
        active: active_field.clone(),
        disabled: disabled_field.clone(),
        mode: Rc::clone(&switch_slot),
    });
    let (mode_sig, writer) = switch_slot.borrow().clone().expect("mounted");

    // Edit the active sibling under Form::OnUserInteraction.
    writer
        .write(|ctx| active_field.did_change(ctx, String::new()))
        .expect("attached");
    t.pump();
    assert_eq!(
        active_field.error_text().as_deref(),
        Some("Active required"),
        "active field autovalidates on edit"
    );
    assert_eq!(
        disabled_field.error_text(),
        None,
        "disabled sibling must not autovalidate when another field changes under OnUserInteraction"
    );

    // Switch form to OnUserInteractionIfError (active already has an error) and edit again.
    writer
        .write(|ctx| mode_sig.set(ctx, AutovalidateMode::OnUserInteractionIfError))
        .expect("write");
    t.pump();
    assert_eq!(
        disabled_field.error_text(),
        None,
        "disabled sibling must not autovalidate when form reconfigures to OnUserInteractionIfError"
    );
    writer
        .write(|ctx| active_field.did_change(ctx, String::new()))
        .expect("attached");
    t.pump();
    assert_eq!(
        disabled_field.error_text(),
        None,
        "disabled sibling must not autovalidate on edit under OnUserInteractionIfError"
    );

    // Reconfigure form to AutovalidateMode::Always.
    writer
        .write(|ctx| mode_sig.set(ctx, AutovalidateMode::Always))
        .expect("write");
    t.pump();
    assert_eq!(
        disabled_field.error_text(),
        None,
        "disabled sibling must not autovalidate when form reconfigures to Always"
    );
    t.finish();

    // 3. OnUnfocus on both field and form: disabled field must not validate on blur.
    let disabled_node = FocusNode::with_debug_label("disabled-unfocus");
    let enabled_node = FocusNode::with_debug_label("enabled-unfocus");
    let disabled_unfocus = FormFieldHandle::new();
    let enabled_unfocus = FormFieldHandle::new();
    let dn = Rc::clone(&disabled_node);
    let en = Rc::clone(&enabled_node);
    let mut t = Tester::mount(
        Form::new(Column::new(vec![
            FormField::new(String::new(), move |_ctx, field| {
                Focus::new(Text::new(
                    field.error_text().unwrap_or_else(|| "clean".to_owned()),
                ))
                .focus_node(Rc::clone(&dn))
                .boxed()
            })
            .handle(disabled_unfocus.clone())
            .enabled(false)
            .autovalidate_mode(AutovalidateMode::OnUnfocus)
            .validator(required("Disabled blur error"))
            .boxed(),
            FormField::new(String::new(), move |_ctx, field| {
                Focus::new(Text::new(
                    field.error_text().unwrap_or_else(|| "clean".to_owned()),
                ))
                .focus_node(Rc::clone(&en))
                .boxed()
            })
            .handle(enabled_unfocus.clone())
            .validator(required("Enabled blur error"))
            .boxed(),
        ]))
        .autovalidate_mode(AutovalidateMode::OnUnfocus),
    );
    let _ = disabled_node.request_focus();
    t.pump();
    let _ = enabled_node.request_focus();
    t.pump();
    assert_eq!(
        disabled_unfocus.error_text(),
        None,
        "disabled field must not autovalidate on unfocus"
    );
    enabled_node.unfocus();
    t.pump();
    assert_eq!(
        enabled_unfocus.error_text().as_deref(),
        Some("Enabled blur error"),
        "enabled field still autovalidates on unfocus under Form::OnUnfocus"
    );
    t.finish();
}

/// A parent that gives a field a new validator, or withdraws its forced error, under a form
/// that validates on its own sees the new verdict at once. The form is updated before its
/// fields, so its own pass still asks the old configuration. A form that does not validate on
/// its own leaves the shown error alone.
#[test]
pub(crate) fn a_reconfigured_field_is_validated_by_its_forms_mode() {
    use flui_testing::scenario::Tester;
    use flui_view::WriterSource;
    use flui_view::prelude::*;
    use flui_widgets::Semantics;

    type Slot = Rc<std::cell::RefCell<Option<(Signal<Step>, WriterSource)>>>;

    /// The shortest text the validator takes, and the error the parent forces.
    #[derive(Clone, Copy, PartialEq)]
    struct Step(usize, Option<&'static str>);

    #[derive(Clone)]
    struct Parent {
        mode: AutovalidateMode,
        enabled: bool,
        field: FormFieldHandle<String>,
        first: Step,
        slot: Slot,
    }
    struct ParentState(Signal<Step>);
    impl View for Parent {
        fn create_element(self: Rc<Self>) -> flui_view::element::ElementKind {
            flui_view::element::ElementKind::stateful(self)
        }
    }
    impl StatefulView for Parent {
        type State = ParentState;
        fn create_state(&self, ctx: &dyn LifecycleContext) -> ParentState {
            let step = ctx.signal(self.first);
            *self.slot.borrow_mut() = Some((step, ctx.writer_source()));
            ParentState(step)
        }
    }
    impl ViewState<Parent> for ParentState {
        fn build(&self, view: &Parent, ctx: &dyn BuildContext) -> impl IntoView {
            let Step(shortest, forced) = self.0.get(ctx);
            let mut field = RawTextFormField::with_initial_value("abcd")
                .handle(view.field.clone())
                .enabled(view.enabled)
                .validator(move |text| (text.len() < shortest).then(|| "short".to_owned()));
            if let Some(forced) = forced {
                field = field.force_error_text(forced);
            }
            Form::new(Semantics::new().label("Code").child(field)).autovalidate_mode(view.mode)
        }
    }

    use AutovalidateMode::{Always, Disabled};
    let server = Some("server error");
    for (case, mode, enabled, first, then, expected) in [
        (
            "tightened",
            Always,
            true,
            Step(3, None),
            Step(5, None),
            Some("short"),
        ),
        ("loosened", Always, true, Step(5, None), Step(3, None), None),
        (
            "withdrawn",
            Always,
            true,
            Step(5, server),
            Step(5, None),
            Some("short"),
        ),
        (
            "disabled field",
            Always,
            false,
            Step(3, None),
            Step(5, None),
            None,
        ),
        (
            "disabled mode",
            Disabled,
            true,
            Step(3, None),
            Step(5, None),
            None,
        ),
    ] {
        let field = FormFieldHandle::new();
        let slot: Slot = Rc::default();
        let mut t = Tester::mount(Parent {
            mode,
            enabled,
            field: field.clone(),
            first,
            slot: Rc::clone(&slot),
        });
        let (step, writer) = slot.borrow().clone().expect("mounted");
        writer.write(|ctx| step.set(ctx, then)).expect("attached");
        t.pump();
        assert_eq!(field.error_text().as_deref(), expected, "{case}");
        t.finish();
    }
}

/// A form submitted with errors saves nothing and moves the focus to the first field that has one,
/// in the order Tab visits them and past a field nothing can focus. The field comes back into view.
/// Once every value passes, the form is saved.
///
/// Red-check: leave the focus on the button; leave the field out of view.
/// ```diff
/// src/form/mod.rs
/// -        if let Some(node) = self.first_error_to_focus() {
/// +        if let Some(node) = self.first_error_to_focus().filter(|_| false) {
/// ```
/// ```diff
/// src/form/mod.rs
/// -            let _ = node.request_focus_with(FocusCause::Traversal);
/// +            let _ = node.request_focus_with(FocusCause::Press);
/// ```
#[test]
fn a_form_submitted_with_errors_takes_the_focus_to_the_first() {
    use flui_protocol::{locator::Locator, wire::Role};
    use flui_testing::scenario::{Find, Tester, find, matcher};
    use flui_view::prelude::*;
    use flui_widgets::{Column, RawButton, Semantics, SingleChildScrollView, Text};

    let form = FormHandle::new();
    let saved = Rc::new(Cell::new(0));
    let country_is_known = Rc::new(Cell::new(false));
    let field = |label: &'static str, enabled: bool| {
        let saved = Rc::clone(&saved);
        let known = Rc::clone(&country_is_known);
        Semantics::new()
            .label(label)
            .child(
                RawTextFormField::with_initial_value("")
                    .enabled(enabled)
                    .validator(move |text: &String| {
                        let passes = if enabled {
                            !text.is_empty()
                        } else {
                            known.get()
                        };
                        (!passes).then(|| format!("{label} is required"))
                    })
                    .on_saved(move |_ctx, _text| saved.set(saved.get() + 1)),
            )
            .boxed()
    };
    let submit = form.clone();
    let mut t = Tester::mount(
        SingleChildScrollView::new().child(
            Form::new(Column::new(vec![
                field("Country", false),
                field("Name", true),
                field("City", true),
                SizedBox::new(100.0, 2000.0).boxed(),
                RawButton::new(Text::new("Send"))
                    .on_pressed(move |ctx| submit.submit(ctx).map(drop))
                    .boxed(),
            ]))
            .handle(form),
        ),
    );
    let send = find::button("Send");
    let node = |label: &str| Find::from_locator(Locator::role(Role::TextInput).name(label));
    t.scroll_into_view(&send);
    t.tap(&send);
    t.expect(&node("Name"), matcher::focused());
    t.expect(&node("Name"), matcher::visible());
    assert_eq!(saved.get(), 0);

    country_is_known.set(true);
    for label in ["Name", "City"] {
        t.type_text(&node(label), "Oslo");
    }
    t.scroll_into_view(&send);
    t.tap(&send);
    assert_eq!(saved.get(), 3, "every field is saved once");
    t.finish();
}

/// The first field with an error is the one Tab visits first, wherever the fields are: one read
/// before a field that joined earlier, one past a section that is a scope of its own with nothing
/// to focus in it, and one in a list that is one Tab stop. The input itself says what is wrong.
///
/// Red-check: take the fields in the order they joined; look only in the scope of the first; do not
/// look into a list; leave the error to the line below the input.
/// ```diff
/// src/form/mod.rs
/// -        (scope.sorted_traversal_order(None).into_iter()).find_map(|node| {
/// +        (scope.as_focus_node().descendants()).filter(|n| !n.is_scope() && n.can_request_focus()).find_map(|node| {
/// ```
/// ```diff
/// src/form/mod.rs
/// -        while !(places.iter()).all(|place| inside(place, scope.as_focus_node())) {
/// +        while false {
/// ```
/// ```diff
/// src/form/mod.rs
/// -            first_error_in_subtree(&node, &corrects)
/// +            None
/// ```
/// ```diff
/// src/form/raw_text_form_field.rs
/// -                field = field.semantic_hint(error.as_str());
/// +                let _ = error;
/// ```
#[test]
fn the_first_error_is_the_one_tab_visits_first() {
    use flui_protocol::{locator::Locator, wire::Role};
    use flui_testing::scenario::{Find, Tester, find, matcher};
    use flui_view::prelude::*;
    use flui_widgets::{Column, FocusScope, ListView, RawButton, Semantics, Text};

    fn field(label: &'static str, enabled: bool) -> BoxedView {
        let input = RawTextFormField::with_initial_value("")
            .enabled(enabled)
            .validator(move |_: &String| Some(format!("{label} is required")));
        Semantics::new().label(label).child(input).boxed()
    }
    let shown_first = Column::new(vec![
        field("Second", true),
        Semantics::new()
            .reading_rank(-1)
            .child(field("First", true))
            .boxed(),
    ]);
    let sections = Column::new(vec![
        FocusScope::new(field("Off", false)).boxed(),
        field("First", true),
    ]);
    let list = ListView::new(60.0, vec![field("Off", false), field("First", true)]).focusable(true);
    for (case, fields) in [
        ("a field shown first and built last", shown_first.boxed()),
        ("a section", sections.boxed()),
        ("a list", SizedBox::new(300.0, 200.0).child(list).boxed()),
    ] {
        let form = FormHandle::new();
        let submit = form.clone();
        let mut t = Tester::mount(Column::new(vec![
            RawButton::new(Text::new("Send"))
                .on_pressed(move |ctx| submit.submit(ctx).map(drop))
                .boxed(),
            Form::new(fields).handle(form).boxed(),
        ]));
        t.tap(&find::button("Send"));
        let first = Find::from_locator(Locator::role(Role::TextInput).name("First"));
        t.expect(&first, matcher::focused());
        let said = t.read(&first).description;
        assert_eq!(said.as_deref(), Some("First is required"), "{case}");
        t.finish();
    }
}

/// Inside a focusable list where a later row was mounted and pinned before row 0 mounted (so raw
/// focus-tree attachment order puts the later row ahead of row 0), `FormHandle::submit` must
/// still focus the first failing row in logical row order.
#[test]
fn first_error_in_reordered_focusable_list_follows_row_order() {
    use flui_protocol::{locator::Locator, wire::Role};
    use flui_testing::scenario::{Find, Tester, find, matcher};
    use flui_view::prelude::*;
    use flui_widgets::{
        Column, ListView, RawButton, ScrollController, ScrollView, Semantics, SizedBox, Text,
    };

    let controller = ScrollController::with_initial_scroll_offset(600.0);
    let form = FormHandle::new();
    let submit = form.clone();
    let list = ListView::builder(15, 60.0, |index| {
        let label = format!("Row {index}");
        let err = format!("Row {index} is required");
        let input =
            RawTextFormField::with_initial_value("").validator(move |_: &String| Some(err.clone()));
        Some(Semantics::new().label(label).child(input).boxed())
    })
    .controller(controller.clone())
    .focusable(true);

    let mut t = Tester::mount(Column::new(vec![
        RawButton::new(Text::new("Send"))
            .on_pressed(move |ctx| submit.submit(ctx).map(drop))
            .boxed(),
        Form::new(SizedBox::new(300.0, 240.0).child(list))
            .handle(form)
            .boxed(),
    ]));

    // Tap Row 10 while scrolled to offset 600 so Row 10 is pinned via `KeepAliveLease` and stays
    // attached at the front of the list FocusNode's children even after scrolling back to the top.
    let row_10 = Find::from_locator(Locator::role(Role::TextInput).name("Row 10"));
    t.tap(&row_10);
    t.expect(&row_10, matcher::focused());

    // Jump back to the top so Row 0 mounts after Row 10 in the focus tree's raw children list.
    controller.jump_to(0.0).expect("jump to top");
    t.pump();

    t.tap(&find::button("Send"));
    let row_0 = Find::from_locator(Locator::role(Role::TextInput).name("Row 0"));
    t.expect(&row_0, matcher::focused());
    t.finish();
}
