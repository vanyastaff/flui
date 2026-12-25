//! [`InputDecoration`] + [`InputDecorator`] — the M3 filled text field
//! decoration.
//!
//! **Scope**: M3 filled text field decoration — underline indicator, hint,
//! floating label (snap), helper/error line, hover fill blend, and the M3
//! state table — composed from existing widgets rather than a dedicated
//! decoration render object, and narrowed to the filled/underline variant.
//!
//! # State-table branch order
//!
//! Every M3 default table below follows Flutter's exact branch order:
//! disabled → error (→ focused → hovered → plain) → focused → hovered →
//! default. Flutter documents *why* focused precedes hovered for this
//! widget specifically (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:5939-5947`):
//! unlike most Material widgets, a focused **and** hovered field (common on
//! desktop, where users often click into a field) must show the focused
//! treatment, not the hovered one.

use flui_sdk::foundation::Subscription;
use flui_sdk::foundation::{CreationSite, Listenable};
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::geometry::Radius;
use flui_sdk::painting::styling::{
    Border, BorderRadius, BorderSide, BorderStyle, BoxDecoration, Color,
};
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::platform::Brightness;
use flui_sdk::rendering::objects::{CrossAxisAlignment, MainAxisSize};
use flui_sdk::semantics::LiveSetting;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Column, DecoratedBox, ExcludeSemantics, IgnorePointer, MouseRegion, Padding, Semantics, Text,
    WidgetState, WidgetStates, WidgetStatesController,
};

use crate::color_scheme::ColorScheme;
use crate::theme::Theme;
use crate::theme_data::InputDecorationThemeData;

// ============================================================================
// InputDecoration
// ============================================================================

/// Data describing a text field's decoration — labels, fill, and enabled
/// state. Carries no layout knobs: a future render-object decorator
/// consumes this struct unchanged.
///
/// Narrowed to the field list — see [`InputDecorator`]'s docs for the full
/// named-divergence list (no `Widget` slots, no `prefix`/`suffix`, no
/// `isDense`, no `border` override).
///
/// Every field is a plain public field; build one with a struct literal and
/// `..Default::default()`, the same convention as [`crate::ButtonStyle`].
#[derive(Clone, Debug, PartialEq)]
pub struct InputDecoration {
    /// The field's label — floats above the content when the field is
    /// focused or non-empty, otherwise sits inline in place of the hint.
    pub label_text: Option<String>,
    /// Placeholder text shown when the field is empty and the label isn't
    /// occupying the inline slot — see the crate's `should_show_hint` helper.
    pub hint_text: Option<String>,
    /// A helper line shown below the content, replaced by
    /// [`error_text`](Self::error_text) when both are set.
    pub helper_text: Option<String>,
    /// An error line shown below the content, replacing
    /// [`helper_text`](Self::helper_text) when both are set.
    pub error_text: Option<String>,
    /// Whether the container is filled (the M3 filled variant this
    /// crate implements). `false` renders a fully transparent
    /// container with no hover blend (the fill color is
    /// `Colors.transparent` when `filled != true`).
    pub filled: bool,
    /// Overrides the container's content padding. `None` falls through to
    /// the ambient [`InputDecorationThemeData::content_padding`], then the
    /// M3 default.
    pub content_padding: Option<EdgeInsets>,
    /// Whether the field accepts interaction. `true` by default. Disabled
    /// selects the disabled M3 colors and suppresses the hover blend.
    pub enabled: bool,
}

impl Default for InputDecoration {
    fn default() -> Self {
        Self {
            label_text: None,
            hint_text: None,
            helper_text: None,
            error_text: None,
            filled: false,
            content_padding: None,
            enabled: true,
        }
    }
}

// ============================================================================
// M3 defaults — `_InputDecoratorDefaultsM3` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:5930`)
// ============================================================================

/// M3 default `fillColor` — `_InputDecoratorDefaultsM3.fillColor`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:5958-5963`). No hovered branch: the container's
/// hover treatment is a separate alpha blend over this color, not a fill
/// state — see [`hover_blended_fill`] and [`InputDecorator`]'s docs on why this
/// deliberately does not fold hover into the table.
fn default_fill_color(colors: &ColorScheme, states: &WidgetStates) -> Color {
    if states.contains_state(WidgetState::Disabled) {
        colors.on_surface.with_opacity(0.04)
    } else {
        colors.surface_container_highest
    }
}

/// M3 default `activeIndicatorBorder` (the bottom underline) —
/// `_InputDecoratorDefaultsM3.activeIndicatorBorder`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:5966-5986`).
fn default_active_indicator(colors: &ColorScheme, states: &WidgetStates) -> BorderSide {
    if states.contains_state(WidgetState::Disabled) {
        BorderSide::new(
            colors.on_surface.with_opacity(0.38),
            1.0,
            BorderStyle::Solid,
        )
    } else if states.contains_state(WidgetState::Error) {
        if states.contains_state(WidgetState::Focused) {
            BorderSide::new(colors.error, 2.0, BorderStyle::Solid)
        } else if states.contains_state(WidgetState::Hovered) {
            BorderSide::new(colors.on_error_container, 1.0, BorderStyle::Solid)
        } else {
            BorderSide::new(colors.error, 1.0, BorderStyle::Solid)
        }
    } else if states.contains_state(WidgetState::Focused) {
        BorderSide::new(colors.primary, 2.0, BorderStyle::Solid)
    } else if states.contains_state(WidgetState::Hovered) {
        BorderSide::new(colors.on_surface, 1.0, BorderStyle::Solid)
    } else {
        BorderSide::new(colors.on_surface_variant, 1.0, BorderStyle::Solid)
    }
}

/// M3 default `hintStyle` — `_InputDecoratorDefaultsM3.hintStyle`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:5950-5955`). Only two branches (disabled/plain):
/// Flutter's hint style carries no base font — a bare
/// `TextStyle(color: ...)`, unlike [`default_label_style`]/
/// [`default_helper_style`] which start from a `TextTheme` role.
fn default_hint_style(colors: &ColorScheme, states: &WidgetStates) -> TextStyle {
    if states.contains_state(WidgetState::Disabled) {
        TextStyle::default().with_color(colors.on_surface.with_opacity(0.38))
    } else {
        TextStyle::default().with_color(colors.on_surface_variant)
    }
}

/// M3 default `labelStyle` — `_InputDecoratorDefaultsM3.labelStyle`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:6037-6058`). `floatingLabelStyle`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:6061-6082`) is byte-identical to this table in Flutter, so this
/// one slot serves both the floating and inline positions — see the
/// module doc's `String`-only-slots note and [`InputDecorationThemeData::label_style`].
/// `base` is the ambient `TextTheme.bodyLarge` role.
fn default_label_style(colors: &ColorScheme, base: TextStyle, states: &WidgetStates) -> TextStyle {
    if states.contains_state(WidgetState::Disabled) {
        base.with_color(colors.on_surface.with_opacity(0.38))
    } else if states.contains_state(WidgetState::Error) {
        if states.contains_state(WidgetState::Focused) {
            base.with_color(colors.error)
        } else if states.contains_state(WidgetState::Hovered) {
            base.with_color(colors.on_error_container)
        } else {
            base.with_color(colors.error)
        }
    } else if states.contains_state(WidgetState::Focused) {
        base.with_color(colors.primary)
    } else {
        // Hovered and Flutter's unconditional fallback both resolve
        // to `onSurfaceVariant` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:6054-6057`).
        base.with_color(colors.on_surface_variant)
    }
}

/// M3 default `helperStyle` — `_InputDecoratorDefaultsM3.helperStyle`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:6085-6091`). `base` is the ambient
/// `TextTheme.bodySmall` role.
fn default_helper_style(colors: &ColorScheme, base: TextStyle, states: &WidgetStates) -> TextStyle {
    if states.contains_state(WidgetState::Disabled) {
        base.with_color(colors.on_surface.with_opacity(0.38))
    } else {
        base.with_color(colors.on_surface_variant)
    }
}

/// M3 default `errorStyle` — `_InputDecoratorDefaultsM3.errorStyle`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:6094-6097`). Unconditionally `error`-colored —
/// Flutter applies no other branch (not even `disabled`: an error line only
/// ever appears on an enabled, invalid field). `base` is the ambient
/// `TextTheme.bodySmall` role.
fn default_error_style(colors: &ColorScheme, base: TextStyle) -> TextStyle {
    base.with_color(colors.error)
}

/// M3 default content padding for the filled, non-outline, non-dense case —
/// `EdgeInsets.fromLTRB(12, 8, 12, 8)` (`InputDecoration.contentPadding`'s
/// computed default, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:2591-2596`).
fn default_content_padding() -> EdgeInsets {
    EdgeInsets::new(8.0, 12.0, 8.0, 12.0)
}

/// The gap between the indicator and the supporting line — the M3 text-field
/// spec's 4dp supporting-text top padding (Flutter's M3 `subtextGap`).
const SUPPORTING_LINE_GAP: f64 = 4.0;

/// Padding around the supporting line below the container: the
/// [`SUPPORTING_LINE_GAP`] above it, and the container's resolved content
/// padding at the sides, so the line starts where the content does — for any
/// `content_padding`, not only the default.
fn supporting_line_padding(content_padding: EdgeInsets) -> EdgeInsets {
    EdgeInsets::new(
        SUPPORTING_LINE_GAP,
        content_padding.right,
        0.0,
        content_padding.left,
    )
}

/// `ThemeData.hoverColor`'s default (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/theme_data.dart:468`):
/// `isDark ? Colors.white.withOpacity(0.04) : Colors.black.withOpacity(0.04)`
/// — a fixed brightness-keyed constant, **not** a `ColorScheme` role (the
/// M3 button family's own hover overlay, `onSurface@8%`, is a different,
/// unrelated constant — see `crate::elevated_button`'s
/// `pressed_hovered_overlay`). `_getHoverColor`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:2137-2142`) falls back to this exact field when
/// `InputDecoration.hoverColor` isn't set, which this crate has no override slot
/// for yet.
fn default_hover_color(brightness: Brightness) -> Color {
    match brightness {
        Brightness::Dark => Color::WHITE.with_opacity(0.04),
        Brightness::Light => Color::BLACK.with_opacity(0.04),
    }
}

/// The container fill after the hover blend — `_InputBorderPainter.blendedColor`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:137`): `Color.alphaBlend(hoverColor,
/// fillColor)` while hovering, `fillColor` unchanged otherwise (Flutter
/// animates between `hoverColor.withAlpha(0)` and `hoverColor`; this crate snaps
/// between the two ends, no interpolation). Guarded exactly like
/// `_getHoverColor` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:2137-2142`): only `filled &&
/// enabled` fields blend at all.
fn hover_blended_fill(
    fill: Color,
    brightness: Brightness,
    filled: bool,
    enabled: bool,
    is_hovering: bool,
) -> Color {
    if filled && enabled && is_hovering {
        default_hover_color(brightness).blend_over(fill)
    } else {
        fill
    }
}

// ============================================================================
// Floating label / hint visibility — pure, directly-tested formulas
// ============================================================================

/// Whether the label should float above the content row rather than sit
/// inline in place of the hint.
///
/// The label floats when `!isEmpty || (isFocused && decoration.enabled)`. The `enabled`
/// guard is load-bearing: a disabled, empty, "focused" field (focus a field
/// then disable it) must NOT float — see the module's disabled-row test.
#[must_use]
fn label_should_float(is_empty: bool, focused: bool, enabled: bool) -> bool {
    !is_empty || (focused && enabled)
}

/// Whether the hint text should be visible.
///
/// The hint shows when `isEmpty && !has_inline_label`, where
/// `has_inline_label` is `!label_should_float && hasLabel` — i.e. the label is
/// "inline" (occupying the hint's slot) exactly when it is NOT floating and
/// a label is set.
#[must_use]
fn should_show_hint(is_empty: bool, has_label: bool, float: bool) -> bool {
    is_empty && (!has_label || float)
}

/// The helper-or-error line to render: error replaces helper when both are
/// set (the line shows one or the other, never both). Returns the
/// text and whether it is the error line (vs. the helper line), so the
/// caller can pick [`default_error_style`] vs [`default_helper_style`].
#[must_use]
fn helper_or_error_line(decoration: &InputDecoration) -> Option<(&str, bool)> {
    if let Some(error) = decoration.error_text.as_deref() {
        Some((error, true))
    } else {
        decoration
            .helper_text
            .as_deref()
            .map(|helper| (helper, false))
    }
}

// ============================================================================
// InputDecorator
// ============================================================================

/// Composes [`InputDecoration`] data and a `child` (the field's content —
/// e.g. an `EditableText`, in a future `TextField`) into the M3 filled/
/// underline decoration: fill, underline, floating label, hint, and
/// helper/error line.
///
/// # Semantics
///
/// The label and hint publish no nodes: the decorated field announces them as
/// its name and placeholder (`TextField` passes them to its `EditableText`). A
/// custom `child` names itself. The error line is a polite live region, read
/// when it appears; helper text is plain text.
///
/// # State inputs
///
/// [`focused`](Self::focused) and [`is_empty`](Self::is_empty) are explicit
/// widget inputs. `enabled`/`error` come
/// from [`InputDecoration`] itself. `hovered` is the one state this widget
/// tracks internally, via its own [`MouseRegion`] (the seam is
/// `flui_sdk::widgets::MouseRegion`, not `InkWell`'s press/ripple machinery) —
/// a future `TextField` wires `focused`/`is_empty` from its own `FocusNode`/
/// `TextEditingController`; a standalone consumer passes them explicitly.
///
/// # Supporting line
///
/// The decorator is a column of two parts. The **container** — fill, label,
/// hint and content, wrapped in the hover `MouseRegion` — is the box whose
/// bottom border is the active indicator. The **supporting line** (the error
/// text, or the helper text when there is no error) sits below it, outside
/// the container, as the M3 text-field spec places supporting text: 4dp
/// below the indicator, inset at the sides by the container's content
/// padding so it starts where the content starts. The container keeps its
/// content height; it is not stretched to fill a tight parent.
///
/// The supporting line is not a hit-test target: the field's tap and hover
/// area is the container alone, so a tap on the error text does not focus
/// the field (`TextField`'s tap detector defers to this subtree).
/// Intrinsic sizes add the line's height below the container, and the
/// baseline is the container's.
///
/// # Named divergences / deferrals
///
/// - **Baseline slot layout** — Flutter's `_RenderDecoration` positions
///   the hint, label, and input text at a shared baseline, overlaid at the
///   same rect. This crate composes plain [`flui_sdk::widgets::Column`] rows
///   instead: at most one of the label/hint rows renders per build (see
///   `should_show_hint`), and the input content is its own row below them
///   — not overlaid at the input's rect.
/// - **Exact float metrics + the 167ms/0.75-scale label animation** —
///   Flutter animates the label's position/size over `_kTransitionDuration`
///   (167ms) between 1.0 and `_kFinalLabelScale` (0.75,
///   `flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:42`). This crate snaps: the floating label is scaled by
///   0.75 instantly, no interpolation, no exact pixel position.
/// - **`isDense`** — no compact content-padding tier.
/// - **`OutlineInputBorder` + label gap** — a real `input_border.dart` port
///   later; never faked here.
/// - **`prefix`/`suffix`/counter** — no icon or character-count slots.
/// - **Error shake** — Flutter's `_shakingLabelController`; not ported.
/// - **`String`-only label/hint/helper/error slots** — Flutter's
///   `InputDecoration` additionally accepts a `Widget` for each
///   (`label`/`hint`/`helper`/`error`); this crate ships `String` only, additively
///   extensible (a `Widget` variant can be added to each field later without
///   breaking the `String` construction path).
#[derive(Clone, Debug, StatefulView)]
pub struct InputDecorator {
    decoration: InputDecoration,
    focused: bool,
    is_empty: bool,
    child: Child,
    /// Whether the child publishes the label and hint as its own name and
    /// placeholder, so the decorator keeps their text out of the tree.
    child_names_itself: bool,
    #[view(site)]
    site: CreationSite,
}

impl InputDecorator {
    /// Create a decorator around `decoration`, initially unfocused and
    /// non-empty (`focused` and `is_empty` both default to `false`).
    #[must_use]
    #[track_caller]
    pub fn new(decoration: InputDecoration) -> Self {
        Self {
            decoration,
            focused: false,
            is_empty: false,
            child: Child::empty(),
            child_names_itself: false,
            site: CreationSite::here(),
        }
    }

    /// Set whether the field currently holds keyboard focus.
    #[must_use]
    pub fn focused(mut self, focused: bool) -> Self {
        self.focused = focused;
        self
    }

    /// Set whether the field's content is currently empty.
    #[must_use]
    pub fn is_empty(mut self, is_empty: bool) -> Self {
        self.is_empty = is_empty;
        self
    }

    /// Set the decorated content (the field's actual input surface).
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// Mark the child as publishing the label and hint itself, as
    /// [`TextField`](crate::TextField)'s field does; without this the
    /// decorator keeps their text in the accessibility tree, so a standalone
    /// decorator's field is never left unnamed.
    #[must_use]
    pub(crate) fn child_names_itself(mut self) -> Self {
        self.child_names_itself = true;
        self
    }
}

/// Persistent state behind [`InputDecorator`] — owns the internal hover
/// tracking (see the struct doc's "State inputs" section).
pub struct InputDecoratorState {
    hover: WidgetStatesController,
    /// Rebuilds the decorator on every change of `hover`; detaches when the
    /// state drops.
    _hover_listener: Subscription,
}

impl std::fmt::Debug for InputDecoratorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputDecoratorState")
            .field("hover", &self.hover.value())
            .finish_non_exhaustive()
    }
}

impl StatefulView for InputDecorator {
    type State = InputDecoratorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        let hover = WidgetStatesController::default();
        // ADR-0018: fired from the hover-controller listener, never from
        // `build`.
        let rebuild = ctx.rebuild_handle();
        let hover_listener = hover.listen(std::rc::Rc::new(move || {
            rebuild.schedule(flui_sdk::view::RebuildReason::StateChange);
        }));
        InputDecoratorState {
            hover,
            _hover_listener: hover_listener,
        }
    }
}

impl ViewState<InputDecorator> for InputDecoratorState {
    fn build(&self, view: &InputDecorator, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = theme.color_scheme;
        let text_theme = theme.text_theme.clone();
        let decoration_theme: InputDecorationThemeData =
            theme.input_decoration_theme.clone().unwrap_or_default();
        let decoration = &view.decoration;

        // Widget state set: disabled, focused, hovering (already
        // enabled-gated), error.
        let is_hovering =
            decoration.enabled && self.hover.value().contains_state(WidgetState::Hovered);
        let mut states = WidgetStates::NONE;
        if !decoration.enabled {
            states = states.with_state(WidgetState::Disabled);
        }
        if view.focused {
            states = states.with_state(WidgetState::Focused);
        }
        if is_hovering {
            states = states.with_state(WidgetState::Hovered);
        }
        if decoration.error_text.is_some() {
            states = states.with_state(WidgetState::Error);
        }

        // Fill + hover blend.
        let fill_color = if decoration.filled {
            decoration_theme
                .fill_color
                .as_ref()
                .map_or_else(
                    || Some(default_fill_color(&colors, &states)),
                    |p| p.resolve(&states),
                )
                .unwrap_or(Color::TRANSPARENT)
        } else {
            Color::TRANSPARENT
        };
        let blended_fill = hover_blended_fill(
            fill_color,
            colors.brightness,
            decoration.filled,
            decoration.enabled,
            is_hovering,
        );

        // Bottom underline indicator.
        let indicator = decoration_theme
            .active_indicator
            .as_ref()
            .map_or_else(
                || Some(default_active_indicator(&colors, &states)),
                |p| p.resolve(&states),
            )
            .unwrap_or_else(BorderSide::none);

        // The 4dp top radius rounds the FILL only (`decoration_rrect` in
        // `flui-painting`'s ``) — the non-uniform
        // bottom-only border below paints a straight, unrounded line
        // regardless of `border_radius` (`paint_border`'s non-uniform path
        // ignores the rrect), exactly matching `UnderlineInputBorder`'s own
        // rendering: a rounded fill, a straight underline stroke.
        let box_decoration = BoxDecoration::new()
            .set_color(Some(blended_fill))
            .set_border_radius(Some(BorderRadius::top(Radius::circular(4.0))))
            .set_border(Some(Border::new(None, None, Some(indicator), None)));

        let content_padding = decoration
            .content_padding
            .or(decoration_theme.content_padding)
            .unwrap_or_else(default_content_padding);

        // Label / hint rows.
        let has_label = decoration.label_text.is_some();
        let float = label_should_float(view.is_empty, view.focused, decoration.enabled);
        let show_hint = should_show_hint(view.is_empty, has_label, float);

        let mut rows: Vec<BoxedView> = Vec::new();
        if let Some(label_text) = decoration.label_text.clone() {
            let base_label_style = decoration_theme.label_style.as_ref().map_or_else(
                || {
                    Some(default_label_style(
                        &colors,
                        text_theme.body_large.clone().unwrap_or_default(),
                        &states,
                    ))
                },
                |p| p.resolve(&states),
            );
            let mut label_style = base_label_style.unwrap_or_default();
            if float {
                // Flutter's `_kFinalLabelScale` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:42`) —
                // applied as a snap, not Flutter's
                // 167ms-animated interpolation. See [`InputDecorator`]'s docs.
                if let Some(font_size) = label_style.font_size() {
                    label_style = label_style.with_font_size(font_size * 0.75);
                }
            }
            // A field that names itself announces the label; otherwise the
            // label stays readable here.
            rows.push(
                ExcludeSemantics::new()
                    .excluding(view.child_names_itself)
                    .child(Text::new(label_text).style(label_style))
                    .boxed(),
            );
        }
        if show_hint && let Some(hint_text) = decoration.hint_text.clone() {
            let hint_style = decoration_theme
                .hint_style
                .as_ref()
                .map_or_else(
                    || Some(default_hint_style(&colors, &states)),
                    |p| p.resolve(&states),
                )
                .unwrap_or_default();
            // A field that names itself announces the hint as its
            // placeholder; otherwise the hint stays readable here.
            rows.push(
                ExcludeSemantics::new()
                    .excluding(view.child_names_itself)
                    .child(Text::new(hint_text).style(hint_style))
                    .boxed(),
            );
        }
        if let Some(child) = view.child.clone().into_inner() {
            rows.push(child);
        }

        let content = Padding::new(content_padding)
            .child(Column::new(rows).cross_axis_alignment(CrossAxisAlignment::Start));

        let hover_on_enter = self.hover.clone();
        let hover_on_exit = self.hover.clone();

        let container = MouseRegion::new()
            .on_enter(move |_ctx, _device, _offset| {
                hover_on_enter.update(WidgetState::Hovered, true);
            })
            .on_exit(move |_ctx, _device, _offset| {
                hover_on_exit.update(WidgetState::Hovered, false);
            })
            .child(DecoratedBox::new(box_decoration).child(content))
            .boxed();

        // The supporting line sits below the container, outside the box whose
        // bottom border is the indicator — see "Supporting line" in
        // [`InputDecorator`]'s docs.
        let mut column = vec![container];
        if let Some((line_text, is_error)) = helper_or_error_line(decoration) {
            let base = text_theme.body_small.unwrap_or_default();
            let style = if is_error {
                decoration_theme.error_style.as_ref().map_or_else(
                    || Some(default_error_style(&colors, base)),
                    |p| p.resolve(&states),
                )
            } else {
                decoration_theme.helper_style.as_ref().map_or_else(
                    || Some(default_helper_style(&colors, base, &states)),
                    |p| p.resolve(&states),
                )
            }
            .unwrap_or_default();
            let line = Padding::new(supporting_line_padding(content_padding))
                .child(Text::new(line_text.to_string()).style(style));
            // An error is announced when it appears, without the user moving
            // to it; helper text is read in place.
            let line = if is_error {
                Semantics::new()
                    .container(true)
                    .live_region(LiveSetting::Polite)
                    .child(line)
                    .boxed()
            } else {
                line.boxed()
            };
            column.push(IgnorePointer::new().child(line).boxed());
        }

        Column::new(column)
            .main_axis_size(MainAxisSize::Min)
            .cross_axis_alignment(CrossAxisAlignment::Stretch)
    }
}
