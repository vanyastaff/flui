//! [`TextField`]: the Material text field, an
//! [`EditableText`] wrapped directly in an [`InputDecorator`], with live
//! focus/enabled/error plumbing and a press target spanning the whole
//! decorated area.
//!
//! The field composes a raw [`EditableText`] and [`InputDecorator`] inline,
//! with no
//! [`flui_sdk::widgets::RawTextField`]
//! in the middle — that type is this crate's theme-free sibling for a tree
//! with no `Theme` ancestor, named `RawTextField` (not `TextField`)
//! specifically so this Material type gets to be the one thing named
//! `TextField` throughout the facade; see that type's own module doc for
//! the naming rationale.
//!
//! # Live plumbing — what's wired and how
//!
//! - **Focus**: the state owns its effective [`FocusNode`] (or retains the
//!   caller-provided node), passes that exact node to [`EditableText`], and
//!   listens to the node directly. This matches Flutter's
//!   `_effectiveFocusNode.addListener(_handleFocusChanged)`
//!   (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1282`) without ambient manager lookup, controller
//!   metadata, or an ID registry. The listener schedules a rebuild through a
//!   [`RebuildHandle`] made in `create_state`,
//!   never from inside `build` (ADR-0018).
//! - **Hover**: Flutter owns `_isHovering` at the `TextField` level via
//!   its own outer `MouseRegion` and threads it into
//!   `InputDecorator.isHovering` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1462-1470`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1772`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1797-1800`).
//!   This crate does **not** duplicate that — `InputDecorator` already
//!   self-tracks hover through its own internal `MouseRegion` wrapping the
//!   entire decorated area (see [`InputDecorator`]'s docs), and
//!   that `MouseRegion` sits *inside* the tree this `TextField` composes.
//!   Adding a second, outer `MouseRegion` here would double-track the same
//!   pointer with two independent state machines for no behavioral gain —
//!   named divergence: `TextField` delegates hover entirely to the
//!   decorator it wraps.
//! - **Error**: [`InputDecoration::error_text`] presence — already the
//!   decorator's own state input — drives both the error row/underline (in
//!   `InputDecorator`) and this widget's caret color (see below). There is
//!   no separate "has error" flag on `TextField` itself, matching
//!   Flutter's `_hasError` being derived from the decoration, not a widget
//!   field of its own (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1193-1196`, narrowed here:
//!   Flutter's `maxLength`-driven intrinsic error has no FLUI counterpart —
//!   `maxLength` is not ported).
//! - **Enabled**: resolved exactly like Flutter's `_isEnabled`
//!   (`widget.enabled ?? widget.decoration?.enabled ?? true`,
//!   `flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1182`), narrowed to two links —
//!   [`TextField::enabled`] is `Option<bool>`; `Some` wins outright,
//!   `None` falls through to [`InputDecoration::enabled`] (which already
//!   defaults `true`, covering Flutter's trailing `?? true`). The
//!   resolved value is written into the effective decoration before it
//!   reaches [`InputDecorator`] (mirroring `_getEffectiveDecoration()`'s
//!   `.copyWith(enabled: _isEnabled)`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1207-1212`) and
//!   passed straight to [`EditableText::enabled`] — both sinks always agree
//!   because both are computed from the one resolved value, never read
//!   from two different fields independently.
//!
//! # Controller identity — a swap retargets BOTH halves, or neither
//!
//! `MaterialTextFieldState` (this widget) and `EditableTextState` (the
//! interior) each hold their own view of the controller, and a parent that
//! swaps in a different [`TextEditingController`] on an already-mounted
//! `TextField` retargets both in the same `did_update_view` pass.
//!
//! Both, deliberately: retargeting one alone split-brains the composite —
//! this widget's `is_empty` tracking the new controller while `EditableText`
//! keeps typing into the old one — which is worse than ignoring the swap.
//! That is why it WAS ignored at both layers, and why the fix had to land at
//! both. The interior retargets everything that reaches a controller by
//! writing one shared cell (`EditableTextState::controller`); this layer only
//! tracks `is_empty` for the decoration's floating label, so its half is the
//! listener plus its own clone. Mirrors Flutter's `didUpdateWidget`
//! (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1302-1310`).

use std::rc::Rc;

use flui_sdk::foundation::{CreationSite, Listenable, Subscription};
use flui_sdk::interaction::{FocusCause, FocusNode};
use flui_sdk::platform::text_store::TextInputOptions;
use flui_sdk::view::RebuildHandle;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    AnchoredText, EditableText, FieldLines, Listener, SubmitCallback, TextAnchor,
    TextEditingController,
};

use crate::input_decorator::{InputDecoration, InputDecorator};
use crate::theme::Theme;
use flui_sdk::view::handler::ref_callback;

// ============================================================================
// TextField
// ============================================================================

/// The Material text field: [`EditableText`] decorated by
/// [`InputDecorator`], with live focus/enabled/error plumbing. See the
/// module docs for exactly what's wired and what's deferred.
///
/// # Caret color and text style
///
/// Caret color: `colors.error` when [`InputDecoration::error_text`] is set,
/// `colors.primary` otherwise (an error always wins over any caret color
/// override). No `cursorColor`/`cursorErrorColor` override slot yet — named
/// deferral.
///
/// Text style: `theme.text_theme.body_large`, the M3 input style, in
/// `onSurface` at 38 % while the field is disabled. There is no
/// `TextField.style` override yet.
///
/// # Press-to-focus over the whole decorated area
///
/// A [`Listener`] wraps the composed [`InputDecorator`] (not just the
/// inner [`EditableText`]), so a press anywhere in the
/// *entire* decorated box (fill, underline, label/hint rows) focuses the
/// field, not just one on the text-content rect. It focuses on the press, as
/// the text does, never on a tap: the field's double-tap holds a tap for the
/// double-tap time, and focus requested then would take the focus back from
/// wherever the keyboard moved it meanwhile. `Listener`'s default
/// [`flui_sdk::rendering::HitTestBehavior::DeferToChild`] is sufficient here
/// because `InputDecorator`'s own inner `MouseRegion` defaults to
/// [`flui_sdk::rendering::HitTestBehavior::Opaque`] and spans the full decorated
/// rect, so every point within it already resolves a hit for the outer
/// listener to defer to. The helper/error line below the container is
/// outside that rect and ignores pointers, so a press there focuses nothing.
///
/// # Deferred
///
/// What [`EditableText`] does not support, this field does not either (see its
/// docs). Additionally, narrowed at this layer:
/// - **Per-field selection colors** — every field highlights with the
///   `Theme`'s `selection`, which reaches it as the inherited
///   `DefaultSelectionStyle`; `TextField` exposes no override of its own.
/// - **`cursorColor`/style overrides** — see the caret-color/text-style
///   sections above.
/// - **Label/hint/helper/error as `Widget`** — `InputDecoration` is
///   `String`-only (see [`InputDecorator`]'s docs).
#[derive(Clone)]
pub struct TextField {
    controller: TextEditingController,
    external_focus_node: Option<Rc<FocusNode>>,
    decoration: InputDecoration,
    enabled: Option<bool>,
    /// Forwarded to [`EditableText::autofocus`].
    autofocus: bool,
    /// Forwarded to [`EditableText::obscure_text`] — a password field.
    obscure_text: bool,
    /// Forwarded to [`EditableText::lines`].
    lines: FieldLines,
    /// Forwarded to [`EditableText::text_input`].
    text_input: TextInputOptions,
    /// Forwarded to [`EditableText::required`] — see [`Self::required`].
    required: bool,
    /// Forwarded to [`EditableText::identifier`] — see [`Self::identifier`].
    identifier: Option<std::sync::Arc<str>>,
    /// Forwarded to [`EditableText::on_submitted`] — see
    /// [`Self::on_submitted`].
    on_submitted: Option<SubmitCallback>,
    /// Forwarded to [`EditableText::on_changed`] — see [`Self::on_changed`].
    on_changed: Option<TextChanged>,
    /// Forwarded to [`EditableText::anchor`].
    anchors: Vec<(TextAnchor, AnchoredText)>,
    site: CreationSite,
}

/// Callback for [`TextField::on_changed`], with the dispatch's [`EventContext`].
type TextChanged = Rc<dyn Fn(&mut EventContext<'_>, &str)>;

// Hand-written rather than derived: `on_submitted`'s `Rc<dyn Fn(&str)>` has
// no `Debug` impl. Mirrors `flui_sdk::widgets::EditableText`'s own manual impl,
// which exists for the identical reason.
impl std::fmt::Debug for TextField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextField")
            .field("controller", &self.controller)
            .field("external_focus_node", &self.external_focus_node)
            .field("decoration", &self.decoration)
            .field("enabled", &self.enabled)
            .field("autofocus", &self.autofocus)
            .field("obscure_text", &self.obscure_text)
            .field("lines", &self.lines)
            .field("text_input", &self.text_input)
            .field("required", &self.required)
            .field("identifier", &self.identifier)
            .field("on_submitted", &self.on_submitted.is_some())
            .field("on_changed", &self.on_changed.is_some())
            .field("anchors", &self.anchors)
            .finish_non_exhaustive()
    }
}

impl TextField {
    /// Show every character as a bullet — a password field (default
    /// `false`). Not only pixels: the substitution is upstream of the render
    /// object, so its diagnostics carry the mask too.
    ///
    /// Forwards to [`EditableText::obscure_text`], where the substitution
    /// happens at the point the controller's text becomes the render view's,
    /// so the real characters never reach the render object or anything below
    /// it.
    ///
    /// An obscured field shows one line, whatever [`lines`](Self::lines) asks.
    /// There is no `obscuringCharacter` override: the one on `EditableText` is
    /// a layer down until a caller needs it here.
    #[must_use]
    pub fn obscure_text(mut self, obscure: bool) -> Self {
        self.obscure_text = obscure;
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
    /// (default [`TextInputOptions::TEXT`]): the layout its purpose names, the
    /// Enter key's label, capitalization, correction and autofill. Forwards
    /// to [`EditableText::text_input`].
    #[must_use]
    pub fn text_input(mut self, text_input: TextInputOptions) -> Self {
        self.text_input = text_input;
        self
    }

    /// Mark the field as one the form needs filled in, which a screen reader
    /// announces with it. Whether an empty required field is an error is the
    /// form's validator's decision, shown through the decoration's error.
    #[must_use]
    pub fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Names the field's node for tests and automation (ADR-0240): exported
    /// as UI Automation's `AutomationId`, never announced. Under a
    /// `Semantics` that annotates the field the identifier goes on that
    /// `Semantics`, as `EditableText::identifier` says.
    #[must_use]
    pub fn identifier(mut self, identifier: impl Into<std::sync::Arc<str>>) -> Self {
        self.identifier = Some(identifier.into());
        self
    }

    /// Mark `place` of the field's text as where `anchor` is, for a `TextFollower` to stand by and a
    /// `TextAnchorObserver` to report. Forwards to [`EditableText::anchor`], whose doc says what
    /// its offsets count.
    #[must_use]
    pub fn anchor(mut self, anchor: &TextAnchor, place: AnchoredText) -> Self {
        self.anchors.push((anchor.clone(), place));
        self
    }

    /// Create a `TextField` driven by `controller`, with no decoration
    /// (label/hint/helper/error all unset — see [`InputDecoration::default`])
    /// and no `enabled` override (falls through to
    /// [`InputDecoration::enabled`]'s own `true` default — see
    /// [`Self::enabled`]).
    #[must_use]
    #[track_caller]
    pub fn new(controller: TextEditingController) -> Self {
        Self {
            controller,
            external_focus_node: None,
            decoration: InputDecoration::default(),
            enabled: None,
            autofocus: false,
            obscure_text: false,
            lines: FieldLines::ONE,
            text_input: TextInputOptions::TEXT,
            required: false,
            identifier: None,
            on_submitted: None,
            on_changed: None,
            anchors: Vec::new(),
            site: CreationSite::here(),
        }
    }

    /// Use a caller-owned focus node instead of the node owned by this
    /// field's state.
    #[must_use]
    pub fn focus_node(mut self, focus_node: Rc<FocusNode>) -> Self {
        self.external_focus_node = Some(focus_node);
        self
    }

    /// Set the field's decoration — label, hint, helper/error text, and
    /// fill. `decoration.enabled` is respected as-is unless [`Self::enabled`]
    /// is *also* called — see [`TextField`]'s "Enabled" section for the
    /// resolution order.
    #[must_use]
    pub fn decoration(mut self, decoration: InputDecoration) -> Self {
        self.decoration = decoration;
        self
    }

    /// Override whether the field accepts focus and input, beating whatever
    /// [`InputDecoration::enabled`] the decoration carries — see the module
    /// docs' "Enabled" section for the full resolution chain. Absent this
    /// call, [`InputDecoration::enabled`] decides.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = Some(enabled);
        self
    }

    /// Take the focus when the field mounts; forwards to
    /// [`EditableText::autofocus`], whose doc says when it lands.
    #[must_use]
    pub fn autofocus(mut self, autofocus: bool) -> Self {
        self.autofocus = autofocus;
        self
    }

    /// Call `callback` with the field's current text when Enter is pressed
    /// while it has focus. Forwards to [`EditableText::on_submitted`] — see
    /// that method's doc for exactly when it fires and why it is Enter
    /// rather than an IME action-button commit. The callback receives the
    /// dispatch's `&mut EventContext<'_>` first (ADR-0086).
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

    /// Call `callback` with the dispatch's `&mut EventContext<'_>` and the new
    /// text after each user edit. Forwards
    /// to [`EditableText::on_changed`]; a caller's own controller edits do
    /// not call it.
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
}

// ============================================================================
// MaterialTextFieldState
// ============================================================================

impl View for TextField {
    fn create_element(self: std::rc::Rc<Self>) -> flui_sdk::view::element::ElementKind {
        flui_sdk::view::element::ElementKind::stateful(self)
    }

    fn creation_site(&self) -> CreationSite {
        self.site
    }
}

/// Persistent state behind [`TextField`] — owns the effective focus node and
/// the live controller/focus listeners described in [`TextField`]'s docs.
pub struct MaterialTextFieldState {
    // The subscriptions are declared first so that they detach before the
    // controller and the node they listen to drop with the state.
    /// Rebuilds when `controller.is_empty()` transitions; re-made on the controller
    /// `did_update_view` swaps in.
    controller_listener: Subscription,
    /// Rebuilds on every focus change of `focus_node`; re-made on the node
    /// `did_update_view` swaps in.
    focus_subscription: Subscription,
    controller: TextEditingController,
    last_is_empty: Rc<std::cell::Cell<bool>>,
    focus_node: Rc<FocusNode>,
    rebuild: RebuildHandle,
}

impl std::fmt::Debug for MaterialTextFieldState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MaterialTextFieldState")
            .field("controller", &self.controller)
            .field("focus_node", &self.focus_node.id())
            .finish_non_exhaustive()
    }
}

impl StatefulView for TextField {
    type State = MaterialTextFieldState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        // ADR-0018: the rebuild handle is fired from the listeners, never
        // from `build`.
        let rebuild = ctx.rebuild_handle();
        let controller = self.controller.clone();
        // The effective node is the single source of focus truth for the
        // decorated field and its EditableText child.
        let focus_node = self.external_focus_node.as_ref().map_or_else(
            || FocusNode::with_debug_label("MaterialTextField"),
            Rc::clone,
        );
        let last_is_empty = Rc::new(std::cell::Cell::new(controller.is_empty()));
        MaterialTextFieldState {
            controller_listener: listen_for_edits(&controller, &last_is_empty, &rebuild),
            focus_subscription: subscribe_focus(&focus_node, &rebuild),
            controller,
            last_is_empty,
            focus_node,
            rebuild,
        }
    }
}

/// Rebuild only when `controller.is_empty()` transitions: `InputDecorator`'s
/// floating label depends solely on emptiness, while `EditableText` observes
/// text and selection changes independently.
fn listen_for_edits(
    controller: &TextEditingController,
    last_is_empty: &Rc<std::cell::Cell<bool>>,
    rebuild: &RebuildHandle,
) -> Subscription {
    let controller_handle = controller.clone();
    let last_is_empty = Rc::clone(last_is_empty);
    let rebuild = rebuild.clone();
    controller.listen(std::rc::Rc::new(move || {
        let now_empty = controller_handle.is_empty();
        if last_is_empty.replace(now_empty) != now_empty {
            rebuild.schedule(flui_sdk::view::RebuildReason::StateChange);
        }
    }))
}

/// Rebuild on every focus change of `node`.
fn subscribe_focus(node: &Rc<FocusNode>, rebuild: &RebuildHandle) -> Subscription {
    let rebuild = rebuild.clone();
    node.subscribe(move || {
        rebuild.schedule(flui_sdk::view::RebuildReason::StateChange);
    })
}

impl ViewState<TextField> for MaterialTextFieldState {
    fn did_update_view(&mut self, old_view: &TextField, new_view: &TextField) {
        // The controller half, mirroring `EditableTextState`'s: drop the
        // listener from the old, adopt the replacement, add it to the new.
        // This layer only tracks `is_empty` for the decoration's floating
        // label, so retargeting is the listener plus the pinned clone —
        // the interior does the rest, and does it through a shared cell.
        if !self.controller.is_same_controller(&new_view.controller) {
            // The subscription withdraws through its own channel.
            std::mem::replace(&mut self.controller_listener, Subscription::inert()).detach();
            self.controller = new_view.controller.clone();
            self.last_is_empty.set(self.controller.is_empty());
            self.controller_listener =
                listen_for_edits(&self.controller, &self.last_is_empty, &self.rebuild);
            // `is_empty` feeds the decoration's floating label and is
            // recomputed in `build`; the replacement has not changed since
            // it was handed over, so nothing else would ask for that pass.
            self.rebuild
                .schedule(flui_sdk::view::RebuildReason::StateChange);
        }

        let focus_node_changed = match (
            old_view.external_focus_node.as_ref(),
            new_view.external_focus_node.as_ref(),
        ) {
            (Some(old), Some(new)) => !Rc::ptr_eq(old, new),
            (None, None) => false,
            (Some(_), None) | (None, Some(_)) => true,
        };
        if !focus_node_changed {
            return;
        }

        let replacement = new_view.external_focus_node.as_ref().map_or_else(
            || FocusNode::with_debug_label("MaterialTextField"),
            Rc::clone,
        );
        let replacement_subscription = subscribe_focus(&replacement, &self.rebuild);
        let previous_subscription =
            std::mem::replace(&mut self.focus_subscription, replacement_subscription);
        let previous_node = std::mem::replace(&mut self.focus_node, replacement);
        // Commit effective ownership before retiring the outgoing listener.
        drop(previous_subscription);
        drop(previous_node);
    }

    fn build(&self, view: &TextField, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = theme.color_scheme;

        let has_error = view.decoration.error_text.is_some();
        let caret_color = if has_error {
            colors.error
        } else {
            colors.primary
        };

        // `self.controller`, which `did_update_view` keeps pointed at the
        // current one. Reading `view.controller` directly here would be
        // correct too, now that both halves retarget — but it would take the
        // listener registration out of step with the value this reads, and
        // one place deciding "which controller is mine" is what keeps the
        // two halves from disagreeing (see [`TextField`]'s docs).
        let is_empty = self.controller.is_empty();
        self.last_is_empty.set(is_empty);
        let focused = self.focus_node.has_focus();

        // Flutter's null-coalescing chain (`widget.enabled ??
        // decoration?.enabled ?? true`, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/text_field.dart:1182`), narrowed to
        // two links since `InputDecoration::enabled` already defaults
        // `true`: an explicit `TextField::enabled` call wins outright;
        // absent that, the decoration's own `enabled` (set directly by the
        // caller, or its `true` default) is respected as-is.
        let effective_enabled = view.enabled.unwrap_or(view.decoration.enabled);
        let mut decoration = view.decoration.clone();
        decoration.enabled = effective_enabled;

        // The field's own node carries what the decoration shows around it: the
        // label names it, the hint is its placeholder and an error marks it
        // invalid. `InputDecorator` keeps the label and hint text out of the
        // tree so they are not announced twice.
        let mut editable = EditableText::new(self.controller.clone(), Rc::clone(&self.focus_node))
            .enabled(effective_enabled)
            .autofocus(view.autofocus)
            .caret_color(caret_color)
            .obscure_text(view.obscure_text)
            .lines(view.lines)
            .text_input(view.text_input)
            .invalid(has_error)
            .required(view.required);
        if let Some(identifier) = &view.identifier {
            editable = editable.identifier(std::sync::Arc::clone(identifier));
        }
        for (anchor, place) in &view.anchors {
            editable = editable.anchor(anchor, place.clone());
        }
        if let Some(label) = &view.decoration.label_text {
            editable = editable.semantic_label(label.clone());
        }
        if let Some(hint) = &view.decoration.hint_text {
            editable = editable.placeholder(hint.clone());
        }
        // The supporting line describes the field wherever the reader is: an
        // error replaces the helper text, as it does on screen.
        if let Some(line) = view
            .decoration
            .error_text
            .as_ref()
            .or(view.decoration.helper_text.as_ref())
        {
            editable = editable.semantic_hint(line.clone());
        }
        if let Some(mut text_style) = theme.text_theme.body_large.clone() {
            if !effective_enabled {
                text_style = text_style.with_color(colors.on_surface.with_opacity(0.38));
            }
            editable = editable.text_style(text_style);
        }
        if let Some(on_submitted) = view.on_submitted.clone() {
            editable = editable.on_submitted(move |ctx, text| on_submitted(ctx, text));
        }
        if let Some(on_changed) = view.on_changed.clone() {
            editable = editable.on_changed(move |ctx, text| on_changed(ctx, text));
        }

        let focus_node = Rc::clone(&self.focus_node);

        // The press focuses the field, as the press on its text does. A tap
        // would not: the field's double-tap holds a tap for the double-tap
        // time, and a focus it requested then would take the focus back from
        // wherever the keyboard moved it meanwhile.
        Listener::new()
            .on_pointer_down(move |_ctx, _dispatch| {
                let _ = focus_node.request_focus_with(FocusCause::Press);
            })
            .child(
                InputDecorator::new(decoration)
                    .focused(focused)
                    .child_names_itself()
                    .hint_wraps(!view.lines.is_one() && !view.obscure_text)
                    .is_empty(is_empty)
                    .child(editable),
            )
    }
}
