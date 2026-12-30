//! [`AppBar`] — a Material app bar: a leading/title/actions toolbar on a
//! [`Material`] surface.

use flui_sdk::foundation::CreationSite;
use flui_sdk::geometry::{EdgeInsets, Size};
use flui_sdk::painting::AlignmentDirectional;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::{TextOverflow, TextStyle};
use flui_sdk::platform::SystemUiOverlayStyle;
use flui_sdk::rendering::BoxConstraints;
use flui_sdk::rendering::objects::{CrossAxisAlignment, MainAxisAlignment};
use flui_sdk::semantics::HeadingLevel;
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{
    Align, AnnotatedRegion, Center, Column, ConstrainedBox, DefaultTextLimits, DefaultTextStyle,
    Expanded, Flexible, Icon, IconData, IconTheme, IconThemeData, Padding, PageHandle, Positioned,
    PreferredSizeView, Row, SafeArea, Semantics, SizedBox, Spacer, Stack, WidgetsLocalizations,
};

use crate::ambient_strings::localized;
use crate::back_button::BackButton;
use crate::drawer::DrawerHandle;
use crate::icon_button::IconButton;
use crate::material::Material;
use crate::scaffold::ScaffoldScope;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// The default toolbar height in logical pixels.
pub const DEFAULT_TOOLBAR_HEIGHT: f64 = 56.0;

/// The leading slot's fixed width — the toolbar height, "so the leading
/// button is square". No `leading_width`/`AppBarTheme` override exists yet in
/// this crate (see [`AppBar`]'s docs' deferred list), so this constant is the only
/// width the slot ever takes.
const LEADING_WIDTH: f64 = DEFAULT_TOOLBAR_HEIGHT;

/// The room on each side of the title, Flutter's `NavigationToolbar.kMiddleSpacing`
/// (3.50.2, `widgets/navigation_toolbar.dart:39`).
const TITLE_SPACING: f64 = 16.0;

/// A Material app bar: a `leading` / `title` / `actions` toolbar painted on a
/// [`Material`] surface, sized to [`toolbar_height`](Self::toolbar_height) and
/// self-padded against the top safe-area inset.
///
/// See [`AppBar`]'s docs for the implemented subset, the "consumes the top
/// inset itself" contract, and the deferred list.
///
/// # Examples
///
/// ```rust
/// use flui_material::AppBar;
/// use flui_sdk::widgets::Text;
///
/// let _bar = AppBar::new().title(Text::new("FLUI")).toolbar_height(64.0);
/// ```
///
/// # Implemented subset
///
/// `leading`, `title`, `actions`, `toolbar_height`, `bottom`,
/// `background_color`, `foreground_color`, `elevation`, and the M3 token
/// defaults: `background_color` falls back to `ColorScheme.surface`,
/// `foreground_color` to `ColorScheme.on_surface`, `elevation` to `0.0`, and
/// the title's text style to `TextTheme.title_large` (recolored to the
/// resolved foreground).
///
/// ## The app bar consumes the top inset itself
///
/// The app bar wraps its toolbar in a top-only `SafeArea` — it pads itself
/// against `MediaQuery`'s top padding, rather than a parent adding that
/// padding on its behalf. This is unconditional (no `primary` toggle yet —
/// every `AppBar` behaves as a primary one), via
/// [`flui_sdk::widgets::SafeArea`]. A consequence: a standalone `AppBar`
/// (mounted with no `Scaffold` at all, just a `MediaQuery` ancestor) already
/// reserves the status-bar inset on its own.
///
/// ## Title alignment: a platform switch, narrowed
///
/// The Material spec centers the title on iOS/macOS with fewer than two
/// actions and start-aligns it elsewhere. FLUI's desktop targets are Linux and
/// Win32 — both start-aligned — so this crate always start-aligns the
/// title, at the start edge of the ambient `Directionality` (no
/// `center_title` override, no navigation-toolbar-style toggle yet).
/// **Named limitation**: the centered macOS behavior waits for a
/// platform-adaptive seam; today every platform gets the
/// Android/Linux/Windows answer.
///
/// ## A long or a large title
///
/// The title's text takes one line and ends at an ellipsis where the room ends, and it grows with the
/// user's text size as far as that line stands within the toolbar, whose height is fixed, where the
/// system answers each size by itself as well as where one factor scales them all: with the
/// default style and height, to twice its size. Flutter stops a title at 1.34 whatever the bar
/// (`flutter/flutter@ae9b586 packages/flutter/lib/src/material/app_bar.dart:44`). A `Text` that names its own limits
/// keeps them.
///
/// ## `bottom`: a fixed-height slot below the toolbar
///
/// [`AppBar::bottom`] accepts anything implementing [`PreferredSizeView`]
/// (typically a [`crate::TabBar`]) and mounts it directly beneath the
/// toolbar, inside the same [`SafeArea`]. The shape is a `Column` with
/// `MainAxisAlignment::SpaceBetween` whose first child is the toolbar wrapped
/// in a flexible `ConstrainedBox` (max height `toolbar_height`) and whose
/// second is `bottom` itself, unwrapped. The whole `Column` is forced to
/// `toolbar_height + bottom.preferred_size().height` via an outer
/// [`SizedBox`] (see [`AppBar::preferred_size`] below), then handed to the
/// same top-inset-consuming `SafeArea` the toolbar alone already used.
///
/// **Why the toolbar flexes and `bottom` does not**: `Flexible` (not
/// `Expanded`) with a *loose* fit means the toolbar happily shrinks below
/// `toolbar_height` when the `Column`'s own available height falls short of
/// `toolbar_height + bottom_height` (a caller-imposed cap tighter than this
/// bar's own preferred size, or a `SafeArea` top inset large enough to eat
/// into it) — `bottom` is the `Column`'s other, non-flexible child, so it
/// always gets its own natural height first and the toolbar absorbs the
/// shortfall. This ensures a `TabBar` mounted as `bottom` never gets silently
/// clipped by a tight parent while the toolbar above it holds its full
/// height.
///
/// [`Scaffold::app_bar`](crate::Scaffold::app_bar)'s own cap math
/// (`max_height = view.app_bar_preferred_height + media_query.padding.top`)
/// is unaffected by `bottom`: `app_bar_preferred_height` already snapshots
/// [`AppBar::preferred_size`]'s `toolbar_height + bottom_height` sum at
/// `Scaffold::app_bar`-builder time (see that method's own doc comment for
/// why the snapshot, not a live re-consult), so the cap this crate hands
/// back down already has exactly enough room for both slots plus the top
/// inset — the `Flexible` shrink path above only fires when a caller
/// deliberately imposes something tighter than that (or mounts `AppBar`
/// standalone, with no `Scaffold` reserving room for it at all).
///
/// **Deferred, and named** (this `bottom` slot specifically): `bottomOpacity`
/// (fading `bottom` as a sliver app bar scrolls toward its collapsed state —
/// no scrolled-under/sliver-collapse support here to drive it) and a
/// `Scaffold`-side bottom-height re-consult on data change (see
/// [`PreferredSizeView`]'s own limitation note — this whole crate
/// resolves it once, at `.bottom(...)`/`.app_bar(...)` builder time).
///
/// ## Deferred, and named
///
/// - `center_title` / a full navigation-toolbar layout — the title area here
///   is a plain `Expanded` + `Align(center_start)`, not an overflow-aware
///   middle-widget layout.
/// - Scrolled-under styling: not built. `ScrollListener` reports the scroll
///   of the body under the bar.
/// - `flexibleSpace` — stacked behind the toolbar+bottom; no consumer or
///   support for it here yet.
///
/// ## The icons of the status bar
///
/// The bar names the [`SystemUiOverlayStyle`] that is seen on its background; an
/// [`AnnotatedRegion`] of the same type inside it, over the middle of its top edge, goes before it.
///
/// ## Shadow
///
/// The M3 bar casts no shadow at any elevation: its default
/// [`shadow_color`](Self::shadow_color) is transparent. An
/// `AppBar::new().elevation(4.0)` shows one once it names a color.
///
/// ## Implied buttons: the drawer's, else the way back
///
/// When `leading` is unset and `automatically_imply_leading` is set, the bar
/// shows a menu button that opens the drawer of the enclosing
/// [`Scaffold`](crate::Scaffold), if it has one, else a back button if the
/// enclosing route can be dismissed. A bar with no actions shows the same
/// button at its end for the scaffold's end drawer, unless
/// [`automatically_imply_actions`](Self::automatically_imply_actions) is
/// unset. `resolve_leading` asks the route this `AppBar` is on: a
/// [`PageHandle`] above it that reports [`PageHandle::can_pop`] (Flutter's
/// `ModalRoute.impliesAppBarDismissal`) implies a [`crate::BackButton`]. The
/// answer is per route, so a covered page's own app bar at the bottom of the
/// stack shows none, and it follows the stack: the route's entry rebuilds
/// when a route is added or removed below it. **Named limitation:** always a
/// back button, never a close button (no fullscreen-dialog support to pick
/// that branch).
///
/// ## The leading slot is a fixed `LEADING_WIDTH`, not the leading widget's own intrinsic size
///
/// Whatever `leading` resolves to (explicit or implied) is wrapped in a
/// `ConstrainedBox` with a tight `LEADING_WIDTH` around a `Center` before it
/// reaches the toolbar `Row` (`LEADING_WIDTH` equals the toolbar height, "so
/// the leading button is square"). The `Center` wrap is unconditional
/// (harmless for any leading widget that already fills its own bounds).
/// **Without this wrap**, a bare 40×40 `IconButton` (this crate's M3
/// minimum size) would collapse the slot to 40px wide in the `Row` instead of
/// the M3-specified 56px — `LEADING_WIDTH`'s `ConstrainedBox` is what prevents
/// that. No `leading_width`/`AppBarTheme` override exists yet (named
/// deferral), so `LEADING_WIDTH` is the only width this slot ever takes.
#[derive(Clone, StatelessView)]
pub struct AppBar {
    leading: Option<BoxedView>,
    automatically_imply_leading: bool,
    automatically_imply_actions: bool,
    title: Option<BoxedView>,
    title_spacing: f64,
    actions: Vec<BoxedView>,
    toolbar_height: f64,
    background_color: Option<Color>,
    foreground_color: Option<Color>,
    elevation: Option<f64>,
    shadow_color: Option<Color>,
    system_overlay_style: Option<SystemUiOverlayStyle>,
    bottom: Option<BoxedView>,
    /// A widget painted behind the toolbar and above this bar's own
    /// [`Material`] — the flexible-space slot. Inert at the
    /// bar's own preferred size; it earns its name inside a `SliverAppBar`,
    /// where the bar's box expands and collapses around it.
    flexible_space: Option<BoxedView>,
    /// `bottom`'s [`preferred_size`](PreferredSizeView::preferred_size)
    /// height, snapshotted at [`Self::bottom`]-builder time — see that
    /// method's doc comment and [`PreferredSizeView`]'s own "Named
    /// divergence" note on why this crate resolves it once rather than
    /// re-consulting it later.
    bottom_preferred_height: f64,
    #[view(site)]
    site: CreationSite,
}

impl AppBar {
    /// An `AppBar` with no leading/title/actions, the default toolbar height
    /// ([`DEFAULT_TOOLBAR_HEIGHT`]), `automatically_imply_leading: true`, and
    /// every color/elevation left to the M3 theme defaults.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            leading: None,
            automatically_imply_leading: true,
            automatically_imply_actions: true,
            title: None,
            title_spacing: TITLE_SPACING,
            actions: Vec::new(),
            toolbar_height: DEFAULT_TOOLBAR_HEIGHT,
            background_color: None,
            foreground_color: None,
            elevation: None,
            shadow_color: None,
            system_overlay_style: None,
            bottom: None,
            flexible_space: None,
            bottom_preferred_height: 0.0,
            site: CreationSite::here(),
        }
    }

    /// Sets the widget in the leading slot (before the title), overriding
    /// any implied leading — see [`Self::automatically_imply_leading`].
    #[must_use]
    pub fn leading(mut self, leading: impl IntoView) -> Self {
        self.leading = Some(leading.into_view().boxed());
        self
    }

    /// Whether the bar puts a button of its own into the leading slot when
    /// [`Self::leading`] is unset: the scaffold's drawer button, else a
    /// [`crate::BackButton`] on a route that can pop
    /// ([`PageHandle::can_pop`]). Defaults to `true`. See [`AppBar`]'s
    /// "Implied buttons" section.
    #[must_use]
    pub fn automatically_imply_leading(mut self, automatically_imply_leading: bool) -> Self {
        self.automatically_imply_leading = automatically_imply_leading;
        self
    }

    /// Whether a bar with no [`actions`](Self::actions) shows a button for the
    /// scaffold's end drawer. Defaults to `true`.
    #[must_use]
    pub fn automatically_imply_actions(mut self, automatically_imply_actions: bool) -> Self {
        self.automatically_imply_actions = automatically_imply_actions;
        self
    }

    /// Sets the title widget, start-aligned in the space between `leading`
    /// and `actions` — see [`AppBar`]'s `centerTitle` note.
    #[must_use]
    pub fn title(mut self, title: impl IntoView) -> Self {
        self.title = Some(title.into_view().boxed());
        self
    }

    /// The room before and after the title, between it and the leading slot, the
    /// actions or the bar's own edge. 16 by default; `0.0` lets the title, such as a
    /// search field, fill the space. A spacing that is not finite or is negative is
    /// the default.
    #[must_use]
    pub fn title_spacing(mut self, spacing: f64) -> Self {
        self.title_spacing = if spacing.is_finite() && spacing >= 0.0 {
            spacing
        } else {
            TITLE_SPACING
        };
        self
    }

    /// Sets the trailing action widgets, laid out in a row after the title.
    #[must_use]
    pub fn actions(mut self, actions: Vec<BoxedView>) -> Self {
        self.actions = actions;
        self
    }

    /// Sets the toolbar's height. Defaults to [`DEFAULT_TOOLBAR_HEIGHT`].
    #[must_use]
    pub fn toolbar_height(mut self, toolbar_height: f64) -> Self {
        self.toolbar_height = if toolbar_height.is_finite() && toolbar_height >= 0.0 {
            toolbar_height
        } else {
            DEFAULT_TOOLBAR_HEIGHT
        };
        self
    }

    /// Overrides the surface color. Defaults to `ColorScheme.surface`.
    #[must_use]
    pub fn background_color(mut self, color: Color) -> Self {
        self.background_color = Some(color);
        self
    }

    /// Overrides the icon/title color. Defaults to `ColorScheme.on_surface`.
    #[must_use]
    pub fn foreground_color(mut self, color: Color) -> Self {
        self.foreground_color = Some(color);
        self
    }

    /// Overrides the `Material` elevation. Defaults to `0.0`.
    #[must_use]
    pub fn elevation(mut self, elevation: f64) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// Overrides the color of the shadow the elevation casts. Defaults to
    /// transparent: the M3 bar casts no shadow at any elevation.
    #[must_use]
    pub fn shadow_color(mut self, color: Color) -> Self {
        self.shadow_color = Some(color);
        self
    }

    /// Sets the icons of the status bar over this bar. By default they are those seen on its
    /// background, and a background one sees through is read over the theme's surface: name them
    /// where a picture lies under the bar or in its flexible space.
    #[must_use]
    pub fn system_overlay_style(mut self, style: SystemUiOverlayStyle) -> Self {
        self.system_overlay_style = Some(style);
        self
    }

    /// Sets a slot rendered directly below the toolbar (typically a
    /// [`crate::TabBar`]) — see [`AppBar`]'s `bottom` section for the
    /// exact Flexible-toolbar/fixed-`bottom` layout this composes and why
    /// the toolbar (not `bottom`) is what shrinks under a height shortfall.
    ///
    /// `bottom`'s [`preferred_size`](PreferredSizeView::preferred_size) is
    /// resolved once, here, and its height captured — matching
    /// [`crate::Scaffold::app_bar`]'s identical snapshot-at-builder-time
    /// contract, for the same reason (see that method's doc comment).
    #[must_use]
    pub fn bottom(mut self, bottom: impl PreferredSizeView) -> Self {
        let height = bottom.preferred_size().height;
        self.bottom_preferred_height = if height.is_finite() && height >= 0.0 {
            height
        } else {
            0.0
        };
        self.bottom = Some(bottom.boxed());
        self
    }

    /// Sets the widget painted behind the toolbar, above this bar's own
    /// [`Material`]. Mostly useful
    /// through `SliverAppBar`, where the bar's box expands around it.
    #[must_use]
    pub fn flexible_space(mut self, flexible_space: impl IntoView) -> Self {
        self.flexible_space = Some(flexible_space.into_view().boxed());
        self
    }
}

impl Default for AppBar {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for AppBar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppBar")
            .field("has_leading", &self.leading.is_some())
            .field(
                "automatically_imply_leading",
                &self.automatically_imply_leading,
            )
            .field(
                "automatically_imply_actions",
                &self.automatically_imply_actions,
            )
            .field("has_title", &self.title.is_some())
            .field("action_count", &self.actions.len())
            .field("toolbar_height", &self.toolbar_height)
            .field("has_bottom", &self.bottom.is_some())
            .finish_non_exhaustive()
    }
}

/// [`AppBar`]'s theme-resolved colors and text styles — the M3 defaults
/// applied to the caller's overrides, then coalesced. Factored out of [`AppBar::build`] so the
/// resolution itself (a pure function of a [`ThemeData`] and the four
/// override fields) is directly unit-testable without mounting a widget
/// tree — see this module's tests.
struct ResolvedAppBarStyle {
    background_color: Color,
    foreground_color: Color,
    elevation: f64,
    shadow_color: Color,
    /// The **toolbar-wide** ambient text style. Always the M3 default recolored
    /// to `foreground_color`; FLUI has no toolbar-text-style widget/theme
    /// override slot yet (named deferral — nothing reads one). [`AppBar::build`]
    /// wraps the WHOLE toolbar in this, so a bare `Text` in `leading`/`actions`
    /// gets a sane ambient style — this must stay independent of
    /// [`title_style`](Self::title_style) below, or a themed title style
    /// leaks into every other toolbar child (the bug this split fixes).
    toolbar_text_style: TextStyle,
    /// The **title-only** text style: the widget's own, else the theme's, else
    /// the M3 default recolored to the foreground color.
    /// [`AppBar::build`] wraps ONLY `self.title` in this, never the toolbar
    /// at large — it styles the title widget specifically, not
    /// `leading`/`actions`.
    ///
    /// A **verbatim** theme-tier value, not recolored, when
    /// `app_bar_theme.title_text_style` is set: only the default tier gets
    /// recolored to the resolved `foreground_color`, because a theme-supplied
    /// style already carries its own intended color.
    title_style: TextStyle,
}

/// Resolve `AppBar`'s M3 defaults through the widget → theme → default
/// cascade: `background_color` falls back to `ThemeData.app_bar_theme`'s own
/// `background_color`, then `ColorScheme.surface`; `foreground_color`
/// likewise falls back through `app_bar_theme` to `ColorScheme.on_surface`;
/// `elevation` through `app_bar_theme` to `0.0`. The widget's own value wins
/// over the theme's, which wins over the M3 default.
///
/// `title_style` and `toolbar_text_style` are deliberately DIFFERENT values
/// once a theme configures `title_text_style` — see [`ResolvedAppBarStyle`]'s
/// own doc comment on why collapsing them back into one shared value would
/// leak the title's style onto every other toolbar child.
fn resolve_style(
    theme: &ThemeData,
    background_color: Option<Color>,
    foreground_color: Option<Color>,
    elevation: Option<f64>,
    shadow_color: Option<Color>,
) -> ResolvedAppBarStyle {
    let app_bar_theme = theme.app_bar_theme.as_ref();

    let background_color = background_color
        .or_else(|| app_bar_theme.and_then(|t| t.background_color))
        .unwrap_or(theme.color_scheme.surface);
    let foreground_color = foreground_color
        .or_else(|| app_bar_theme.and_then(|t| t.foreground_color))
        .unwrap_or(theme.color_scheme.on_surface);
    let elevation = match elevation.or_else(|| app_bar_theme.and_then(|t| t.elevation)) {
        Some(v) if v.is_finite() && v >= 0.0 => v,
        _ => 0.0,
    };
    let shadow_color = shadow_color
        .or_else(|| app_bar_theme.and_then(|t| t.shadow_color))
        .unwrap_or(Color::TRANSPARENT);
    let toolbar_text_style = theme
        .text_theme
        .title_large
        .clone()
        .unwrap_or_default()
        .with_color(foreground_color);
    let title_style = app_bar_theme
        .and_then(|t| t.title_text_style.clone())
        .unwrap_or_else(|| toolbar_text_style.clone());

    ResolvedAppBarStyle {
        background_color,
        foreground_color,
        elevation,
        shadow_color,
        toolbar_text_style,
        title_style,
    }
}

/// [`leading_short_circuit`]'s verdict: either the leading slot is already
/// settled with no need to consult a [`PageHandle`] at all, or the
/// caller must look one up. Not `Option<Option<BoxedView>>` — clippy's
/// `option_option` lint rightly rejects that shape as ambiguous; this names
/// the two outcomes instead.
enum LeadingShortCircuit {
    /// Neither the explicit-`leading` nor the `automatically_imply_leading:
    /// false` short-circuit applies: the scaffold's drawer and then the page
    /// say which button there is, if any.
    Imply,
    /// Already resolved: `Some` (the explicit `leading`) or `None`
    /// (suppressed by `automatically_imply_leading: false`).
    Resolved(Option<BoxedView>),
}

/// The two outcomes `resolve_leading` can settle without asking the scaffold
/// or the page: an explicit `leading` always wins, and
/// `automatically_imply_leading: false` always suppresses the implied
/// button. Split out as a pure, `BuildContext`-free function so this half of
/// `resolve_leading`'s logic is unit-testable without a mounted tree; the
/// other half needs a real `BuildContext` and is covered
/// end-to-end by `tests/app_bar.rs`.
fn leading_short_circuit(
    leading: Option<&BoxedView>,
    automatically_imply_leading: bool,
) -> LeadingShortCircuit {
    if let Some(leading) = leading {
        return LeadingShortCircuit::Resolved(Some(leading.clone()));
    }
    if !automatically_imply_leading {
        return LeadingShortCircuit::Resolved(None);
    }
    LeadingShortCircuit::Imply
}

/// Resolves the leading slot: `self.leading` verbatim if set, else a
/// button for the scaffold's drawer or a [`BackButton`] on a route that can
/// pop, when `automatically_imply_leading` is set: see [`AppBar`]'s "Implied
/// buttons" section.
fn resolve_leading(
    leading: Option<&BoxedView>,
    automatically_imply_leading: bool,
    ctx: &dyn BuildContext,
) -> Option<BoxedView> {
    match leading_short_circuit(leading, automatically_imply_leading) {
        LeadingShortCircuit::Resolved(result) => return result,
        LeadingShortCircuit::Imply => {}
    }
    if let Some((drawers, has)) = ScaffoldScope::drawers(ctx)
        && has.start
    {
        let end = false;
        return Some(DrawerButton { drawers, end }.boxed());
    }
    let page = PageHandle::of(ctx)?;
    page.can_pop().then(|| BackButton::new().boxed())
}

/// The button an app bar shows for a drawer of its scaffold.
#[derive(Clone, StatelessView)]
struct DrawerButton {
    drawers: DrawerHandle,
    /// Whether it opens the end drawer.
    end: bool,
}

impl StatelessView for DrawerButton {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        // `menu` in the Material icons font.
        let menu = IconData::new(0xE5D2).with_font_family("Material Icons");
        let label = localized(ctx, WidgetsLocalizations::open_navigation_menu_label);
        let (drawers, end) = (self.drawers.clone(), self.end);
        IconButton::new(Icon::new(menu).semantic_label(label)).on_pressed(move |_ctx| {
            if end {
                drawers.open_end_drawer();
            } else {
                drawers.open_drawer();
            }
        })
    }
}

/// The height of a line whose style names none, for each logical pixel of its size: enough for the
/// fonts systems ship.
const UNNAMED_LINE_HEIGHT: f64 = 1.4;

/// The font size of a title whose style names none: the one a paragraph takes then.
const UNNAMED_FONT_SIZE: f64 = 14.0;

/// The title of an app bar in its style, on one line cut at an ellipsis, whose text grows with the
/// user's text size as far as a line of it stands within the toolbar.
///
/// The bar keeps its height at every size of text, so a larger title would be cut above and below.
/// It is a view of its own because it reads the media query where the title stands: below the bar's
/// `SafeArea`, which took the insets the title has no need to keep clear of.
#[derive(Clone, StatelessView)]
struct ToolbarTitle {
    style: TextStyle,
    toolbar_height: f64,
    title: BoxedView,
}

impl StatelessView for ToolbarTitle {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let line = self.style.font_size().unwrap_or(UNNAMED_FONT_SIZE)
            * self.style.height().unwrap_or(UNNAMED_LINE_HEIGHT);
        let one_line = DefaultTextLimits::new(1, TextOverflow::Ellipsis, self.title.clone());
        let title = DefaultTextStyle::new(self.style.clone(), one_line);
        let Some(mut media) = MediaQuery::maybe_of(ctx) else {
            return title.boxed();
        };
        // A bar lower than the line as authored does not make the title smaller than that.
        let largest = (self.toolbar_height / line).max(1.0);
        if let Ok(limited) = media.text_sizing.at_most(largest) {
            media.text_sizing = limited;
        }
        // Provided at every size, so that the title keeps its state when the text passes the limit.
        MediaQuery::new(media, title).boxed()
    }
}

impl StatelessView for AppBar {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let ResolvedAppBarStyle {
            background_color,
            foreground_color,
            elevation,
            shadow_color,
            toolbar_text_style,
            title_style,
        } = resolve_style(
            &theme,
            self.background_color,
            self.foreground_color,
            self.elevation,
            self.shadow_color,
        );

        let leading = resolve_leading(self.leading.as_ref(), self.automatically_imply_leading, ctx);

        let mut toolbar_children: Vec<BoxedView> = Vec::new();
        if let Some(leading) = &leading {
            // `leading` is wrapped in a `Center` (unconditionally — see the
            // module docs' leading-slot section) then a tight-width
            // `ConstrainedBox`, pinning the slot to a fixed 56px width
            // regardless of the leading widget's own intrinsic size —
            // NOT the 40px `IconButton` minimum size a bare, unwrapped
            // leading would otherwise collapse to in this `Row`.
            let leading_constraints =
                BoxConstraints::new(LEADING_WIDTH, LEADING_WIDTH, 0.0, f64::INFINITY);
            toolbar_children.push(
                ConstrainedBox::new(leading_constraints)
                    .child(Center::new().child(leading.clone()))
                    .boxed(),
            );
        }
        if let Some(title) = &self.title {
            // Always start-aligned, against the ambient `Directionality`'s start
            // edge — see [`AppBar`]'s docs' title-alignment note.
            // `title_style` is scoped to JUST this slot via its own
            // `DefaultTextStyle` — it must NOT reach the toolbar-wide wrap
            // below (which carries `toolbar_text_style` instead), or a
            // themed `title_text_style` would restyle bare `Text` in
            // `leading`/`actions` too. See `ResolvedAppBarStyle`'s doc
            // comment. The title is the screen's top-level heading, so a
            // screen reader can jump to it.
            toolbar_children.push(
                Expanded::new(
                    Padding::new(EdgeInsets::symmetric(0.0, self.title_spacing)).child(
                        Align::new(AlignmentDirectional::CENTER_START).child(
                            Semantics::new()
                                .heading_level(HeadingLevel::H1)
                                .child(ToolbarTitle {
                                    style: title_style,
                                    toolbar_height: self.toolbar_height,
                                    title: title.clone(),
                                }),
                        ),
                    ),
                )
                .boxed(),
            );
        }
        let mut actions = self.actions.clone();
        if actions.is_empty()
            && self.automatically_imply_actions
            && let Some((drawers, has)) = ScaffoldScope::drawers(ctx)
            && has.end
        {
            let end = true;
            actions.push(DrawerButton { drawers, end }.boxed());
        }
        if !actions.is_empty() {
            // The title takes the free space; with none, a gap does, so the
            // actions stay at the end edge.
            if self.title.is_none() {
                toolbar_children.push(Spacer::new().boxed());
            }
            toolbar_children.push(Row::new(actions).boxed());
        }

        let toolbar = Row::new(toolbar_children).cross_axis_alignment(CrossAxisAlignment::Center);

        let themed_toolbar = IconTheme::new(
            IconThemeData::default().color(foreground_color),
            DefaultTextStyle::new(
                toolbar_text_style,
                SizedBox::height(self.toolbar_height).child(toolbar),
            ),
        );

        // With a `bottom` slot, the toolbar+bottom pair replaces the bare
        // toolbar as the thing `SafeArea` pads — see [`AppBar`]'s `bottom`
        // section for exactly why the toolbar is `Flexible` (shrinks under a
        // height shortfall) while `bottom` is not.
        let toolbar_and_bottom: BoxedView = if let Some(bottom) = &self.bottom {
            let flexible_toolbar = Flexible::new(
                ConstrainedBox::new(BoxConstraints {
                    max_height: self.toolbar_height,
                    ..BoxConstraints::UNCONSTRAINED
                })
                .child(themed_toolbar),
            );
            SizedBox::height(self.toolbar_height + self.bottom_preferred_height)
                .child(
                    Column::new(vec![flexible_toolbar.boxed(), bottom.clone()])
                        .main_axis_alignment(MainAxisAlignment::SpaceBetween),
                )
                .boxed()
        } else {
            themed_toolbar.boxed()
        };

        // The app bar pads itself against the top safe-area inset — see the
        // [`AppBar`]'s "consumes the top inset itself" section.
        let safe_toolbar = SafeArea::new(toolbar_and_bottom).bottom(false);

        // The flexible space paints ABOVE this bar's own Material and BELOW
        // the toolbar. Outside that slot order the bar's opaque surface either
        // hides the flexible content or fails to back it.
        let surface_content: BoxedView = match &self.flexible_space {
            Some(flexible_space) => {
                Stack::new((Positioned::fill(flexible_space.clone()), safe_toolbar)).boxed()
            }
            None => safe_toolbar.boxed(),
        };

        // Flutter 3.50.4's `AppBar` names the style by its background too, but reads a transparent
        // one as black; here the surface of the theme shows through it.
        let ground = background_color.blend_over(theme.color_scheme.surface);
        let bar_icons = self.system_overlay_style.unwrap_or(if ground.is_dark() {
            SystemUiOverlayStyle::Light
        } else {
            SystemUiOverlayStyle::Dark
        });
        AnnotatedRegion::new(
            bar_icons,
            Material::new()
                .color(background_color)
                .elevation(elevation)
                .shadow_color(shadow_color)
                .child(surface_content),
        )
    }
}

impl PreferredSizeView for AppBar {
    fn preferred_size(&self) -> Size {
        // `toolbar_height` plus `bottom`'s own preferred height, `0.0` when
        // there is no `bottom`.
        Size::new(
            f64::INFINITY,
            self.toolbar_height + self.bottom_preferred_height,
        )
    }
}
