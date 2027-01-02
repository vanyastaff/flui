//! [`Divider`]/[`VerticalDivider`] — a thin, inset rule painted with the M3
//! `_DividerDefaultsM3` token defaults.
//!
//! # Composition: one side of a border
//!
//! As in Flutter, the line is a `Container(height: thickness)` whose
//! `BoxDecoration.border` is a single bottom `BorderSide` of width `thickness`
//! (a left side for [`VerticalDivider`]). Painting resolves that width to whole
//! device pixels (ADR-0425 §5), so a line of one logical pixel is one device
//! pixel wide at a fractional ratio, where a fill of the container's
//! `thickness` would cover one device pixel at some offsets and two at others.
//! [`Divider::radius`]/[`DividerThemeData::radius`](crate::theme_data::DividerThemeData::radius)
//! round the band's outer corners: a border whose sides share one colour is
//! painted as one rounded ring.

use flui_sdk::foundation::{CreationSite, TextDirection};
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::{
    Border, BorderRadius, BorderSide, BorderStyle, BoxDecoration, Color,
};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{Center, Container, Directionality, SizedBox};

use crate::horizontal_side::horizontal_insets;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// `_DividerDefaultsM3`'s height/width (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/divider.dart:361`).
const DEFAULT_SPACE: f64 = 16.0;
/// `_DividerDefaultsM3`'s thickness (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/divider.dart:362`).
const DEFAULT_THICKNESS: f64 = 1.0;
/// `_DividerDefaultsM3`'s indent (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/divider.dart:363`).
const DEFAULT_INDENT: f64 = 0.0;
/// `_DividerDefaultsM3`'s end indent (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/divider.dart:364`).
const DEFAULT_END_INDENT: f64 = 0.0;

/// A thin horizontal rule, with padding on either side.
///
/// See [`Divider`]'s docs for the M3 default token table and how the line is
/// painted.
///
/// ```rust
/// use flui_material::Divider;
///
/// let _divider = Divider::new().indent(16.0);
/// ```
///
/// # M3 defaults
///
/// | Token | Value | Flutter |
/// |---|---|---|
/// | `space` (height/width) | `16.0` | `_DividerDefaultsM3` constructor |
/// | `thickness` | `1.0` | `_DividerDefaultsM3` constructor |
/// | `indent` | `0.0` | `_DividerDefaultsM3` constructor |
/// | `endIndent` | `0.0` | `_DividerDefaultsM3` constructor |
/// | `color` | `ColorScheme.outlineVariant` | `_DividerDefaultsM3.color` |
///
/// Note the M3 `thickness` default is `1.0`, not M2's `0.0` — a divider with
/// no theme/widget override still paints a visible 1dp line.
///
/// # Deferred, and named
///
/// - **`Divider::createBorderSide`** — a `BuildContext`-optional static
///   helper for composing a manual divider border; no caller needs it yet.
/// - **`ListTile::divideTiles`** — the `Iterable<Widget>` inter-tile divider
///   helper; a natural, additive follow-up once a caller list-builds
///   `ListTile`s.
/// - **`PopupMenuDivider`** — a distinct Flutter type, out of this scope.
#[derive(Clone, Debug, StatelessView)]
pub struct Divider {
    height: Option<f64>,
    thickness: Option<f64>,
    indent: Option<f64>,
    end_indent: Option<f64>,
    color: Option<Color>,
    radius: Option<BorderRadius>,
    #[view(site)]
    site: CreationSite,
}

impl Default for Divider {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl Divider {
    /// A `Divider` with every property falling through to
    /// `_DividerDefaultsM3` (see [`Divider`]'s docs' token table).
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            height: None,
            thickness: None,
            indent: None,
            end_indent: None,
            color: None,
            radius: None,
            site: CreationSite::here(),
        }
    }

    /// Overrides the divider's total height (the line is vertically centered
    /// within it). Defaults to `16.0`.
    #[must_use]
    pub fn height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    /// Overrides the line's thickness. Defaults to `1.0`.
    #[must_use]
    pub fn thickness(mut self, thickness: f64) -> Self {
        self.thickness = Some(thickness);
        self
    }

    /// Overrides the empty space before the line's leading edge. Defaults to
    /// `0.0`.
    #[must_use]
    pub fn indent(mut self, indent: f64) -> Self {
        self.indent = Some(indent);
        self
    }

    /// Overrides the empty space after the line's trailing edge. Defaults to
    /// `0.0`.
    #[must_use]
    pub fn end_indent(mut self, end_indent: f64) -> Self {
        self.end_indent = Some(end_indent);
        self
    }

    /// Overrides the line's color. Defaults to `ColorScheme.outlineVariant`.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Overrides the line's corner radius. Unset paints square corners.
    #[must_use]
    pub fn radius(mut self, radius: BorderRadius) -> Self {
        self.radius = Some(radius);
        self
    }
}

impl StatelessView for Divider {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let resolved = Theme::of_fields(ctx, |fields| {
            resolve_style(
                fields.get(ThemeData::FIELD_COLOR_SCHEME),
                fields.get(ThemeData::FIELD_DIVIDER_THEME).as_ref(),
                [self.height, self.thickness, self.indent, self.end_indent],
                self.color,
                self.radius,
            )
        });

        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);

        SizedBox::height(resolved.space).child(
            Center::new().child(
                Container::new()
                    .height(resolved.thickness)
                    .margin(horizontal_insets(
                        resolved.indent,
                        resolved.end_indent,
                        direction,
                    ))
                    .decoration(decoration(
                        DividerSide::Bottom,
                        resolved.color,
                        resolved.thickness,
                        resolved.radius,
                    )),
            ),
        )
    }
}

/// A thin vertical rule, with padding on either side. The vertical analog of
/// [`Divider`] — see [`Divider`]'s docs for the shared M3 token table.
///
/// ```rust
/// use flui_material::VerticalDivider;
///
/// let _divider = VerticalDivider::new().indent(8.0);
/// ```
#[derive(Clone, Debug, StatelessView)]
pub struct VerticalDivider {
    width: Option<f64>,
    thickness: Option<f64>,
    indent: Option<f64>,
    end_indent: Option<f64>,
    color: Option<Color>,
    radius: Option<BorderRadius>,
    #[view(site)]
    site: CreationSite,
}

impl Default for VerticalDivider {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl VerticalDivider {
    /// A `VerticalDivider` with every property falling through to
    /// `_DividerDefaultsM3` (see [`Divider`]'s docs' token table).
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            width: None,
            thickness: None,
            indent: None,
            end_indent: None,
            color: None,
            radius: None,
            site: CreationSite::here(),
        }
    }

    /// Overrides the divider's total width (the line is horizontally
    /// centered within it). Defaults to `16.0`.
    #[must_use]
    pub fn width(mut self, width: f64) -> Self {
        self.width = Some(width);
        self
    }

    /// Overrides the line's thickness. Defaults to `1.0`.
    #[must_use]
    pub fn thickness(mut self, thickness: f64) -> Self {
        self.thickness = Some(thickness);
        self
    }

    /// Overrides the empty space above the line's top edge. Defaults to
    /// `0.0`.
    #[must_use]
    pub fn indent(mut self, indent: f64) -> Self {
        self.indent = Some(indent);
        self
    }

    /// Overrides the empty space below the line's bottom edge. Defaults to
    /// `0.0`.
    #[must_use]
    pub fn end_indent(mut self, end_indent: f64) -> Self {
        self.end_indent = Some(end_indent);
        self
    }

    /// Overrides the line's color. Defaults to `ColorScheme.outlineVariant`.
    #[must_use]
    pub fn color(mut self, color: Color) -> Self {
        self.color = Some(color);
        self
    }

    /// Overrides the line's corner radius. Unset paints square corners.
    #[must_use]
    pub fn radius(mut self, radius: BorderRadius) -> Self {
        self.radius = Some(radius);
        self
    }
}

impl StatelessView for VerticalDivider {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let resolved = Theme::of_fields(ctx, |fields| {
            resolve_style(
                fields.get(ThemeData::FIELD_COLOR_SCHEME),
                fields.get(ThemeData::FIELD_DIVIDER_THEME).as_ref(),
                [self.width, self.thickness, self.indent, self.end_indent],
                self.color,
                self.radius,
            )
        });

        SizedBox::width(resolved.space).child(
            Center::new().child(
                Container::new()
                    .width(resolved.thickness)
                    .margin(EdgeInsets::new(
                        resolved.indent,
                        0.0,
                        resolved.end_indent,
                        0.0,
                    ))
                    .decoration(decoration(
                        DividerSide::Left,
                        resolved.color,
                        resolved.thickness,
                        resolved.radius,
                    )),
            ),
        )
    }
}

/// [`Divider`]/[`VerticalDivider`]'s theme-resolved geometry/color — see
/// [`resolve_style`]'s doc comment for the widget → theme → default cascade.
struct ResolvedDividerStyle {
    space: f64,
    thickness: f64,
    indent: f64,
    end_indent: f64,
    color: Color,
    /// Unlike every other field, `radius` has no concrete M3 default to fall
    /// through to — square corners (`None`) are `BoxDecoration`'s own
    /// default, not a value this module invents.
    radius: Option<BorderRadius>,
}

/// Resolve the M3 divider defaults through the widget → theme → default
/// cascade, per field: `this.height ?? dividerTheme.space ??
/// defaults.space!` (and the `thickness`/`indent`/`endIndent`/`color`
/// equivalents).
// a per-field cascade; a patch struct would only relocate this
fn resolve_style(
    colors: &crate::color_scheme::ColorScheme,
    divider_theme: Option<&crate::theme_data::DividerThemeData>,
    [space, thickness, indent, end_indent]: [Option<f64>; 4],
    color: Option<Color>,
    radius: Option<BorderRadius>,
) -> ResolvedDividerStyle {
    let sanitize = |raw: Option<f64>, fallback: f64| match raw {
        Some(v) if v.is_finite() && v >= 0.0 => v,
        _ => fallback,
    };

    ResolvedDividerStyle {
        space: sanitize(
            space.or_else(|| divider_theme.and_then(|t| t.space)),
            DEFAULT_SPACE,
        ),
        thickness: sanitize(
            thickness.or_else(|| divider_theme.and_then(|t| t.thickness)),
            DEFAULT_THICKNESS,
        ),
        indent: sanitize(
            indent.or_else(|| divider_theme.and_then(|t| t.indent)),
            DEFAULT_INDENT,
        ),
        end_indent: sanitize(
            end_indent.or_else(|| divider_theme.and_then(|t| t.end_indent)),
            DEFAULT_END_INDENT,
        ),
        color: color
            .or_else(|| divider_theme.and_then(|t| t.color))
            .unwrap_or(colors.outline_variant),
        radius: radius.or_else(|| divider_theme.and_then(|t| t.radius)),
    }
}

/// The line: one side of a border, `thickness` wide in `color`, optionally rounded to
/// `radius`. Painting resolves the width to whole device pixels (ADR-0425 §5), so a line of
/// one logical pixel is one device pixel wide at 1.25, 1.5 and 1.75. See the module docs'
/// "Composition" section.
fn decoration(
    side: DividerSide,
    color: Color,
    thickness: f64,
    radius: Option<BorderRadius>,
) -> BoxDecoration {
    let line = Some(BorderSide::new(color, thickness, BorderStyle::Solid));
    let border = match side {
        DividerSide::Bottom => Border::new(None, None, line, None),
        DividerSide::Left => Border::new(None, None, None, line),
    };
    BoxDecoration::new()
        .set_border(Some(border))
        .set_border_radius(radius)
}

/// Which side of its box a divider's line is drawn on: a horizontal divider's bottom, as
/// Flutter's `Divider`, and a vertical divider's left, as its `VerticalDivider`.
#[derive(Clone, Copy)]
enum DividerSide {
    Bottom,
    Left,
}

#[cfg(test)]
mod sanitize_tests {
    use super::*;

    #[test]
    fn resolve_style_sanitizes_negative_and_non_finite_values() {
        let theme = ThemeData::light();
        let resolved = resolve_style(
            &theme.color_scheme,
            theme.divider_theme.as_ref(),
            [
                Some(f64::NAN),
                Some(-2.0),
                Some(f64::INFINITY),
                Some(f64::NEG_INFINITY),
            ],
            None,
            None,
        );
        assert_eq!(resolved.space, DEFAULT_SPACE);
        assert_eq!(resolved.thickness, DEFAULT_THICKNESS);
        assert_eq!(resolved.indent, DEFAULT_INDENT);
        assert_eq!(resolved.end_indent, DEFAULT_END_INDENT);
    }
}
