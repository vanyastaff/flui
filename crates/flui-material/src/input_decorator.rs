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

use std::rc::Rc;

use flui_sdk::foundation::CreationSite;
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::geometry::Radius;
use flui_sdk::painting::styling::{
    Border, BorderRadius, BorderSide, BorderStyle, BoxDecoration, Color, FillAndBorder,
};
use flui_sdk::painting::typography::{TextFill, TextOverflow, TextStyle};
use flui_sdk::painting::{AlignmentDirectional, PaintValue, RecordField};
use flui_sdk::platform::Brightness;
use flui_sdk::rendering::objects::{CrossAxisAlignment, MainAxisSize};
use flui_sdk::semantics::LiveSetting;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Column, DecoratedBox, DefaultTextStyle, ExcludeSemantics, IgnorePointer, MouseRegion, Padding,
    Semantics, Stack, Text, WidgetState, WidgetStates,
};

use crate::color_scheme::ColorScheme;
use crate::painted_control::{PaintedControl, PaintedStyle};
use crate::theme::Theme;
use crate::theme_data::ThemeData;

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
    /// the ambient [`InputDecorationThemeData::content_padding`](crate::InputDecorationThemeData::content_padding), then the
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
/// module doc's `String`-only-slots note and [`InputDecorationThemeData::label_style`](crate::InputDecorationThemeData::label_style).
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

/// The size of a floating label, of its size at rest: `_kFinalLabelScale`
/// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/input_decorator.dart:42`).
const FLOATING_LABEL_SCALE: f64 = 0.75;

/// The line of a floating label, of its font size: 16 px for the 12 px of the M3 text field, so
/// that the label's room, the input's 24 px line and the padding make its 56 px.
const FLOATING_LABEL_LINE: f64 = 4.0 / 3.0;

/// `label`, the style of a label at rest, as it floats.
fn floating_label_style(label: &TextStyle) -> TextStyle {
    label
        .clone()
        .with_font_size(label.font_size().map(|size| size * FLOATING_LABEL_SCALE))
        .with_height(FLOATING_LABEL_LINE)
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
/// text and which line it is, so that [`FieldStyle`] resolves
/// [`default_error_style`] or [`default_helper_style`] for it.
#[must_use]
fn helper_or_error_line(decoration: &InputDecoration) -> Option<(&str, SupportingLine)> {
    if let Some(error) = decoration.error_text.as_deref() {
        Some((error, SupportingLine::Error))
    } else {
        decoration
            .helper_text
            .as_deref()
            .map(|helper| (helper, SupportingLine::Helper))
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
/// The container's fill and underline and the colour of the label are read at paint (ADR-0423 §5), so a
/// pointer that enters or leaves repaints them and builds nothing, unless the
/// theme gives the hint or the supporting line another style for it, or the label one that differs
/// in more than a plain colour. The M3 defaults do neither.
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
/// - **The label does not animate**: Flutter moves and scales it over 167 ms, and here it is at
///   its new place at once. At rest it lies in the middle of the container; floating it is
///   [`FLOATING_LABEL_SCALE`] of its size on a line above the input. That line's room is kept in
///   both states, so the field's height does not move with the focus.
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
    /// Whether a long hint takes more lines, as the text of a field of many lines does.
    hint_wraps: bool,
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
            hint_wraps: false,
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

    /// Let a long hint take more lines, for a field of many; otherwise it is one line with an
    /// ellipsis, as the text it stands for is one line.
    #[must_use]
    pub(crate) fn hint_wraps(mut self, wraps: bool) -> Self {
        self.hint_wraps = wraps;
        self
    }
}

/// What a field's colours and text styles resolve from: the decoration's
/// states and the parts it shows, and the theme.
struct FieldStyle {
    /// The states the view gives: `Disabled`, `Focused` and `Error`. The
    /// controller holds `Hovered` alone.
    given: WidgetStates,
    filled: bool,
    has_label: bool,
    has_hint: bool,
    line: Option<SupportingLine>,
    theme: Rc<ThemeData>,
}

/// Which supporting line a field shows below its container.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SupportingLine {
    Helper,
    Error,
}

/// The text styles of the parts a field shows, `None` for a part it does not
/// show. The build reads them, so a state that moves one builds the field
/// again. The label leaves its colour out where [`LABEL_COLOR`] holds it.
#[derive(Clone, Default, PartialEq)]
struct FieldTextStyles {
    label: Option<TextStyle>,
    /// Whether the label is painted in [`LABEL_COLOR`]: its style names a colour.
    label_color_is_live: bool,
    hint: Option<TextStyle>,
    line: Option<TextStyle>,
}

/// The container's fill and underline, read from the field's source at paint.
const CONTAINER: RecordField<0> = RecordField;

/// The colour of the label, read from the field's source at paint.
const LABEL_COLOR: RecordField<1> = RecordField;

impl FieldStyle {
    fn new(view: &InputDecorator, shows_hint: bool, theme: Rc<ThemeData>) -> Self {
        let decoration = &view.decoration;
        let mut given = WidgetStates::NONE;
        if !decoration.enabled {
            given = given.with_state(WidgetState::Disabled);
        }
        if view.focused {
            given = given.with_state(WidgetState::Focused);
        }
        if decoration.error_text.is_some() {
            given = given.with_state(WidgetState::Error);
        }
        Self {
            given,
            filled: decoration.filled,
            has_label: decoration.label_text.is_some(),
            has_hint: shows_hint,
            line: helper_or_error_line(decoration).map(|(_, line)| line),
            theme,
        }
    }

    /// The given states with the controller's hover, which a disabled field
    /// does not show.
    fn states(&self, hover: WidgetStates) -> WidgetStates {
        if hover.contains_state(WidgetState::Hovered)
            && !self.given.contains_state(WidgetState::Disabled)
        {
            self.given.with_state(WidgetState::Hovered)
        } else {
            self.given
        }
    }
}

impl PaintedStyle for FieldStyle {
    type Painted = (FillAndBorder, Color);
    type Composed = FieldTextStyles;

    const UNRESOLVED: Self::Painted = (
        FillAndBorder {
            fill: Color::TRANSPARENT,
            border: None,
        },
        Color::TRANSPARENT,
    );

    fn resolve(&self, hover: WidgetStates) -> (Self::Painted, FieldTextStyles) {
        let states = self.states(hover);
        let colors = &self.theme.color_scheme;
        let text_theme = &self.theme.text_theme;
        let theme = self.theme.input_decoration_theme.as_ref();

        let fill = if self.filled {
            theme
                .and_then(|theme| theme.fill_color.as_ref())
                .map_or_else(
                    || Some(default_fill_color(colors, &states)),
                    |p| p.resolve(&states),
                )
                .unwrap_or(Color::TRANSPARENT)
        } else {
            Color::TRANSPARENT
        };
        let fill = hover_blended_fill(
            fill,
            colors.brightness,
            self.filled,
            !states.contains_state(WidgetState::Disabled),
            states.contains_state(WidgetState::Hovered),
        );
        let indicator = theme
            .and_then(|theme| theme.active_indicator.as_ref())
            .map_or_else(
                || Some(default_active_indicator(colors, &states)),
                |p| p.resolve(&states),
            )
            .unwrap_or_else(BorderSide::none);
        let container = FillAndBorder {
            fill,
            border: Some(Border::new(None, None, Some(indicator), None)),
        };

        let label: Option<TextStyle> = self.has_label.then(|| {
            theme
                .and_then(|theme| theme.label_style.as_ref())
                .map_or_else(
                    || {
                        let base = text_theme.body_large.clone().unwrap_or_default();
                        Some(default_label_style(colors, base, &states))
                    },
                    |p| p.resolve(&states),
                )
                .unwrap_or_default()
        });
        let hint = self.has_hint.then(|| {
            let style = theme
                .and_then(|theme| theme.hint_style.as_ref())
                .map_or_else(
                    || Some(default_hint_style(colors, &states)),
                    |p| p.resolve(&states),
                )
                .unwrap_or_default();
            // The style of the input under it, so that both stand on one baseline.
            match &text_theme.body_large {
                Some(input) => input.merge(&style),
                None => style,
            }
        });
        let line = self.line.map(|line| {
            let base = || text_theme.body_small.clone().unwrap_or_default();
            match line {
                SupportingLine::Error => theme
                    .and_then(|theme| theme.error_style.as_ref())
                    .map_or_else(
                        || Some(default_error_style(colors, base())),
                        |p| p.resolve(&states),
                    ),
                SupportingLine::Helper => theme
                    .and_then(|theme| theme.helper_style.as_ref())
                    .map_or_else(
                        || Some(default_helper_style(colors, base(), &states)),
                        |p| p.resolve(&states),
                    ),
            }
            .unwrap_or_default()
        });
        let label_color = match label.as_ref().and_then(TextStyle::fill) {
            Some(TextFill::Color(color)) => Some(*color),
            _ => None,
        };
        let styles = FieldTextStyles {
            label: match label_color {
                Some(_) => label.map(|style| style.with_fill(None)),
                None => label,
            },
            label_color_is_live: label_color.is_some(),
            hint,
            line,
        };
        (
            (container, label_color.unwrap_or(Color::TRANSPARENT)),
            styles,
        )
    }
}

/// Persistent state behind [`InputDecorator`]: owns the hover it tracks and
/// what the field paints for it (see the struct doc's "State inputs" section).
pub struct InputDecoratorState {
    control: PaintedControl<FieldStyle>,
}

impl std::fmt::Debug for InputDecoratorState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InputDecoratorState")
            .field("hover", self.control.states())
            .finish_non_exhaustive()
    }
}

impl StatefulView for InputDecorator {
    type State = InputDecoratorState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        InputDecoratorState {
            // The states the view gives reach the style, not the controller.
            control: PaintedControl::mount(false, true, ctx),
        }
    }
}

impl ViewState<InputDecorator> for InputDecoratorState {
    fn build(&self, view: &InputDecorator, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let decoration = &view.decoration;
        let content_padding = decoration
            .content_padding
            .or_else(|| theme.input_decoration_theme.as_ref()?.content_padding)
            .unwrap_or_else(default_content_padding);

        // Label and hint.
        let float = label_should_float(view.is_empty, view.focused, decoration.enabled);
        let hint_text = decoration
            .hint_text
            .clone()
            .filter(|_| should_show_hint(view.is_empty, decoration.label_text.is_some(), float));
        let styles = self
            .control
            .compose(FieldStyle::new(view, hint_text.is_some(), theme));

        // The 4dp radius is of the top corners, so the underline below the square bottom ones is
        // a straight line, as `UnderlineInputBorder` draws it under a rounded fill.
        let box_decoration =
            BoxDecoration::new().set_border_radius(Some(BorderRadius::top(Radius::circular(4.0))));

        // The input's line, over the hint. The child is the last of the stack whatever the field
        // shows, so it keeps its state, and the hint is read before it.
        let mut line: Vec<BoxedView> = Vec::new();
        if let (Some(hint_text), Some(hint_style)) = (hint_text, styles.hint) {
            let mut hint = Text::new(hint_text).style(hint_style);
            if !view.hint_wraps {
                hint = hint.max_lines(1).overflow(TextOverflow::Ellipsis);
            }
            // A field that names itself announces the hint as its
            // placeholder; otherwise the hint stays readable here.
            line.push(
                IgnorePointer::new()
                    .child(
                        ExcludeSemantics::new()
                            .excluding(view.child_names_itself)
                            .child(hint),
                    )
                    .boxed(),
            );
        }
        if let Some(child) = view.child.clone().into_inner() {
            line.push(child);
        }

        let mut rows: Vec<BoxedView> = Vec::new();
        let mut resting_label = None;
        if let (Some(label_text), Some(label_style)) = (decoration.label_text.clone(), styles.label)
        {
            let label_of = |text: String, style: &TextStyle| {
                let text = Text::new(text)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis);
                let label = if styles.label_color_is_live {
                    let color = PaintValue::live(Rc::clone(self.control.source()), LABEL_COLOR);
                    DefaultTextStyle::merge(ctx, style, text)
                        .live_color(color)
                        .boxed()
                } else {
                    text.style(style.clone()).boxed()
                };
                // A field that names itself announces the label; otherwise the
                // label stays readable here.
                ExcludeSemantics::new()
                    .excluding(view.child_names_itself)
                    .child(label)
                    .boxed()
            };
            let floating = floating_label_style(&label_style);
            if float {
                rows.push(label_of(label_text, &floating));
            } else {
                // An empty line of the floating label keeps its room.
                rows.push(
                    ExcludeSemantics::new()
                        .child(Text::new("").style(floating))
                        .boxed(),
                );
                resting_label = Some(
                    IgnorePointer::new()
                        .child(label_of(label_text, &label_style))
                        .boxed(),
                );
            }
        }
        rows.push(
            Stack::new(line)
                .alignment(AlignmentDirectional::TOP_START)
                .boxed(),
        );

        // The resting label is in the middle of the field and counts for its width.
        let mut layers: Vec<BoxedView> = Vec::from_iter(resting_label);
        layers.push(
            Column::new(rows)
                .cross_axis_alignment(CrossAxisAlignment::Start)
                .boxed(),
        );
        let content = Padding::new(content_padding)
            .child(Stack::new(layers).alignment(AlignmentDirectional::CENTER_START));

        let hover_on_enter = self.control.states().clone();
        let hover_on_exit = self.control.states().clone();

        let container = MouseRegion::new()
            .on_enter(move |_ctx, _device, _offset| {
                hover_on_enter.update(WidgetState::Hovered, true);
            })
            .on_exit(move |_ctx, _device, _offset| {
                hover_on_exit.update(WidgetState::Hovered, false);
            })
            .child(
                DecoratedBox::new(box_decoration)
                    .fill_and_border(PaintValue::live(
                        Rc::clone(self.control.source()),
                        CONTAINER,
                    ))
                    .child(content),
            )
            .boxed();

        // The supporting line sits below the container, outside the box whose
        // bottom border is the indicator — see "Supporting line" in
        // [`InputDecorator`]'s docs.
        let mut column = vec![container];
        if let (Some((line_text, line)), Some(style)) =
            (helper_or_error_line(decoration), styles.line)
        {
            let is_error = line == SupportingLine::Error;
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
