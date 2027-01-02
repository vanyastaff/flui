//! [`ListTile`] — a single fixed-height row of leading/title/subtitle/
//! trailing content, the data-display building block for lists, drawers, and
//! menus.
//!
//! # State-color cascade: a flat resolve, not `WidgetStateColor`
//!
//! `iconColor`/`textColor` follow a
//! `disabled > selected > enabled` precedence, which a full implementation
//! expresses as a `WidgetStateProperty<Color?>` plus a `WidgetStateColor`
//! escape hatch this crate's plain `Color` fields have no counterpart for
//! (matching every other widget in this crate — see [`IconButton`](crate::IconButton)'s
//! docs). `resolve_content_color` carries the exact same
//! precedence, collapsed to a direct `if`/`else if`/`else` since there is no
//! live [`flui_sdk::widgets::WidgetStatesController`] backing a stateless
//! `ListTile` the way [`crate::ink_well::InkWell`] backs an interactive
//! surface — `selected`/`enabled` are plain `bool` widget properties, so a
//! static resolve at `build` time is exact, not an approximation.
//!
//! `theme.disabled_color` (`ThemeData.disabledColor`) has no
//! `ThemeData` field in this crate yet — the disabled branch instead uses
//! `on_surface@38%`, the same M3 "disabled content" convention
//! `crate::icon_button`'s own `default_style` already applies for the
//! identical reason (see that module's `default_style`).

use std::rc::Rc;

use flui_sdk::foundation::{CreationSite, TextDirection};
use flui_sdk::geometry::EdgeInsets;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::rendering::objects::{CrossAxisAlignment, MainAxisSize};
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    BoundPress, Column, ConstrainedBox, DefaultTextStyle, Directionality, Expanded, IconTheme,
    Padding, Row, SafeArea, SizedBox,
};

use flui_sdk::view::handler::{EventCallback, event_callback};
use flui_sdk::widgets::__private::node::Description;

use crate::color_scheme::ColorScheme;
use crate::horizontal_side::horizontal_insets;
use crate::ink_well::InkWell;
use crate::material::Material;
use crate::shape::MaterialShape;
use crate::text_theme::TextTheme;
use crate::theme::Theme;
use crate::theme_data::{ListTileThemeData, ThemeData};

/// The M3 content padding start inset.
const CONTENT_PADDING_START: f64 = 16.0;
/// The M3 content padding end inset.
const CONTENT_PADDING_END: f64 = 24.0;
/// The M3 minimum leading width — `24.0`, not M2's `40.0`.
const MIN_LEADING_WIDTH: f64 = 24.0;
/// The M3 minimum vertical padding.
const MIN_VERTICAL_PADDING: f64 = 8.0;
/// The bare horizontal-title-gap literal — not part of the M3 token defaults.
const HORIZONTAL_TITLE_GAP: f64 = 16.0;

/// The M3 "disabled content" opacity this crate uses in place of
/// `ThemeData.disabledColor` (no such field exists yet) — see the module
/// docs' "State-color cascade" section.
const DISABLED_CONTENT_OPACITY: f64 = 0.38;

/// The one/two/three-line × dense/not-dense minimum-height table — a flat
/// literal table, NOT part of the M3 token defaults and NOT arithmetically
/// derived from the non-dense values.
fn default_tile_height(is_three_line: bool, has_subtitle: bool, is_dense: bool) -> f64 {
    match (is_three_line, has_subtitle, is_dense) {
        (true, _, true) => 76.0,
        (true, _, false) => 88.0,
        (false, true, true) => 64.0,
        (false, true, false) => 72.0,
        (false, false, true) => 48.0,
        (false, false, false) => 56.0,
    }
}

#[derive(Clone, Default)]
struct ListTileOverrides {
    is_three_line: Option<bool>,
    dense: Option<bool>,
    shape: Option<MaterialShape>,
    selected_color: Option<Color>,
    icon_color: Option<Color>,
    text_color: Option<Color>,
    title_text_style: Option<TextStyle>,
    subtitle_text_style: Option<TextStyle>,
    leading_and_trailing_text_style: Option<TextStyle>,
    content_padding: Option<EdgeInsets>,
    tile_color: Option<Color>,
    selected_tile_color: Option<Color>,
    horizontal_title_gap: Option<f64>,
    min_vertical_padding: Option<f64>,
    min_leading_width: Option<f64>,
    min_tile_height: Option<f64>,
}

/// A single-row Material Design list entry: leading/title/subtitle/trailing
/// slots, an optional whole-tile tap target, and `enabled`/`selected` states.
/// See [`ListTile`]'s docs for the M3 default token table and this crate's
/// composition-vs-`_RenderListTile` scope.
///
/// ```rust
/// use flui_material::ListTile;
/// use flui_sdk::widgets::{Icon, IconData, Text};
///
/// let _tile = ListTile::new()
///     .leading(Icon::new(IconData::new(0xE87D)))
///     .title(Text::new("Inbox"))
///     .subtitle(Text::new("12 unread messages"))
///     .on_tap(|_ctx| {});
/// ```
///
/// # M3 defaults
///
/// M3-only — this crate has no M2 mode:
///
/// | Token | Value |
/// |---|---|
/// | `contentPadding` | `EdgeInsetsDirectional.only(start: 16.0, end: 24.0)` |
/// | `minLeadingWidth` | `24.0` |
/// | `minVerticalPadding` | `8.0` |
/// | `shape` | `RoundedRectangleBorder()` (square corners) |
/// | `tileColor` | `Colors.transparent` |
/// | `titleTextStyle` | `TextTheme.bodyLarge` colored `onSurface` |
/// | `subtitleTextStyle` | `TextTheme.bodyMedium` colored `onSurfaceVariant` |
/// | `leadingAndTrailingTextStyle` | `TextTheme.labelSmall` colored `onSurfaceVariant` |
/// | `selectedColor` | `ColorScheme.primary` |
/// | `iconColor` | `ColorScheme.onSurfaceVariant` |
///
/// `minLeadingWidth` is `24.0`, not the M2 value of `40.0`; the M3 table
/// halves it.
///
/// The one/two/three-line minimum tile heights are a **flat literal
/// table**, not part of the M3 token defaults: `56.0`/`72.0`/`88.0` (one/two/three lines), reduced
/// to `48.0`/`64.0`/`76.0` when [`ListTile::dense`] is set. Note the
/// three-line dense height is `76.0`, not `88.0 - 12.0`— it's its own table
/// entry, not derived arithmetically.
///
/// `horizontalTitleGap` defaults to `16.0` — a bare literal
/// (`horizontalTitleGap ?? tileTheme.horizontalTitleGap ?? 16`), not an M3
/// token default.
///
/// # Scope: M3 composition, not a baseline-aware render object
///
/// A full list tile lays out leading/title/subtitle/trailing with a custom
/// baseline-aware render object, computing exact baseline offsets per
/// `ListTileTitleAlignment` variant and a
/// `titleStart`/`adjustedTrailingWidth` intrinsic-width negotiation. This
/// crate composes the SAME visible shape from `Row`/`Column`/`Padding`/
/// `ConstrainedBox`/`Expanded` instead — the honest claim is **M3 list-tile
/// composition (colors, typography, min-heights, tap)**. Concretely:
///
/// - **`leading`** is wrapped in `ConstrainedBox(min_width:
///   min_leading_width)` — `titleStart = max(minLeadingWidth,
///   leadingSize.width) + horizontalTitleGap`: the leading slot never
///   shrinks below `min_leading_width`, but this crate does not
///   separately track and error on a leading widget that consumes the
///   entire tile width.
/// - **`title`/`subtitle`** sit in an `Expanded(Column(...))`, wrapped in a
///   single `Padding(vertical: min_vertical_padding)` around the whole
///   two-line block — "the minimum padding on the top and
///   bottom of the title and subtitle widgets" ([`ListTile::min_vertical_padding`]'s
///   doc), but NOT per-`ListTileTitleAlignment` baseline math
///   (`top`/`center`/`bottom`/`threeLine`/`titleHeight` each compute a
///   different y-offset). `ListTileTitleAlignment`
///   itself is not exposed; every tile lays out as the `threeLine`
///   variant's **`≤2`-line (centered) arm, always** — title above subtitle,
///   both left-aligned, `leading`/`trailing` vertically centered via
///   `Row`'s `CrossAxisAlignment::Center`. The `threeLine` variant
///   only centers `leading`/`trailing` when `isThreeLine` is `false`; when
///   `true`, it TOP-aligns them instead (`listTile.minVerticalPadding` from
///   the tile's top edge) so a
///   three-line tile's icon sits flush with the title, not centered against
///   the full three-line block. This crate always centers regardless of
///   `is_three_line` — a named divergence from the `threeLine` variant.
/// - **`trailing`**'s reserved-width floor (`max(trailingSize.width +
///   horizontalTitleGap, 32.0)`) is not
///   replicated — `Row`'s own intrinsic sizing handles it instead.
/// - **`isThreeLine`** is an explicit `bool` flag
///   (`ListTile.isThreeLine`, never a subtitle-line-count
///   heuristic) — see [`ListTile::is_three_line`].
/// - **`dense`** switches between the two literal height tables above AND
///   clamps `title`'s resolved font size to `13.0`/subtitle's to `12.0`
///   (`titleStyle.copyWith(fontSize: _isDenseLayout ? 13.0 : null)` and the
///   subtitle equivalent) — both
///   ported. `VisualDensity`'s finer `baseSizeAdjustment` nudge
///   is a named deferral (no `VisualDensity`
///   consumer wired to this crate's `ListTile` yet).
/// - **Baseline alignment** — every text run in this composition sits by
///   `Column`/`Row` box-model layout, not by shared text baseline. A full
///   list-tile layout positions `title`/`subtitle` by
///   their own top-of-box offsets too (not a true cross-widget baseline
///   grid), so this is a smaller divergence than it may sound — but it is
///   named here for the record.
///
/// # Deferred, and named
///
/// - **`onLongPress`**, **`onFocusChange`**, **`mouseCursor`**,
///   **`focusColor`/`hoverColor`/`splashColor`**, **`focusNode`/`autofocus`**,
///   **`enableFeedback`**, **`statesController`** — no override surface yet,
///   matching every other interactive widget in this crate.
/// - **`style`** (`ListTileStyle.list`/`drawer`, an M2-only fork) —
///   irrelevant to this M3-only crate.
/// - **`visualDensity`**, **`titleAlignment`** — see the "Scope" section.
/// - **`internalAddSemanticForOnTap`** — always behaves as if `true`: the emitted `Semantics.button` flag is just
///   `on_tap.is_some()`.
/// - **`ListTile.divideTiles`** — the `Iterable<Widget>` inter-tile divider
///   helper; a natural, additive follow-up once a caller list-builds
///   `ListTile`s (see [`Divider`](crate::Divider)).
/// - **The `SafeArea`/`IconTheme.merge` wrapper layers ARE
///   ported**: `SafeArea::new(..).top(false).bottom(false).minimum(...)`, and
///   `IconTheme::new(IconTheme::of(ctx).color(..), ..)`
///   — a genuine merge over the ambient `IconTheme::of(ctx)` snapshot (only
///   `color` is overridden; `size`/`opacity`/etc. pass through from whatever
///   `IconTheme` already wraps this tile), matching `IconTheme.merge`'s own
///   contract, not a blanket replacement. Only `IconButtonTheme` has no
///   port: FLUI has no `IconButtonTheme` ambient/`InheritedWidget` at all yet
///   (`IconButton` reads `ThemeData.icon_button_theme` directly — see
///   [`IconButton`](crate::IconButton)'s docs), so a nested `IconButton` in
///   `leading`/`trailing` will not automatically pick up this tile's
///   resolved icon color.
#[derive(Clone, StatelessView)]
pub struct ListTile {
    leading: Option<BoxedView>,
    title: Option<BoxedView>,
    subtitle: Option<BoxedView>,
    trailing: Option<BoxedView>,
    on_tap: Option<EventCallback>,
    /// Optional style and metric overrides, shared across clones and absent (`None`) on ordinary
    /// tiles so thousands of rows in a list view pay one word instead of 16 inline `Option`s.
    overrides: Option<Rc<ListTileOverrides>>,
    enabled: bool,
    selected: bool,
    selectable: bool,
    #[view(site)]
    site: CreationSite,
}

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<ListTile>() <= 144);

impl Default for ListTile {
    #[track_caller]
    fn default() -> Self {
        Self {
            leading: None,
            title: None,
            subtitle: None,
            trailing: None,
            on_tap: None,
            overrides: None,
            enabled: true,
            selected: false,
            selectable: false,
            site: CreationSite::here(),
        }
    }
}

impl std::fmt::Debug for ListTile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListTile")
            .field("has_leading", &self.leading.is_some())
            .field("has_title", &self.title.is_some())
            .field("has_subtitle", &self.subtitle.is_some())
            .field("has_trailing", &self.trailing.is_some())
            .field(
                "is_three_line",
                &self.overrides.as_ref().and_then(|o| o.is_three_line),
            )
            .field("enabled", &self.enabled)
            .field("selected", &self.selected)
            .field("selectable", &self.selectable)
            .field("interactive", &self.on_tap.is_some())
            .finish_non_exhaustive()
    }
}

impl ListTile {
    #[inline]
    fn overrides_mut(&mut self) -> &mut ListTileOverrides {
        Rc::make_mut(self.overrides.get_or_insert_with(Default::default))
    }
    /// An empty `ListTile` — `enabled: true`, every other property falling
    /// through to its M3 default or theme override.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the leading slot (typically an icon or avatar).
    #[must_use]
    pub fn leading(mut self, leading: impl IntoView) -> Self {
        self.leading = Some(BoxedView::new(leading.into_view()));
        self
    }

    /// Sets the title slot (typically `Text`).
    #[must_use]
    pub fn title(mut self, title: impl IntoView) -> Self {
        self.title = Some(BoxedView::new(title.into_view()));
        self
    }

    /// Sets the subtitle slot (typically `Text`).
    #[must_use]
    pub fn subtitle(mut self, subtitle: impl IntoView) -> Self {
        self.subtitle = Some(BoxedView::new(subtitle.into_view()));
        self
    }

    /// Sets the trailing slot (typically an icon or metadata).
    #[must_use]
    pub fn trailing(mut self, trailing: impl IntoView) -> Self {
        self.trailing = Some(BoxedView::new(trailing.into_view()));
        self
    }

    /// Marks this tile as displaying three lines of text. An
    /// explicit flag, never a subtitle-line-count heuristic — see the module
    /// docs. Only meaningful with [`ListTile::subtitle`] set.
    ///
    /// Stored as `Option<bool>` internally (this setter still takes a plain
    /// `bool`) so an explicit `false` here can still be overridden by a
    /// theme-level `Some(true)` — mirroring [`ListTile::dense`]'s identical
    /// widget → theme → default cascade rather than special-casing this one
    /// field to always win.
    #[must_use]
    pub fn is_three_line(mut self, is_three_line: bool) -> Self {
        self.overrides_mut().is_three_line = Some(is_three_line);
        self
    }

    /// Switches between the dense and non-dense tile-height tables — see
    /// `default_tile_height`.
    #[must_use]
    pub fn dense(mut self, dense: bool) -> Self {
        self.overrides_mut().dense = Some(dense);
        self
    }

    /// Overrides the tile's shape (its `InkWell` clip and background fill).
    #[must_use]
    pub fn shape(mut self, shape: MaterialShape) -> Self {
        self.overrides_mut().shape = Some(shape);
        self
    }

    /// Overrides the icon/text color used when [`ListTile::selected`] is
    /// `true`. Defaults to `ColorScheme.primary`.
    #[must_use]
    pub fn selected_color(mut self, color: Color) -> Self {
        self.overrides_mut().selected_color = Some(color);
        self
    }

    /// Overrides the default `leading`/`trailing` icon color. Defaults to
    /// `ColorScheme.onSurfaceVariant`.
    #[must_use]
    pub fn icon_color(mut self, color: Color) -> Self {
        self.overrides_mut().icon_color = Some(color);
        self
    }

    /// Overrides the default `title`/`subtitle`/`leading`/`trailing` text
    /// color. `None` (the default) leaves each slot's own baked-in default
    /// color untouched.
    #[must_use]
    pub fn text_color(mut self, color: Color) -> Self {
        self.overrides_mut().text_color = Some(color);
        self
    }

    /// Overrides the title's text style verbatim.
    #[must_use]
    pub fn title_text_style(mut self, style: TextStyle) -> Self {
        self.overrides_mut().title_text_style = Some(style);
        self
    }

    /// Overrides the subtitle's text style verbatim.
    #[must_use]
    pub fn subtitle_text_style(mut self, style: TextStyle) -> Self {
        self.overrides_mut().subtitle_text_style = Some(style);
        self
    }

    /// Overrides the leading/trailing slots' text style verbatim.
    #[must_use]
    pub fn leading_and_trailing_text_style(mut self, style: TextStyle) -> Self {
        self.overrides_mut().leading_and_trailing_text_style = Some(style);
        self
    }

    /// Overrides the tile's internal content padding. Defaults to
    /// `left: 16.0, right: 24.0`.
    #[must_use]
    pub fn content_padding(mut self, padding: EdgeInsets) -> Self {
        self.overrides_mut().content_padding = Some(padding);
        self
    }

    /// Whether this tile responds to interaction. When `false`, `on_tap` is
    /// inoperative and every color resolves through the disabled branch.
    /// Defaults to `true`.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    /// Sets the whole-tile tap handler, wired through an [`InkWell`].
    /// Inoperative while [`ListTile::enabled`] is `false`.
    #[must_use]
    #[track_caller]
    pub fn on_tap<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>) -> R + 'static,
    ) -> Self {
        self.on_tap = Some(event_callback(callback));
        self
    }

    /// Marks this tile as selected — recolors icons/text to
    /// [`ListTile::selected_color`]. Defaults to `false`.
    #[must_use]
    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// Makes this tile one option of a list the user selects from: assistive
    /// technology reads it as an option, selected or not, as
    /// [`ListTile::selected`] says. Defaults to `false`, where `selected` only
    /// recolors the tile.
    ///
    /// Put selectable tiles in a list announced as one (a
    /// `Semantics::new().role(SemanticsRole::ListBox)` around them): an option
    /// belongs to a list box.
    #[must_use]
    pub fn selectable(mut self, selectable: bool) -> Self {
        self.selectable = selectable;
        self
    }

    /// Overrides the background color used when [`ListTile::selected`] is
    /// `false`. Defaults to `Colors.transparent`.
    #[must_use]
    pub fn tile_color(mut self, color: Color) -> Self {
        self.overrides_mut().tile_color = Some(color);
        self
    }

    /// Overrides the background color used when [`ListTile::selected`] is
    /// `true`. Defaults to `Colors.transparent`.
    #[must_use]
    pub fn selected_tile_color(mut self, color: Color) -> Self {
        self.overrides_mut().selected_tile_color = Some(color);
        self
    }

    /// Overrides the gap between the leading/trailing slots and the title
    /// column. Defaults to `16.0`.
    #[must_use]
    pub fn horizontal_title_gap(mut self, gap: f64) -> Self {
        self.overrides_mut().horizontal_title_gap = Some(gap);
        self
    }

    /// Overrides the minimum padding above/below the title/subtitle column.
    /// Defaults to `8.0`.
    #[must_use]
    pub fn min_vertical_padding(mut self, padding: f64) -> Self {
        self.overrides_mut().min_vertical_padding = Some(padding);
        self
    }

    /// Overrides the minimum width reserved for [`ListTile::leading`].
    /// Defaults to `24.0`.
    #[must_use]
    pub fn min_leading_width(mut self, width: f64) -> Self {
        self.overrides_mut().min_leading_width = Some(width);
        self
    }

    /// Overrides the tile's minimum height. `None` (the default) falls
    /// through to the one/two/three-line table — see `default_tile_height`.
    #[must_use]
    pub fn min_tile_height(mut self, height: f64) -> Self {
        self.overrides_mut().min_tile_height = Some(height);
        self
    }
}

/// [`ListTile`]'s theme-resolved geometry/color/style — see [`resolve_style`]'s
/// doc comment for the widget → theme → default cascade.
struct ResolvedListTileStyle {
    tile_color: Color,
    icon_color: Color,
    shape: MaterialShape,
    title_style: TextStyle,
    subtitle_style: TextStyle,
    leading_and_trailing_style: TextStyle,
    content_padding: EdgeInsets,
    horizontal_title_gap: f64,
    min_vertical_padding: f64,
    min_leading_width: f64,
    tile_height: f64,
}

/// Resolves the `disabled > selected > enabled` color precedence — see the
/// module docs' "State-color cascade" section
/// for why this is a direct `if`/`else if`/`else`, not a
/// `WidgetStateProperty`.
fn resolve_content_color(
    enabled: bool,
    selected: bool,
    selected_color: Option<Color>,
    enabled_color: Option<Color>,
    disabled_fallback: Color,
) -> Option<Color> {
    if !enabled {
        Some(disabled_fallback)
    } else if selected {
        selected_color
    } else {
        enabled_color
    }
}

/// Resolve `ListTile`'s M3 defaults through the widget → theme → default
/// cascade — see the module docs' token table and "State-color cascade"
/// section.
fn resolve_style(
    colors: &ColorScheme,
    text_theme: &TextTheme,
    tile_theme: Option<&ListTileThemeData>,
    view: &ListTile,
    direction: TextDirection,
) -> ResolvedListTileStyle {
    let ov = view.overrides.as_deref();
    let disabled_content = colors.on_surface.with_opacity(DISABLED_CONTENT_OPACITY);

    let is_dense = ov
        .and_then(|o| o.dense)
        .or_else(|| tile_theme.and_then(|t| t.dense))
        .unwrap_or(false);

    // The selected-color cascade is shared by icon and text resolution —
    // Both the icon and text color resolution pass the SAME
    // `selectedColor` chain.
    let selected_color = ov
        .and_then(|o| o.selected_color)
        .or_else(|| tile_theme.and_then(|t| t.selected_color))
        .unwrap_or(colors.primary);

    let icon_color = resolve_content_color(
        view.enabled,
        view.selected,
        Some(selected_color),
        ov.and_then(|o| o.icon_color)
            .or_else(|| tile_theme.and_then(|t| t.icon_color)),
        disabled_content,
    )
    .unwrap_or(colors.on_surface_variant);

    // Unlike `icon_color`, the enabled/not-selected branch stays `None` when
    // no override is set: each text style below already carries its own
    // baked-in M3 color (`onSurface`/`onSurfaceVariant`), and `None` means
    // "don't touch it" — see [`ListTile`]'s docs.
    let text_color = resolve_content_color(
        view.enabled,
        view.selected,
        Some(selected_color),
        ov.and_then(|o| o.text_color)
            .or_else(|| tile_theme.and_then(|t| t.text_color)),
        disabled_content,
    );

    let title_style = ov
        .and_then(|o| o.title_text_style.clone())
        .or_else(|| tile_theme.and_then(|t| t.title_text_style.clone()))
        .unwrap_or_else(|| {
            text_theme
                .body_large
                .clone()
                .unwrap_or_default()
                .with_color(colors.on_surface)
        });
    let title_style = match text_color {
        Some(color) => title_style.with_color(color),
        None => title_style,
    };
    // Dense layout clamps the font size to 13.0; the non-dense branch
    // intentionally leaves the current value alone rather than resetting
    // `font_size` to `None`.
    let title_style = if is_dense {
        title_style.with_font_size(13.0)
    } else {
        title_style
    };

    let subtitle_style = ov
        .and_then(|o| o.subtitle_text_style.clone())
        .or_else(|| tile_theme.and_then(|t| t.subtitle_text_style.clone()))
        .unwrap_or_else(|| {
            text_theme
                .body_medium
                .clone()
                .unwrap_or_default()
                .with_color(colors.on_surface_variant)
        });
    let subtitle_style = match text_color {
        Some(color) => subtitle_style.with_color(color),
        None => subtitle_style,
    };
    // Dense layout clamps the font size to 12.0 — see `title_style`'s
    // identical clamp above for the "leave alone" semantics.
    let subtitle_style = if is_dense {
        subtitle_style.with_font_size(12.0)
    } else {
        subtitle_style
    };

    let leading_and_trailing_style = ov
        .and_then(|o| o.leading_and_trailing_text_style.clone())
        .or_else(|| tile_theme.and_then(|t| t.leading_and_trailing_text_style.clone()))
        .unwrap_or_else(|| {
            text_theme
                .label_small
                .clone()
                .unwrap_or_default()
                .with_color(colors.on_surface_variant)
        });
    let leading_and_trailing_style = match text_color {
        Some(color) => leading_and_trailing_style.with_color(color),
        None => leading_and_trailing_style,
    };

    // `backgroundColor`/`selectedBackgroundColor` both fall through to the
    // SAME `defaults.tileColor` (`Colors.transparent`) — there is no
    // separate "default selected tile color" constant.
    let background_color = ov
        .and_then(|o| o.tile_color)
        .or_else(|| tile_theme.and_then(|t| t.tile_color))
        .unwrap_or(Color::TRANSPARENT);
    let selected_background_color = ov
        .and_then(|o| o.selected_tile_color)
        .or_else(|| tile_theme.and_then(|t| t.selected_tile_color))
        .unwrap_or(Color::TRANSPARENT);
    let tile_color = if view.selected {
        selected_background_color
    } else {
        background_color
    };

    let shape = ov
        .and_then(|o| o.shape)
        .or_else(|| tile_theme.and_then(|t| t.shape))
        .unwrap_or_default();

    let content_padding = ov
        .and_then(|o| o.content_padding)
        .or_else(|| tile_theme.and_then(|t| t.content_padding))
        .unwrap_or_else(|| {
            horizontal_insets(CONTENT_PADDING_START, CONTENT_PADDING_END, direction)
        });

    let horizontal_title_gap = ov
        .and_then(|o| o.horizontal_title_gap)
        .or_else(|| tile_theme.and_then(|t| t.horizontal_title_gap))
        .unwrap_or(HORIZONTAL_TITLE_GAP);
    let min_vertical_padding = ov
        .and_then(|o| o.min_vertical_padding)
        .or_else(|| tile_theme.and_then(|t| t.min_vertical_padding))
        .unwrap_or(MIN_VERTICAL_PADDING);
    let min_leading_width = ov
        .and_then(|o| o.min_leading_width)
        .or_else(|| tile_theme.and_then(|t| t.min_leading_width))
        .unwrap_or(MIN_LEADING_WIDTH);

    // `isThreeLine ?? tileTheme.isThreeLine ?? false` — the same
    // widget → theme → default cascade `dense` uses just above, now that
    // `ListTile::is_three_line` is `Option<bool>` too: an explicit
    // widget-level `false` short-circuits the cascade and wins over a
    // theme-level `true`.
    let is_three_line = ov
        .and_then(|o| o.is_three_line)
        .or_else(|| tile_theme.and_then(|t| t.is_three_line))
        .unwrap_or(false);
    let tile_height = ov
        .and_then(|o| o.min_tile_height)
        .or_else(|| tile_theme.and_then(|t| t.min_tile_height))
        .unwrap_or_else(|| default_tile_height(is_three_line, view.subtitle.is_some(), is_dense));

    ResolvedListTileStyle {
        tile_color,
        icon_color,
        shape,
        title_style,
        subtitle_style,
        leading_and_trailing_style,
        content_padding,
        horizontal_title_gap,
        min_vertical_padding,
        min_leading_width,
        tile_height,
    }
}

/// Composes the `leading`/title-column/`trailing` row — see [`ListTile`]'s
/// "Scope" section for how this stands in for `_RenderListTile`.
fn build_content_row(view: &ListTile, resolved: &ResolvedListTileStyle) -> impl View + Clone {
    let gap = SizedBox::width(resolved.horizontal_title_gap);
    let side_style = &resolved.leading_and_trailing_style;
    let leading = view.leading.clone().map(|leading| {
        let constraints = BoxConstraints::new(
            resolved.min_leading_width,
            f64::INFINITY,
            0.0,
            f64::INFINITY,
        );
        let leading = ConstrainedBox::new(constraints)
            .child(DefaultTextStyle::new(side_style.clone(), leading));
        [leading.boxed(), gap.clone().boxed()]
    });
    let trailing = view.trailing.clone().map(|trailing| {
        let trailing = DefaultTextStyle::new(side_style.clone(), trailing);
        [gap.boxed(), trailing.boxed()]
    });
    let title = view
        .title
        .clone()
        .unwrap_or_else(|| SizedBox::shrink().boxed());
    let subtitle = view
        .subtitle
        .clone()
        .map(|subtitle| DefaultTextStyle::new(resolved.subtitle_style.clone(), subtitle));
    let words = Column::new((
        DefaultTextStyle::new(resolved.title_style.clone(), title),
        subtitle,
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .main_axis_size(MainAxisSize::Min);

    Row::new((
        leading,
        Expanded::new(
            Padding::new(EdgeInsets::symmetric(resolved.min_vertical_padding, 0.0)).child(words),
        ),
        trailing,
    ))
    .cross_axis_alignment(CrossAxisAlignment::Center)
}

impl StatelessView for ListTile {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        debug_assert!(
            self.overrides.as_ref().and_then(|o| o.is_three_line) != Some(true)
                || self.subtitle.is_some(),
            "ListTile::is_three_line(true) requires ListTile::subtitle to be set"
        );

        let direction = Directionality::maybe_of(ctx).unwrap_or(TextDirection::Ltr);
        let resolved = Theme::of_fields(ctx, |fields| {
            resolve_style(
                fields.get(ThemeData::FIELD_COLOR_SCHEME),
                fields.get(ThemeData::FIELD_TEXT_THEME),
                fields.get(ThemeData::FIELD_LIST_TILE_THEME).as_ref(),
                self,
                direction,
            )
        });

        // An `IconTheme.merge` over the ambient theme,
        // not a replacement: only `color` is overridden, every other field
        // (`size`, `opacity`, …) passes the enclosing `IconTheme::of`
        // through unchanged. `IconThemeData::default().color(..)`
        // would instead blank every other
        // field back to `None`, discarding an ambient `size` override an
        // app-level `IconTheme` set above this tile.
        let ambient_icon_theme = IconTheme::of(ctx);
        let content = SafeArea::new(IconTheme::new(
            ambient_icon_theme.color(resolved.icon_color),
            build_content_row(self, &resolved),
        ))
        .top(false)
        .bottom(false)
        .minimum(resolved.content_padding);

        // A selectable tile is an option, the role ARIA gives a selection, and
        // keeps it whether or not it is selected; any other tile declares no
        // selection (its `selected` only recolors it), so a tappable one is a
        // button and a tile merged into a radio or check box adds no state
        // those roles do not carry. The well's node carries the description
        // and the tile's switch: a tile without a handler is enabled or not as
        // the tile says, and the node stays put when the handler comes or goes.
        //
        // A plain tile (no handler, not selectable) declares nothing while
        // enabled, so its text folds into the node above it, and an enabled
        // tile that declares a role joins the annotation above it, as
        // Flutter's non-container `Semantics(button:, selected:, enabled:)`
        // around the tile does (flutter/flutter@3.50.1
        // `packages/flutter/lib/src/material/list_tile.dart:995`). Disabled,
        // it is a node of its own that says so: Flutter folds `enabled: false`
        // upward too, which would say an enclosing list or row is disabled.
        let role = if self.selectable {
            Some(SemanticsRole::ListBoxOption)
        } else if self.on_tap.is_some() {
            Some(SemanticsRole::Button)
        } else if !self.enabled {
            Some(SemanticsRole::None)
        } else {
            None
        };

        let mut ink_well = InkWell::new()
            .child(content)
            .shape(resolved.shape)
            .enabled(self.enabled);
        if let Some(role) = role {
            let mut description = if self.enabled {
                Description::new(role)
            } else {
                Description::container(role)
            };
            if self.selectable {
                description = description.selected(self.selected);
            }
            ink_well = ink_well.description(description);
        }
        if let Some(on_tap) = self.on_tap.clone() {
            ink_well = ink_well.press(Some(BoundPress::from(on_tap)));
        }

        let tile_constraints =
            BoxConstraints::new(0.0, f64::INFINITY, resolved.tile_height, f64::INFINITY);

        ConstrainedBox::new(tile_constraints).child(
            Material::new()
                .color(resolved.tile_color)
                .shape(resolved.shape)
                .child(ink_well),
        )
    }
}
