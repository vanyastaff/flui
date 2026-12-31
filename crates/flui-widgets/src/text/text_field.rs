//! [`RawTextField`] — an [`EditableText`] with a plain border decoration and
//! press-to-focus behavior, for callers with no `Theme` ancestor.
//!
//! The themed text field lives in
//! [`flui_material::TextField`](https://docs.rs/flui-material) (M3
//! decoration via `InputDecorator`, live focus/enabled/error plumbing, theme
//! colors). This type is this crate's own plain stand-in: a fixed 1px
//! gray-border box with no theming, no label/hint/helper/error slots, and no
//! state-table colors — for a widgets-only tree with no `Theme` above it to
//! decorate from. Prefer `flui_material::TextField` whenever a `Theme` is
//! available.
//!
//! With no label slot, a `Semantics` label wrapping the field gives it its
//! accessible name, as one above Flutter's `EditableText` does:
//! `Semantics::new().label("New note").child(RawTextField::new(controller))`
//! is one text input named "New note".
//!
//! # Name
//!
//! Named `RawTextField`, not `TextField` — `flui::prelude` (the facade)
//! needs `TextField` to mean exactly one thing, the Material one, whenever
//! the `material` feature is on, with no shadowing and no feature-dependent
//! meaning for a name a caller might already be using. Before this rename,
//! both this type and `flui_material::TextField` were named `TextField`,
//! and the facade's prelude picked between them by having the Material one
//! explicitly shadow this one via Rust's explicit-import-over-glob rule —
//! technically sound, but `TextField`'s meaning then depended on whether the
//! `material` feature happened to be on, which is a feature-additivity
//! violation (enabling a Cargo feature is supposed to only ADD symbols, not
//! change what an existing name resolves to). See `ARCHITECTURE.md`,
//! "`RawTextField` and `RawTextFormField`, not `TextField` and
//! `TextFormField`".

use std::rc::Rc;

use flui_foundation::CreationSite;
use flui_foundation::geometry::EdgeInsets;
use flui_interaction::focus::{FocusCause, FocusNode};
use flui_objects::AnchoredText;
use flui_painting::styling::Color;
use flui_painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration};
use flui_painting::typography::TextAlign;
use flui_platform::text::store::TextInputOptions;
use flui_view::prelude::*;

use crate::interaction::Listener;
use crate::layout::Padding;
use crate::paint::DecoratedBox;
use crate::text::FieldLines;
use crate::text::anchor::{AnchoredPlaces, TextAnchor};
use crate::text::controller::TextEditingController;
use crate::text::editable_text::{EditableText, SubmitCallback, TextChanged};
use flui_view::handler::ref_callback;

// ============================================================================
// RawTextField
// ============================================================================

/// A plain decorated, press-to-focus text input field: wraps
/// [`EditableText`] with a fixed [`DecoratedBox`] border and a
/// [`Listener`] that requests focus when a pointer presses it. See the module docs: this
/// is a theme-free stand-in, not the Material `TextField` — prefer
/// `flui_material::TextField` whenever a `Theme` ancestor is available.
///
/// It has no label, hint, helper or error line, and its border does not change
/// with the focus; what [`EditableText`] does not support, it does not either.
#[derive(Clone)]
pub struct RawTextField {
    /// Controller that owns the text buffer and caret position.
    controller: TextEditingController,
    /// Optional caller-owned focus node. When absent, the state owns one for
    /// the field's mounted lifetime.
    external_focus_node: Option<Rc<FocusNode>>,
    /// Height of the caret bar, forwarded to [`EditableText`].
    caret_height: Option<f64>,
    /// Color of the caret bar when focused, forwarded to [`EditableText`].
    caret_color: Color,
    /// Inner padding between the decoration border and the text.
    content_padding: EdgeInsets,
    /// Forwarded to [`EditableText::obscure_text`] — a password field.
    obscure_text: bool,
    /// Forwarded to [`EditableText::text_align`].
    text_align: TextAlign,
    /// Forwarded to [`EditableText::read_only`].
    read_only: bool,
    /// Forwarded to [`EditableText::lines`].
    lines: FieldLines,
    /// Forwarded to [`EditableText::text_input`].
    text_input: TextInputOptions,
    /// Forwarded to [`EditableText::enabled`].
    enabled: bool,
    /// Forwarded to [`EditableText::autofocus`].
    autofocus: bool,
    /// Forwarded to [`EditableText::invalid`].
    invalid: bool,
    /// Forwarded to [`EditableText::semantic_hint`].
    semantic_hint: Option<String>,
    /// Forwarded to [`EditableText::identifier`].
    identifier: Option<std::sync::Arc<str>>,
    /// Forwarded to [`EditableText::on_changed`].
    on_changed: Option<TextChanged>,
    /// Forwarded to [`EditableText::on_submitted`] — see
    /// [`Self::on_submitted`].
    on_submitted: Option<SubmitCallback>,
    /// Forwarded to [`EditableText::anchor`].
    anchors: AnchoredPlaces,
    site: CreationSite,
}

// Hand-written rather than derived: `on_submitted`'s `Rc<dyn Fn(&str)>` has
// no `Debug` impl. Mirrors `EditableText`'s own manual impl, which exists
// for the identical reason.
impl std::fmt::Debug for RawTextField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawTextField")
            .field("controller", &self.controller)
            .field("external_focus_node", &self.external_focus_node)
            .field("caret_height", &self.caret_height)
            .field("caret_color", &self.caret_color)
            .field("content_padding", &self.content_padding)
            .field("obscure_text", &self.obscure_text)
            .field("text_align", &self.text_align)
            .field("read_only", &self.read_only)
            .field("lines", &self.lines)
            .field("text_input", &self.text_input)
            .field("enabled", &self.enabled)
            .field("autofocus", &self.autofocus)
            .field("invalid", &self.invalid)
            .field("semantic_hint", &self.semantic_hint)
            .field("identifier", &self.identifier)
            .field("on_changed", &self.on_changed.is_some())
            .field("on_submitted", &self.on_submitted.is_some())
            .field("anchors", &self.anchors)
            .finish_non_exhaustive()
    }
}

impl RawTextField {
    /// Create a `RawTextField` driven by `controller`.
    #[must_use]
    #[track_caller]
    pub fn new(controller: TextEditingController) -> Self {
        Self {
            controller,
            external_focus_node: None,
            caret_height: None,
            caret_color: Color::BLACK,
            content_padding: EdgeInsets::symmetric(8.0, 12.0),
            obscure_text: false,
            text_align: TextAlign::Start,
            read_only: false,
            lines: FieldLines::ONE,
            text_input: TextInputOptions::TEXT,
            enabled: true,
            autofocus: false,
            invalid: false,
            semantic_hint: None,
            identifier: None,
            on_changed: None,
            on_submitted: None,
            anchors: AnchoredPlaces::default(),
            site: CreationSite::here(),
        }
    }

    /// Whether the field's value failed validation (default `false`), which
    /// a screen reader announces with the field. Forwards to
    /// [`EditableText::invalid`].
    #[must_use]
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// What a screen reader says after the field's name and value: how to fill it in, or what is
    /// wrong with it. Forwards to [`EditableText::semantic_hint`].
    #[must_use]
    pub fn semantic_hint(mut self, hint: impl Into<String>) -> Self {
        self.semantic_hint = Some(hint.into());
        self
    }

    /// Names the field's node for tests and automation (ADR-0240). Forwards
    /// to [`EditableText::identifier`], whose doc says where the identifier
    /// goes when a `Semantics` above names the field.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<std::sync::Arc<str>>) -> Self {
        self.identifier = Some(identifier.into());
        self
    }

    /// Marks `place` of the field's text as where `anchor` is. Forwards to
    /// [`EditableText::anchor`], whose doc says what its offsets count.
    #[must_use]
    pub fn anchor(mut self, anchor: &TextAnchor, place: AnchoredText) -> Self {
        self.anchors.add(anchor, place);
        self
    }

    /// Use a caller-owned focus node instead of the field state's internal
    /// node.
    ///
    /// # Panics
    ///
    /// When the widget mounts, or a rebuild hands it the node, if the node is
    /// already hosted by another widget: a node is hosted by one widget at a
    /// time.
    #[must_use]
    pub fn focus_node(mut self, focus_node: Rc<FocusNode>) -> Self {
        self.external_focus_node = Some(focus_node);
        self
    }

    /// Override the caret bar height in logical pixels; otherwise it follows
    /// the laid-out text line, including inherited text scaling.
    #[must_use]
    pub fn caret_height(mut self, height: f64) -> Self {
        self.caret_height = Some(height);
        self
    }

    /// Override the caret color (default black).
    #[must_use]
    pub fn caret_color(mut self, color: Color) -> Self {
        self.caret_color = color;
        self
    }

    /// Show every character as a bullet — a password field (default
    /// `false`). Forwards to [`EditableText::obscure_text`], where the
    /// substitution happens before the render object sees the text, so it
    /// covers diagnostics as well as pixels.
    #[must_use]
    pub fn obscure_text(mut self, obscure: bool) -> Self {
        self.obscure_text = obscure;
        self
    }

    /// Align each line within the field (default [`TextAlign::Start`]).
    /// Forwards to [`EditableText::text_align`].
    #[must_use]
    pub fn text_align(mut self, align: TextAlign) -> Self {
        self.text_align = align;
        self
    }

    /// Let the text be focused, selected and copied but not changed (default
    /// `false`). Forwards to [`EditableText::read_only`].
    #[must_use]
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// How many lines the field shows (default [`FieldLines::ONE`]). Forwards
    /// to [`EditableText::lines`], whose doc says what Enter and the arrow keys
    /// do in a field of many lines.
    #[must_use]
    pub fn lines(mut self, lines: FieldLines) -> Self {
        self.lines = lines;
        self
    }

    /// What the field asks of the input method and the on-screen keyboard
    /// (default [`TextInputOptions::TEXT`]). Forwards
    /// to [`EditableText::text_input`].
    #[must_use]
    pub fn text_input(mut self, text_input: TextInputOptions) -> Self {
        self.text_input = text_input;
        self
    }

    /// Whether the field accepts focus and input (default `true`). Forwards
    /// to [`EditableText::enabled`].
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Take the focus when the field mounts; forwards to
    /// [`EditableText::autofocus`], whose doc says when it lands.
    #[must_use]
    pub fn autofocus(mut self, autofocus: bool) -> Self {
        self.autofocus = autofocus;
        self
    }

    /// Call `callback` with the dispatch's `&mut EventContext<'_>` and the new
    /// text after each user edit. Forwards to [`EditableText::on_changed`].
    #[must_use]
    #[track_caller]
    pub fn on_changed<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &str) -> R + 'static,
        R: EventOutcome,
    {
        self.on_changed = Some(ref_callback(callback));
        self
    }

    /// Override the content padding (default 8 vertical × 12 horizontal).
    #[must_use]
    pub fn content_padding(mut self, padding: EdgeInsets) -> Self {
        self.content_padding = padding;
        self
    }

    /// Call `callback` with the field's current text when Enter is pressed
    /// while it has focus. Forwards to [`EditableText::on_submitted`] — see
    /// that method's doc for exactly when it fires. Added for symmetry with
    /// `flui_material::TextField::on_submitted`, which forwards the same
    /// way. The callback receives the dispatch's `&mut EventContext<'_>` first.
    #[must_use]
    #[track_caller]
    pub fn on_submitted<F, R>(mut self, callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>, &str) -> R + 'static,
        R: EventOutcome,
    {
        self.on_submitted = Some(ref_callback(callback));
        self
    }
}

impl View for RawTextField {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

impl StatefulView for RawTextField {
    type State = RawTextFieldState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        RawTextFieldState {
            focus_node: self
                .external_focus_node
                .as_ref()
                .map_or_else(|| FocusNode::with_debug_label("RawTextField"), Rc::clone),
            using_external_node: self.external_focus_node.is_some(),
        }
    }
}

/// Persistent focus ownership for a plain [`RawTextField`].
pub struct RawTextFieldState {
    focus_node: Rc<FocusNode>,
    using_external_node: bool,
}

impl std::fmt::Debug for RawTextFieldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RawTextFieldState")
            .field("focus_node", &self.focus_node.id())
            .field("using_external_node", &self.using_external_node)
            .finish()
    }
}

impl ViewState<RawTextField> for RawTextFieldState {
    fn build(&self, view: &RawTextField, _ctx: &dyn BuildContext) -> impl IntoView {
        let mut editable = EditableText::new(view.controller.clone(), Rc::clone(&self.focus_node))
            .caret_color(view.caret_color)
            .obscure_text(view.obscure_text)
            .text_align(view.text_align)
            .read_only(view.read_only)
            .lines(view.lines)
            .text_input(view.text_input)
            .enabled(view.enabled)
            .autofocus(view.autofocus)
            .invalid(view.invalid)
            .identifier_if(view.identifier.as_ref())
            .anchored(view.anchors.clone());
        if let Some(hint) = &view.semantic_hint {
            editable = editable.semantic_hint(hint.as_str());
        }
        if let Some(height) = view.caret_height {
            editable = editable.caret_height(height);
        }
        if let Some(on_submitted) = view.on_submitted.clone() {
            editable = editable.on_submitted(move |ctx, text| on_submitted(ctx, text));
        }
        if let Some(on_changed) = view.on_changed.clone() {
            editable = editable.on_changed(move |ctx, text| on_changed(ctx, text));
        }

        let padded = Padding::new(view.content_padding).child(editable);
        let decorated = DecoratedBox::new(field_border_decoration()).child(padded);

        // The press focuses the field, as the press on its text does. A tap
        // would not: the field's double-tap holds a tap for the double-tap
        // time, and a focus it requested then would take the focus back from
        // wherever the keyboard moved it meanwhile.
        let focus_node = Rc::clone(&self.focus_node);
        Listener::new()
            .on_pointer_down(move |_ctx, _dispatch| {
                let _ = focus_node.request_focus_with(FocusCause::Press);
            })
            .child(decorated)
    }

    fn did_update_view(&mut self, old_view: &RawTextField, new_view: &RawTextField) {
        let external_changed = match (
            old_view.external_focus_node.as_ref(),
            new_view.external_focus_node.as_ref(),
        ) {
            (Some(old), Some(new)) => !Rc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        if !external_changed {
            return;
        }

        self.focus_node = new_view
            .external_focus_node
            .as_ref()
            .map_or_else(|| FocusNode::with_debug_label("RawTextField"), Rc::clone);
        self.using_external_node = new_view.external_focus_node.is_some();
    }
}

// ============================================================================
// Helpers
// ============================================================================

/// Simple 1-px dark-gray border over a white background for the field.
fn field_border_decoration() -> BoxDecoration {
    BoxDecoration::new()
        .set_color(Some(Color::WHITE))
        .set_border(Some(Border::all(BorderSide::new(
            Color::rgb(180, 180, 180),
            1.0,
            BorderStyle::Solid,
        ))))
}

// The mounted `RawTextField` tests live in
// `crates/flui-widgets/tests/text_field_widget.rs`.
