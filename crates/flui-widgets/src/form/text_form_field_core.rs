//! What every text form field shares, whichever input it draws: its
//! configuration, the controller kept one with the field's value, and the
//! [`FormField<String>`] around the input.
//!
//! [`RawTextFormField`](super::RawTextFormField) and
//! `flui_material::TextFormField` differ only in the input they build, so
//! that is the one thing each supplies; the design-system crates reach this
//! module through `flui_widgets::__private`.

use std::rc::Rc;

use flui_interaction::focus::FocusNode;
use flui_painting::typography::TextAlign;
use flui_platform::text::store::TextInputOptions;
use flui_view::prelude::*;

use super::AutovalidateMode;
use super::form_field::{
    FormField, FormFieldHandle, FormFieldSetter, FormFieldValidator, ValueWrite,
};
use crate::text::{FieldLines, SubmitCallback, TextEditingController};
use flui_view::handler::EventCallback;

/// A text form field's configuration, whichever input it draws.
///
/// Workspace plumbing for the text form fields of this crate and the
/// design-system crates; not application API. The owning view's builder
/// methods write these fields.
#[derive(Clone)]
pub struct TextFormFieldConfig {
    /// The caller's controller; `None` makes the field own one, starting at
    /// `initial_value`.
    pub controller: Option<TextEditingController>,
    /// The starting text when the field owns its controller.
    pub initial_value: String,
    /// Checks the text; `Some(message)` is the error to show.
    pub validator: Option<FormFieldValidator<String>>,
    /// Receives the text when the form saves.
    pub on_saved: Option<FormFieldSetter<String>>,
    /// Called after the field resets.
    pub on_reset: Option<EventCallback>,
    /// Whether the field accepts input and autovalidates.
    pub enabled: bool,
    /// Whether the input takes the focus when it mounts.
    pub autofocus: bool,
    /// When the field validates on its own.
    pub autovalidate_mode: AutovalidateMode,
    /// Shown as the error, whatever the validator says.
    pub force_error_text: Option<String>,
    /// Whether every character shows as a bullet.
    pub obscure_text: bool,
    /// How each line of the input is aligned.
    pub text_align: TextAlign,
    /// Whether the input takes no edit.
    pub read_only: bool,
    /// How many lines the input shows.
    pub lines: FieldLines,
    /// What the field asks of the input method.
    pub text_input: TextInputOptions,
    /// A caller-owned focus node for the input.
    pub focus_node: Option<Rc<FocusNode>>,
    /// Called with the text when Enter is pressed.
    pub on_submitted: Option<SubmitCallback>,
    /// The handle the caller drives the field through.
    pub handle: Option<FormFieldHandle<String>>,
}

impl std::fmt::Debug for TextFormFieldConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextFormFieldConfig")
            .field("controller", &self.controller)
            .field("enabled", &self.enabled)
            .field("autovalidate_mode", &self.autovalidate_mode)
            .field("obscure_text", &self.obscure_text)
            .field("text_align", &self.text_align)
            .field("read_only", &self.read_only)
            .field("lines", &self.lines)
            .finish_non_exhaustive()
    }
}

impl TextFormFieldConfig {
    /// A field editing `controller`; its initial value is the controller's
    /// text when the field mounts.
    #[must_use]
    pub fn with_controller(controller: TextEditingController) -> Self {
        Self {
            controller: Some(controller),
            ..Self::with_initial_value(String::new())
        }
    }

    /// A field that owns its controller, starting at `value`.
    #[must_use]
    pub fn with_initial_value(value: String) -> Self {
        Self {
            controller: None,
            initial_value: value,
            validator: None,
            on_saved: None,
            on_reset: None,
            enabled: true,
            autofocus: false,
            autovalidate_mode: AutovalidateMode::Disabled,
            force_error_text: None,
            obscure_text: false,
            text_align: TextAlign::Start,
            read_only: false,
            lines: FieldLines::ONE,
            text_input: TextInputOptions::TEXT,
            focus_node: None,
            on_submitted: None,
            handle: None,
        }
    }
}

/// What a text form field's input is built from, handed to the input
/// builder on each build of the field.
#[derive(Clone)]
pub struct TextFormFieldInput {
    /// The controller the input edits.
    pub controller: TextEditingController,
    /// The field; read its `error_text` for the error to show.
    pub field: FormFieldHandle<String>,
    /// Whether the input accepts input.
    pub enabled: bool,
    /// Whether the input takes the focus when it mounts.
    pub autofocus: bool,
    /// Whether every character shows as a bullet.
    pub obscure_text: bool,
    /// How each line of the input is aligned.
    pub text_align: TextAlign,
    /// Whether the input takes no edit.
    pub read_only: bool,
    /// How many lines the input shows.
    pub lines: FieldLines,
    /// What the field asks of the input method.
    pub text_input: TextInputOptions,
    /// A caller-owned focus node for the input.
    pub focus_node: Option<Rc<FocusNode>>,
    /// Called with the text when Enter is pressed.
    pub on_submitted: Option<SubmitCallback>,
}

impl std::fmt::Debug for TextFormFieldInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextFormFieldInput")
            .field("controller", &self.controller)
            .field("field", &self.field)
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl TextFormFieldInput {
    /// The input's `on_changed`: a user edit is the field's `did_change`.
    #[track_caller]
    pub fn on_changed(&self) -> impl Fn(&mut EventContext<'_>, &str) + 'static {
        let field = self.field.clone();
        callback_ref(move |ctx, text: &str| {
            field.did_change(ctx, text.to_owned()).report();
        })
    }
}

/// A text form field's state: the controller it edits, kept one with its
/// field's value.
pub struct TextFormFieldCore {
    controller: TextEditingController,
    handle: FormFieldHandle<String>,
    initial_value: String,
}

impl std::fmt::Debug for TextFormFieldCore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextFormFieldCore")
            .field("controller", &self.controller)
            .field("handle", &self.handle)
            .finish_non_exhaustive()
    }
}

impl TextFormFieldCore {
    /// The state for a field mounting with `config` — the caller's
    /// controller or a new one, bound to the caller's handle or a new one.
    #[must_use]
    pub fn new(config: &TextFormFieldConfig) -> Self {
        let controller = config
            .controller
            .clone()
            .unwrap_or_else(|| TextEditingController::with_text(config.initial_value.clone()));
        let handle = config.handle.clone().unwrap_or_default();
        Self {
            initial_value: controller.committed_text(),
            controller,
            handle,
        }
    }

    /// Follow a reconfiguration: a new caller controller is edited from now
    /// on; dropping the caller's controller moves its committed text into one
    /// the field owns; a new handle takes the field over.
    pub fn update(&mut self, old: &TextFormFieldConfig, new: &TextFormFieldConfig) {
        match (&old.controller, &new.controller) {
            (_, Some(controller)) if !controller.is_same_controller(&self.controller) => {
                self.controller = controller.clone();
            }
            (Some(_), None) => {
                // The committed text, which is the field's value (ADR-0090):
                // a preedit stays with the caller's controller and the input
                // method composing in it, and is never committed by a
                // reconfiguration.
                self.controller =
                    TextEditingController::with_text(self.controller.committed_text());
            }
            _ => {}
        }
        match (&old.handle, &new.handle) {
            (_, Some(handle)) if !handle.same_field(&self.handle) => {
                self.handle = handle.clone();
            }
            (Some(_), None) => {
                self.handle = FormFieldHandle::new();
            }
            _ => {}
        }
    }

    /// The field around the input `input` builds, configured by `config`.
    #[must_use]
    pub fn build(
        &self,
        config: &TextFormFieldConfig,
        input: impl Fn(TextFormFieldInput) -> BoxedView + 'static,
    ) -> FormField<String> {
        let controller = self.controller.clone();
        let enabled = config.enabled;
        let autofocus = config.autofocus;
        let obscure_text = config.obscure_text;
        let text_align = config.text_align;
        let read_only = config.read_only;
        let lines = config.lines;
        let text_input = config.text_input;
        let focus_node = config.focus_node.clone();
        let on_submitted = config.on_submitted.clone();
        let sink = self.controller.clone();
        let source = self.controller.clone();
        let mut field = FormField::new(self.initial_value.clone(), move |_ctx, field| {
            input(TextFormFieldInput {
                controller: controller.clone(),
                field: field.clone(),
                enabled,
                autofocus,
                obscure_text,
                text_align,
                read_only,
                lines,
                text_input,
                focus_node: focus_node.clone(),
                on_submitted: on_submitted.clone(),
            })
        })
        .enabled(config.enabled)
        .autovalidate_mode(config.autovalidate_mode)
        .handle(self.handle.clone())
        // The field's value is the committed text (ADR-0090): what an input
        // method is still composing is neither validated nor saved, and a
        // value the controller already holds is not written back over the
        // composition. A reset is the exception: the field shows the initial
        // value and no preedit, whatever was committed.
        .value_binding(
            Rc::new(move |value: &String, write: ValueWrite| {
                if write == ValueWrite::Change && sink.committed_text() == *value {
                    return;
                }
                if sink.text() == *value {
                    // The text shown is already the value, but a composition
                    // stands for other text (a reconversion): ending it makes
                    // the shown text committed. `set_text` would see an equal
                    // buffer and leave the composition, and it must stay a
                    // no-op there for an owner that re-sets the same text on
                    // every build while the user composes.
                    sink.end_composition();
                } else {
                    sink.set_text(value.clone());
                }
            }),
            Rc::new(move || source.committed_text()),
        );
        field.validator.clone_from(&config.validator);
        field.on_saved.clone_from(&config.on_saved);
        field.on_reset.clone_from(&config.on_reset);
        field.force_error_text.clone_from(&config.force_error_text);
        field
    }
}
