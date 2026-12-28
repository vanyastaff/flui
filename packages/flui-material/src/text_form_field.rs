//! [`TextFormField`] — a Material [`TextField`] in a [`FormField<String>`].
//!
//! The field's error reaches the decoration's error line
//! (`decoration.copyWith(errorText: field.errorText)`), a user edit is the
//! field's `didChange`, and a reset writes the initial text back into the
//! controller. The field's value is the controller's committed text: what an
//! input method is still composing is neither validated nor saved (ADR-0090).
//! `flui_sdk::widgets::RawTextFormField` is the theme-free sibling;
//! both share `flui_sdk::widgets::__private::TextFormFieldCore`, and this type
//! supplies only the Material input.
//!
//! [`FormField<String>`]: flui_sdk::widgets::FormField

use std::rc::Rc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::interaction::FocusNode;
use flui_sdk::platform::text_store::TextInputOptions;
use flui_sdk::view::element::ElementKind;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::{TextFormFieldConfig, TextFormFieldCore};
use flui_sdk::widgets::{AutovalidateMode, FieldLines, FormFieldHandle, TextEditingController};

use crate::input_decorator::InputDecoration;
use crate::text_field::TextField;
use flui_sdk::view::handler::{event_callback, ref_callback};

/// A Material [`TextField`] in a [`FormField<String>`].
///
/// Two constructors put the "`initialValue` or `controller`, not both"
/// rule into the types: [`Self::new`] edits a caller's controller and
/// starts from its text, [`Self::with_initial_value`] owns its controller.
///
/// [`FormField<String>`]: flui_sdk::widgets::FormField
#[derive(Clone)]
pub struct TextFormField {
    /// Everything but `enabled`, which [`TextFormField::resolved_config`] settles.
    config: TextFormFieldConfig,
    enabled: Option<bool>,
    decoration: InputDecoration,
    site: CreationSite,
}

impl std::fmt::Debug for TextFormField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextFormField")
            .field("config", &self.config)
            .field("enabled", &self.enabled)
            .field("decoration", &self.decoration)
            .finish_non_exhaustive()
    }
}

impl TextFormField {
    /// A field editing `controller`; its initial value is the controller's
    /// text when the field mounts.
    #[must_use]
    #[track_caller]
    pub fn new(controller: TextEditingController) -> Self {
        Self {
            config: TextFormFieldConfig::with_controller(controller),
            enabled: None,
            decoration: InputDecoration::default(),
            site: CreationSite::here(),
        }
    }

    /// A field that owns its controller, starting at `value`.
    #[must_use]
    #[track_caller]
    pub fn with_initial_value(value: impl Into<String>) -> Self {
        Self {
            config: TextFormFieldConfig::with_initial_value(value.into()),
            enabled: None,
            decoration: InputDecoration::default(),
            site: CreationSite::here(),
        }
    }

    /// The field's decoration. The field's error, when it has one, replaces
    /// the decoration's `error_text`; without one, a caller-set `error_text`
    /// shows.
    #[must_use]
    pub fn decoration(mut self, decoration: InputDecoration) -> Self {
        self.decoration = decoration;
        self
    }

    /// Check the text; `Some(message)` is the error to show.
    #[must_use]
    pub fn validator(mut self, validator: impl Fn(&String) -> Option<String> + 'static) -> Self {
        self.config.validator = Some(Rc::new(validator));
        self
    }

    /// Receive the text when the form saves, with the `&mut EventContext<'_>`
    /// passed to `FormHandle::save`.
    #[must_use]
    #[track_caller]
    pub fn on_saved<F, R>(mut self, on_saved: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &String) -> R + 'static,
        R: EventOutcome,
    {
        self.config.on_saved = Some(ref_callback(on_saved));
        self
    }

    /// Called after the field resets, with the `&mut EventContext<'_>` passed to
    /// the reset.
    #[must_use]
    #[track_caller]
    pub fn on_reset<F, R>(mut self, on_reset: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        self.config.on_reset = Some(event_callback(on_reset));
        self
    }

    /// Whether the field accepts input and autovalidates. Unset, the decoration's
    /// [`InputDecoration::enabled`] decides, as in [`TextField`].
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = Some(enabled);
        self
    }

    /// Whether the input takes the focus when it mounts (default `false`);
    /// see [`TextField::autofocus`].
    #[must_use]
    pub fn autofocus(mut self, autofocus: bool) -> Self {
        self.config.autofocus = autofocus;
        self
    }

    /// When the field validates on its own.
    #[must_use]
    pub fn autovalidate_mode(mut self, mode: AutovalidateMode) -> Self {
        self.config.autovalidate_mode = mode;
        self
    }

    /// Show `text` as the error, whatever the validator says.
    #[must_use]
    pub fn force_error_text(mut self, text: impl Into<String>) -> Self {
        self.config.force_error_text = Some(text.into());
        self
    }

    /// Show every character as a bullet — a password field.
    #[must_use]
    pub fn obscure_text(mut self, obscure: bool) -> Self {
        self.config.obscure_text = obscure;
        self
    }

    /// How many lines the input shows (default [`FieldLines::ONE`]); see
    /// [`EditableText::lines`](flui_sdk::widgets::EditableText::lines).
    #[must_use]
    pub fn lines(mut self, lines: FieldLines) -> Self {
        self.config.lines = lines;
        self
    }

    /// What the field asks of the input method and the on-screen keyboard
    /// (default [`TextInputOptions::TEXT`]).
    #[must_use]
    pub fn text_input(mut self, text_input: TextInputOptions) -> Self {
        self.config.text_input = text_input;
        self
    }

    /// Use a caller-owned focus node.
    #[must_use]
    pub fn focus_node(mut self, focus_node: Rc<FocusNode>) -> Self {
        self.config.focus_node = Some(focus_node);
        self
    }

    /// Called with the dispatch's `&mut EventContext<'_>` and the text when Enter
    /// is pressed.
    #[must_use]
    #[track_caller]
    pub fn on_submitted<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &str) -> R + 'static,
        R: EventOutcome,
    {
        self.config.on_submitted = Some(ref_callback(callback));
        self
    }

    /// Drive the field through `handle`. A different handle on a later
    /// rebuild takes the mounted field over.
    #[must_use]
    pub fn handle(mut self, handle: FormFieldHandle<String>) -> Self {
        self.config.handle = Some(handle);
        self
    }

    /// The configuration with `enabled` settled: the field's own, else its decoration's.
    fn resolved_config(&self) -> TextFormFieldConfig {
        let mut config = self.config.clone();
        config.enabled = self.enabled.unwrap_or(self.decoration.enabled);
        config
    }
}

impl View for TextFormField {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

/// The state behind [`TextFormField`]: the controller it edits, bound to its
/// field's value.
#[derive(Debug)]
pub struct TextFormFieldState {
    core: TextFormFieldCore,
}

impl StatefulView for TextFormField {
    type State = TextFormFieldState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> TextFormFieldState {
        TextFormFieldState {
            core: TextFormFieldCore::new(&self.config),
        }
    }
}

impl ViewState<TextFormField> for TextFormFieldState {
    fn did_update_view(&mut self, old_view: &TextFormField, new_view: &TextFormField) {
        self.core.update(&old_view.config, &new_view.config);
    }

    fn build(&self, view: &TextFormField, _ctx: &dyn BuildContext) -> impl IntoView {
        let decoration = view.decoration.clone();
        self.core.build(&view.resolved_config(), move |input| {
            let mut decoration = decoration.clone();
            // `copyWith(errorText: field.errorText)`: a field error replaces
            // the caller's, and no field error keeps it.
            if let Some(error) = input.field.error_text() {
                decoration.error_text = Some(error);
            }
            let mut field = TextField::new(input.controller.clone())
                .decoration(decoration)
                .enabled(input.enabled)
                .autofocus(input.autofocus)
                .obscure_text(input.obscure_text)
                .lines(input.lines)
                .text_input(input.text_input)
                .on_changed(input.on_changed());
            if let Some(node) = &input.focus_node {
                field = field.focus_node(Rc::clone(node));
            }
            if let Some(on_submitted) = input.on_submitted.clone() {
                field = field.on_submitted(move |ctx, text| on_submitted(ctx, text));
            }
            field.boxed()
        })
    }
}
