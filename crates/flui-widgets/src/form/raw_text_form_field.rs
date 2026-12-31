//! [`RawTextFormField`] — a [`RawTextField`] in a [`FormField<String>`].
//!
//! [`FormField<String>`]: super::FormField

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_interaction::focus::FocusNode;
use flui_painting::styling::Color;
use flui_painting::typography::{TextAlign, TextStyle};
use flui_platform::text::store::TextInputOptions;
use flui_view::element::ElementKind;
use flui_view::prelude::*;

use super::AutovalidateMode;
use super::form_field::FormFieldHandle;
use super::text_form_field_core::{TextFormFieldConfig, TextFormFieldCore};
use crate::flex::Column;
use crate::semantics::Semantics;
use crate::text::{FieldLines, RawTextField, Text, TextEditingController};
use flui_objects::{CrossAxisAlignment, MainAxisSize};
use flui_semantics::LiveSetting;
use flui_view::handler::{event_callback, ref_callback};

/// The error line's colour: Material's baseline error red, since this
/// theme-free field has no theme to take one from.
const ERROR_COLOR: Color = Color::rgb(176, 0, 32);

/// A [`RawTextField`] in a [`FormField<String>`](super::FormField) with a
/// plain error line — the theme-free text form field;
/// `flui_material::TextFormField` is the themed one.
///
/// Named `Raw…` for the reason [`RawTextField`] is: the facade's
/// `TextFormField` means the Material one whenever that feature is on.
///
/// Two constructors put "an initial value or a controller, not both"
/// into the types: [`Self::new`] edits a caller's controller and
/// starts from its text, [`Self::with_initial_value`] owns its controller.
///
/// The error line is a live region, so assistive technology announces an
/// error when it appears.
#[derive(Clone, Debug)]
pub struct RawTextFormField {
    config: TextFormFieldConfig,
    site: CreationSite,
}

impl RawTextFormField {
    /// A field editing `controller`; its initial value is the controller's
    /// text when the field mounts.
    #[must_use]
    #[track_caller]
    pub fn new(controller: TextEditingController) -> Self {
        Self {
            config: TextFormFieldConfig::with_controller(controller),
            site: CreationSite::here(),
        }
    }

    /// A field that owns its controller, starting at `value`.
    #[must_use]
    #[track_caller]
    pub fn with_initial_value(value: impl Into<String>) -> Self {
        Self {
            config: TextFormFieldConfig::with_initial_value(value.into()),
            site: CreationSite::here(),
        }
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

    /// Whether the field accepts input and autovalidates (default `true`).
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.config.enabled = enabled;
        self
    }

    /// Whether the input takes the focus when it mounts (default `false`);
    /// see [`EditableText::autofocus`](crate::EditableText::autofocus).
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

    /// Align each line of the input (default [`TextAlign::Start`]); see
    /// [`EditableText::text_align`](crate::EditableText::text_align).
    #[must_use]
    pub fn text_align(mut self, align: TextAlign) -> Self {
        self.config.text_align = align;
        self
    }

    /// Let the input be focused, selected and copied but not changed (default
    /// `false`); see [`EditableText::read_only`](crate::EditableText::read_only).
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.config.read_only = read_only;
        self
    }

    /// How many lines the input shows (default [`FieldLines::ONE`]); see
    /// [`EditableText::lines`](crate::EditableText::lines).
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
    ///
    /// # Panics
    ///
    /// When the widget mounts, or a rebuild hands it the node, if the node is
    /// already hosted by another widget: a node is hosted by one widget at a
    /// time.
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
}

impl View for RawTextFormField {
    fn create_element(self: std::rc::Rc<Self>) -> ElementKind {
        ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

/// The state behind [`RawTextFormField`]: the controller it edits, bound to
/// its field's value.
#[derive(Debug)]
pub struct RawTextFormFieldState {
    core: TextFormFieldCore,
}

impl StatefulView for RawTextFormField {
    type State = RawTextFormFieldState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> RawTextFormFieldState {
        RawTextFormFieldState {
            core: TextFormFieldCore::new(&self.config),
        }
    }
}

impl ViewState<RawTextFormField> for RawTextFormFieldState {
    fn did_update_view(&mut self, old_view: &RawTextFormField, new_view: &RawTextFormField) {
        self.core.update(&old_view.config, &new_view.config);
    }

    fn build(&self, view: &RawTextFormField, _ctx: &dyn BuildContext) -> impl IntoView {
        self.core.build(&view.config, |input| {
            let error = input.field.error_text();
            let mut field = RawTextField::new(input.controller.clone())
                .obscure_text(input.obscure_text)
                .text_align(input.text_align)
                .read_only(input.read_only)
                .lines(input.lines)
                .text_input(input.text_input)
                .enabled(input.enabled)
                .autofocus(input.autofocus)
                .invalid(error.is_some())
                .on_changed(input.on_changed());
            if let Some(error) = &error {
                field = field.semantic_hint(error.as_str());
            }
            if let Some(node) = &input.focus_node {
                field = field.focus_node(Rc::clone(node));
            }
            if let Some(on_submitted) = input.on_submitted.clone() {
                field = field.on_submitted(move |ctx, text| on_submitted(ctx, text));
            }
            with_error_line(field.boxed(), error)
        })
    }
}

/// `input` above its error line, when there is an error.
fn with_error_line(input: BoxedView, error: Option<String>) -> BoxedView {
    let mut children = vec![input];
    if let Some(error) = error {
        children.push(
            Semantics::new()
                .container(true)
                .live_region(LiveSetting::Polite)
                .child(Text::new(error).style(TextStyle::default().with_color(ERROR_COLOR)))
                .boxed(),
        );
    }
    Column::new(children)
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .main_axis_size(MainAxisSize::Min)
        .boxed()
}
