//! [`NavigationBar`]/[`NavigationDestination`] — the M3 bottom navigation
//! bar: a persistent row of equal-width destinations with a pill-shaped
//! selection indicator.
//!
//! # Layout: `Column(MainAxisAlignment::Center)` replaces the animated delegate
//!
//! Flutter positions each destination's icon/label pair with
//! `_NavigationDestinationLayoutDelegate`, a `MultiChildLayoutDelegate` that
//! interpolates the icon's vertical offset by the selection animation
//! (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/navigation_bar.dart:1103-1109`). Because `alwaysShow` always evaluates that delegate at
//! `kAlwaysCompleteAnimation` (animation == 1.0, `_DestinationLayoutAnimationBuilder`'s
//! `alwaysShow` branch, `flutter/flutter@3.50.1 packages/flutter/lib/src/material/navigation_bar.dart:967-968`) regardless of whether the destination is
//! actually selected, the delegate's own math reduces to: center the
//! icon+label block (no gap between them) within the full destination
//! height. A plain `Column` with `MainAxisAlignment::Center` computes
//! exactly that (no custom delegate needed) — verified against Flutter
//! formula: `yPositionOffset = halfHeight(iconSize) + halfHeight(labelSize)`,
//! i.e. the pair is centered as one block with zero inter-child gap, which
//! is `Column`'s own `MainAxisAlignment::Center` behavior for a
//! two-child, no-`Spacer` list.

use std::any::Any;
use std::rc::Rc;
use std::time::Duration;

use flui_sdk::animation::{AnimatedValue, AnimatedValueView, Animation, MotionSpec, curves};
use flui_sdk::foundation::{CreationSite, Listenable};
use flui_sdk::geometry::{RRect, Rect};
use flui_sdk::painting::Alignment;
use flui_sdk::painting::paint::Paint;
use flui_sdk::painting::styling::Color;
use flui_sdk::painting::typography::TextStyle;
use flui_sdk::painting::{CustomPaintContext, CustomPainter};
use flui_sdk::rendering::objects::MainAxisAlignment;
use flui_sdk::semantics::SemanticsRole;
use flui_sdk::view::environment::AnimationRegistryScope;
use flui_sdk::view::handler::value_callback;
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::__private::node::Description;
use flui_sdk::widgets::{
    Column, CustomPaint, Expanded, IconTheme, IconThemeData, IndexedStack, MotionBuilder, Padding,
    Row, SafeArea, Semantics, SizedBox, Stack, SymbolEffect, Text, WidgetState,
    WidgetStateProperty, WidgetStates, WidgetsMessages,
};

use crate::color_scheme::ColorScheme;
use crate::ink_well::InkWell;
use crate::material::Material;
use crate::state_color::resolve_state_color;
use crate::theme::Theme;
use crate::theme_data::NavigationBarThemeData;

/// The bar's default height (M3: 80.0).
pub(crate) const NAVIGATION_BAR_HEIGHT: f64 = 80.0;

/// The bar's default elevation (M3: 3.0).
pub(crate) const NAVIGATION_BAR_ELEVATION: f64 = 3.0;

/// The selection indicator's width (M3: 64.0).
const NAVIGATION_INDICATOR_WIDTH: f64 = 64.0;

/// The selection indicator's height (M3: 32.0).
const NAVIGATION_INDICATOR_HEIGHT: f64 = 32.0;

/// How long the indicator takes to expand or collapse by default (M3: the
/// navigation bar's 500 ms `animationDuration`).
const NAVIGATION_INDICATOR_DURATION: Duration = Duration::from_millis(500);

/// Each destination's icon side length (M3: 24.0).
const NAVIGATION_DESTINATION_ICON_SIZE: f64 = 24.0;

/// The label's top padding, `EdgeInsets.only(top: 4)`.
const NAVIGATION_LABEL_PADDING_TOP: f64 = 4.0;

// Compile-time geometry invariant (not a runtime test — every side is
// `const`): the indicator must fit within the destination's icon area
// alongside the 24dp icon it backs.
const _: () = assert!(NAVIGATION_DESTINATION_ICON_SIZE <= NAVIGATION_INDICATOR_HEIGHT);

/// A destination-selected callback: the tapped destination's index.
/// `Rc`-based (owner-local, per ADR-0027) — matches [`InkWell::on_tap`]'s own
/// callback shape.
type DestinationSelectedCallback = Rc<dyn Fn(&mut flui_sdk::view::EventContext<'_>, usize)>;

/// One destination (icon + label) in a [`NavigationBar`].
///
/// # Examples
///
/// ```rust
/// use flui_material::NavigationDestination;
/// use flui_sdk::widgets::Icon;
/// use flui_sdk::widgets::IconData;
///
/// let _home = NavigationDestination::new(Icon::new(IconData::new(0xE88A)), "Home");
/// ```
#[derive(Clone)]
pub struct NavigationDestination {
    icon: BoxedView,
    selected_icon: Option<BoxedView>,
    label: String,
    enabled: bool,
}

impl NavigationDestination {
    /// A destination showing `icon` (used both selected and unselected) and
    /// `label` below it.
    pub fn new(icon: impl IntoView, label: impl Into<String>) -> Self {
        Self {
            icon: icon.into_view().boxed(),
            selected_icon: None,
            label: label.into(),
            enabled: true,
        }
    }

    /// Sets a distinct icon shown while this destination is selected.
    /// Defaults to the same icon used unselected.
    #[must_use]
    pub fn selected_icon(mut self, selected_icon: impl IntoView) -> Self {
        self.selected_icon = Some(selected_icon.into_view().boxed());
        self
    }

    /// Sets whether this destination responds to taps. Defaults to `true`.
    #[must_use]
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl std::fmt::Debug for NavigationDestination {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NavigationDestination")
            .field("label", &self.label)
            .field("has_selected_icon", &self.selected_icon.is_some())
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

/// A Material 3 bottom navigation bar: a row of equal-width
/// [`NavigationDestination`]s with a pill-shaped selection indicator.
///
/// See [`NavigationBar`]'s docs for the full scope and named deferrals.
///
/// # Examples
///
/// ```rust
/// use flui_material::{NavigationBar, NavigationDestination};
/// use flui_sdk::widgets::Icon;
/// use flui_sdk::widgets::IconData;
///
/// let _bar = NavigationBar::new(vec![
///     NavigationDestination::new(Icon::new(IconData::new(0xE88A)), "Home"),
///     NavigationDestination::new(Icon::new(IconData::new(0xE7FD)), "Profile"),
/// ])
/// .selected_index(0)
/// .on_destination_selected(|_ctx, index| {
///     let _ = index;
/// });
/// ```
///
/// A selection change animates the indicator (see [`NavigationBar`]'s docs); the
/// [`MotionBuilder`] methods replace its motion.
///
/// # Scope: a controlled, static-geometry component
///
/// `NavigationBar` is a plain [`StatelessView`] — `selected_index` is a
/// fully caller-controlled prop (the widget itself holds no
/// selection state, `onDestinationSelected` is expected to drive a rebuild
/// with a new `selectedIndex`), so no `WidgetStatesController` needs to be
/// threaded down to carry `Selected` the way [`crate::Switch`]/[`crate::Checkbox`]/
/// [`crate::Radio`] share one with their own [`crate::InkWell`] — this
/// component computes `selected`/`enabled` as plain booleans at build time
/// and resolves every color/style from them directly. Each destination's own
/// `Hovered`/`Focused`/`Pressed`/`Disabled` still lives inside its private
/// `InkWell` element (unshared, persists across `NavigationBar` rebuilds the
/// same way any other stateful child element does), but never needs to
/// react outward: the M3 `iconTheme`/`labelTextStyle` defaults
/// only branch on `disabled`/`selected` — never `hovered`/`focused`/`pressed`
/// — so icon/label color has nothing to recompute when those transient
/// states change.
///
/// # Label behavior: `alwaysShow` only, the enum itself deferred
///
/// Flutter's `NavigationDestinationLabelBehavior` has three variants
/// (`alwaysShow`/`alwaysHide`/`onlyShowSelected`); this crate always behaves as
/// `alwaysShow` and does not expose the enum at all (neither on the widget
/// nor `NavigationBarThemeData`) — a half-wired enum that silently no-ops on
/// two of its three variants is worse than not shipping the choice yet.
/// `alwaysHide` needs no new geometry (an unconditionally-collapsed label
/// column), but `onlyShowSelected` needs the padding-driven position/fade
/// animation `_NavigationDestinationLayoutDelegate` drives from the
/// selection animation (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/navigation_bar.dart:1070-1135`), which this bar does not build yet
/// (only the indicator animates, see "Indicator" below). Both are deferred
/// together, named, rather than partially wired.
///
/// # Indicator: always laid out, animated by paint
///
/// The 64×32 `NAVIGATION_INDICATOR_WIDTH`×`NAVIGATION_INDICATOR_HEIGHT`
/// box is *always* reserved in the `Stack` that backs every destination's
/// icon, whether or not the destination is selected (this is what keeps a
/// selected destination's icon vertically aligned with its unselected
/// siblings). Each destination's indicator owns one [`AnimatedValue<f64>`]
/// — `1.0` selected, `0.0` not — bound to the ambient [`AnimationRegistryScope`], and
/// paints a stadium of that fraction of the full width, centred, so a
/// selection change expands the newly selected indicator from its centre
/// while the previous one collapses into its own. Both follow the bar's
/// motion, which defaults to 500 ms along
/// `curves::EASE_IN_OUT_CUBIC_EMPHASIZED` (the Material 3 navigation bar's
/// duration and emphasized easing); the [`MotionBuilder`] methods replace
/// it. The motion is paint-only: layout never changes, and reduced motion
/// (`MotionOverride::Reduce`) shows the new selection on the first frame.
///
/// # Overlay: one shared `overlay_color`, no default table
///
/// Flutter sets no default `overlayColor` in `_NavigationBarDefaultsM3` —
/// `_IndicatorInkWell`'s `overlayColor: info.overlayColor ?? navigationBarTheme.overlayColor`
/// falls through to `InkResponse`'s own `Theme.of(context).hoverColor`-family
/// defaults when both are `null`. [`crate::InkWell`] has the same fallback:
/// absent a widget- or theme-level
/// [`NavigationBar::overlay_color`]/[`crate::NavigationBarThemeData::overlay_color`]
/// override, a destination's `InkWell` uses the ambient
/// [`crate::RippleConfiguration`] colour (else the theme's `on_surface`) at
/// the M3 state-layer alphas.
///
/// **Named simplification, not a shape divergence**: Flutter clips the
/// overlay to the *icon's* rect specifically (`_IndicatorInkWell.getRectCallback`,
/// `flutter/flutter@3.50.1 packages/flutter/lib/src/material/navigation_bar.dart:638-644`, a `GlobalKey`-located `RenderBox` lookup) rather than the
/// whole destination cell. [`crate::InkWell`] has no per-position rect
/// callback (it always shape-clips its own bounds) — this crate wraps the
/// *entire* destination's icon+label column in one `InkWell` instead,
/// painting over the full cell rather than a rect confined to the icon. This
/// is the same "whole tap target, not a sub-region" approximation
/// [`Switch`](crate::Switch)'s docs already establish for its thumb-splash
/// substitution.
///
/// # Semantics
///
/// The bar is a `SemanticsRole::TabList` and each destination a
/// `SemanticsRole::Tab` with its selected state: FLUI's
/// `flui_semantics::SemanticsRole` carries both, under ARIA's names.
/// Each destination is one node, its `InkWell`'s: the well's description
/// carries the role and the selected state, the well's own parts the
/// enabled state and the click, and the description folds the icon and
/// label beneath it into that node (`Description::merging`), as
/// Flutter's `MergeSemantics` around the destination does.
///
/// Each destination also says its place among the tabs as its hint,
/// `WidgetsMessages::tab_position` ("Tab 2 of 3" in English), where
/// Flutter 3.50.1 adds `tabLabel` to the label: the name stays the label.
///
/// # Deferred (named, not silently dropped)
///
/// - **Icon and label colour animation** — the icon swap and the icon/label
///   colour change snap; the indicator animates (see the "Indicator" section
///   above) and a newly selected icon bounces through the destination's
///   `IconThemeData::symbol_effect`, which a deselected icon does not.
/// - **`NavigationDestinationLabelBehavior`** (`alwaysHide`/`onlyShowSelected`)
///   — see the "Label behavior" section above.
/// - **`indicator_shape`/`label_padding` overrides** — fixed at the M3
///   defaults (`StadiumBorder`, `EdgeInsets.only(top: 4)`).
/// - **Destination `tooltip`** (long-press `Tooltip`) — no long-press
///   gesture wired here.
/// - **`maintainBottomViewPadding`** — [`flui_sdk::widgets::SafeArea`] is used
///   with its own defaults; this crate exposes no override for it yet.
#[derive(Clone, StatelessView)]
pub struct NavigationBar {
    destinations: Vec<NavigationDestination>,
    selected_index: usize,
    on_destination_selected: Option<DestinationSelectedCallback>,
    height: Option<f64>,
    background_color: Option<Color>,
    elevation: Option<f64>,
    shadow_color: Option<Color>,
    indicator_color: Option<Color>,
    overlay_color: Option<WidgetStateProperty<Option<Color>>>,
    motion: MotionSpec,
    #[view(site)]
    site: CreationSite,
}

impl MotionBuilder for NavigationBar {
    fn motion_mut(&mut self) -> &mut MotionSpec {
        &mut self.motion
    }
}

impl NavigationBar {
    /// A bar over `destinations`, `selected_index: 0`, no overrides.
    ///
    /// # Panics
    ///
    /// Panics if `destinations` contains fewer than two entries, in every build profile.
    #[must_use]
    #[track_caller]
    pub fn new(destinations: Vec<NavigationDestination>) -> Self {
        assert!(
            destinations.len() >= 2,
            "NavigationBar requires at least two destinations"
        );
        Self {
            destinations,
            selected_index: 0,
            on_destination_selected: None,
            height: None,
            background_color: None,
            elevation: None,
            shadow_color: None,
            indicator_color: None,
            overlay_color: None,
            motion: MotionSpec::default()
                .duration(NAVIGATION_INDICATOR_DURATION)
                .curve(curves::EASE_IN_OUT_CUBIC_EMPHASIZED),
            site: CreationSite::here(),
        }
    }

    /// Sets which destination is currently selected.
    ///
    /// # Panics
    ///
    /// Panics if `selected_index` is outside this bar's destinations, in every build profile.
    #[must_use]
    pub fn selected_index(mut self, selected_index: usize) -> Self {
        assert!(
            selected_index < self.destinations.len(),
            "selected_index must be < destinations.len()"
        );
        self.selected_index = selected_index;
        self
    }

    /// Sets the callback fired with a destination's index when it is tapped
    /// (and [`NavigationDestination::enabled`]).
    #[must_use]
    #[track_caller]
    pub fn on_destination_selected<R: flui_sdk::view::EventOutcome>(
        mut self,
        callback: impl Fn(&mut flui_sdk::view::EventContext<'_>, usize) -> R + 'static,
    ) -> Self {
        self.on_destination_selected = Some(value_callback(callback));
        self
    }

    /// Overrides the bar's height. Defaults to 80 (the M3 bar height).
    #[must_use]
    pub fn height(mut self, height: f64) -> Self {
        self.height = Some(height);
        self
    }

    /// Overrides the bar's background color. Defaults to
    /// `ColorScheme.surfaceContainer`.
    #[must_use]
    pub fn background_color(mut self, color: Color) -> Self {
        self.background_color = Some(color);
        self
    }

    /// Overrides the bar's elevation. Defaults to 3 (the M3 bar elevation).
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

    /// Overrides the selection indicator's fill color. Defaults to
    /// `ColorScheme.secondaryContainer`.
    #[must_use]
    pub fn indicator_color(mut self, color: Color) -> Self {
        self.indicator_color = Some(color);
        self
    }

    /// Overrides every destination's shared state-overlay color. `None` (the
    /// default, at every tier) uses the ambient ripple colour — see the
    /// [`NavigationBar`]'s "Overlay" section.
    #[must_use]
    pub fn overlay_color(mut self, overlay_color: WidgetStateProperty<Option<Color>>) -> Self {
        self.overlay_color = Some(overlay_color);
        self
    }
}

impl std::fmt::Debug for NavigationBar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NavigationBar")
            .field("destinations", &self.destinations.len())
            .field("selected_index", &self.selected_index)
            .field("is_interactive", &self.on_destination_selected.is_some())
            .field("motion", &self.motion)
            .finish_non_exhaustive()
    }
}

/// Resolves `height`/`elevation`/`background_color`/`indicator_color`
/// through the widget → theme → default cascade
/// (`height ?? navigationBarTheme.height ?? defaults.height!` and so on),
/// extracted as its own pure
/// function per field so the tier precedence is unit-testable without
/// mounting a widget tree.
fn resolve_bar_geometry(
    view: &NavigationBar,
    theme: Option<&NavigationBarThemeData>,
    colors: &ColorScheme,
) -> (f64, f64, Color, Color) {
    let sanitize = |raw: Option<f64>, fallback: f64| match raw {
        Some(v) if v.is_finite() && v >= 0.0 => v,
        _ => fallback,
    };
    let height = sanitize(
        view.height.or(theme.and_then(|t| t.height)),
        NAVIGATION_BAR_HEIGHT,
    );
    let elevation = sanitize(
        view.elevation.or(theme.and_then(|t| t.elevation)),
        NAVIGATION_BAR_ELEVATION,
    );
    let background_color = view
        .background_color
        .or(theme.and_then(|t| t.background_color))
        .unwrap_or(colors.surface_container);
    let indicator_color = view
        .indicator_color
        .or(theme.and_then(|t| t.indicator_color))
        .unwrap_or(colors.secondary_container);
    (height, elevation, background_color, indicator_color)
}

/// `_NavigationBarDefaultsM3.iconTheme` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/navigation_bar.dart:1449`) —
/// branches on `disabled`/`selected` only, never
/// `hovered`/`focused`/`pressed` (see [`NavigationBar`]'s docs).
fn navigation_destination_default_icon_color(colors: &ColorScheme, states: WidgetStates) -> Color {
    if states.contains_state(WidgetState::Disabled) {
        colors.on_surface_variant.with_opacity(0.38)
    } else if states.contains_state(WidgetState::Selected) {
        colors.on_secondary_container
    } else {
        colors.on_surface_variant
    }
}

/// Resolves a destination's icon color through the theme → default cascade
/// (there is no widget-level icon-color override).
fn resolve_navigation_destination_icon_color(
    theme_icon_color: Option<&WidgetStateProperty<Option<Color>>>,
    colors: &ColorScheme,
    states: WidgetStates,
) -> Color {
    resolve_state_color(theme_icon_color, &states)
        .unwrap_or_else(|| navigation_destination_default_icon_color(colors, states))
}

/// `_NavigationBarDefaultsM3.labelTextStyle` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/navigation_bar.dart:1469`):
/// `TextTheme.labelMedium` recolored per state — same
/// `disabled`/`selected`-only branch as the icon color.
fn navigation_destination_default_label_style(
    base: &TextStyle,
    colors: &ColorScheme,
    states: WidgetStates,
) -> TextStyle {
    let color = if states.contains_state(WidgetState::Disabled) {
        colors.on_surface_variant.with_opacity(0.38)
    } else if states.contains_state(WidgetState::Selected) {
        colors.on_surface
    } else {
        colors.on_surface_variant
    };
    base.clone().with_color(color)
}

/// Resolves a destination's label text style through the theme → default
/// cascade (no widget-level override, matching [`resolve_navigation_destination_icon_color`]).
fn resolve_navigation_destination_label_style(
    theme_label_style: Option<&WidgetStateProperty<Option<TextStyle>>>,
    base: &TextStyle,
    colors: &ColorScheme,
    states: WidgetStates,
) -> TextStyle {
    theme_label_style
        .and_then(|property| property.resolve(&states))
        .unwrap_or_else(|| navigation_destination_default_label_style(base, colors, states))
}

/// Builds the PURE (never-combined) `WidgetStates` query set a destination's
/// icon/label color resolves against.
///
/// A destination resolves its icon/label
/// themes with three INDEPENDENT constant sets — `selectedState =
/// {selected}`, `unselectedState = {}`, `disabledState = {disabled}`
/// — never a set containing both `selected`
/// AND `disabled` together, then picks ONE of the three resolved values via
/// a plain `enabled ? (selected-branch) : disabledIconTheme` bool check.
/// A combined `{selected, disabled}` query would
/// let a theme [`WidgetStateProperty::Map`]
/// ordered `[Is(Selected), Is(Disabled), Any]` resolve the SELECTED entry
/// for a disabled destination (first-match-wins still matches `Is(Selected)`
/// against the combined set), instead of the disabled entry the pure-set
/// query guarantees.
fn navigation_destination_states(selected: bool, enabled: bool) -> WidgetStates {
    if !enabled {
        WidgetStates::from(WidgetState::Disabled)
    } else if selected {
        WidgetStates::from(WidgetState::Selected)
    } else {
        WidgetStates::NONE
    }
}

/// Builds one destination's `Expanded(InkWell(...))`
/// subtree — see [`NavigationBar`]'s docs for the layout/overlay/semantics shape.
#[expect(clippy::too_many_arguments, reason = "internal helper, not public API")]
fn build_destination(
    colors: &ColorScheme,
    indicator_color: Color,
    icon_color_theme: Option<&WidgetStateProperty<Option<Color>>>,
    label_style_theme: Option<&WidgetStateProperty<Option<TextStyle>>>,
    label_base: &TextStyle,
    overlay_color: &WidgetStateProperty<Option<Color>>,
    index: usize,
    selected: bool,
    destination: &NavigationDestination,
    on_destination_selected: Option<&DestinationSelectedCallback>,
    motion: &MotionSpec,
    position: Rc<str>,
) -> Expanded {
    let enabled = destination.enabled;
    let states = navigation_destination_states(selected, enabled);

    let icon_color = resolve_navigation_destination_icon_color(icon_color_theme, colors, states);
    let label_style =
        resolve_navigation_destination_label_style(label_style_theme, label_base, colors, states);

    // Both icons stay mounted when they differ, so the selected one keeps its effect host
    // across the swap and bounces instead of mounting at rest.
    let icon_child = match &destination.selected_icon {
        Some(selected_icon) => {
            IndexedStack::new(vec![destination.icon.clone(), selected_icon.clone()])
                .alignment(Alignment::CENTER)
                .index(Some(usize::from(selected)))
                .boxed()
        }
        None => destination.icon.clone(),
    };
    let icon_themed = SelectionBounce {
        selected,
        theme: IconThemeData::default()
            .size(NAVIGATION_DESTINATION_ICON_SIZE)
            .color(icon_color),
        icon: icon_child,
    };

    // Always reserved at full size; how much of it paints follows the
    // selection — see [`NavigationBar`]'s "Indicator" section.
    let indicator = SizedBox::new(NAVIGATION_INDICATOR_WIDTH, NAVIGATION_INDICATOR_HEIGHT).child(
        SelectionIndicator {
            selected,
            color: indicator_color,
            motion: motion.clone(),
        },
    );

    let icon_stack =
        Stack::new(vec![indicator.boxed(), icon_themed.boxed()]).alignment(Alignment::CENTER);

    let label = Padding::only(0.0, NAVIGATION_LABEL_PADDING_TOP, 0.0, 0.0)
        .child(Text::new(destination.label.clone()).style(label_style));

    let column = Column::new(vec![icon_stack.boxed(), label.boxed()])
        .main_axis_alignment(MainAxisAlignment::Center);

    // The tap handler is always a real callback — the real one when
    // `on_destination_selected` is set, a no-op otherwise — and is never
    // gated on whether a callback was actually supplied. So an enabled
    // destination is interactive even with no `on_destination_selected`
    // at all — it still paints its hover/press overlay. Wiring `on_tap` only when a callback is present would leave
    // a callback-less-but-enabled destination reading as disabled to
    // `InkWell`, silently dropping its overlay.
    let mut ink_well = InkWell::new()
        .child(column)
        .overlay_color(overlay_color.clone());
    if enabled {
        let callback = on_destination_selected.cloned();
        ink_well = ink_well.on_tap(move |ctx| {
            if let Some(callback) = &callback {
                callback(ctx, index);
            }
        });
    }

    // One node per destination: Flutter's `MergeSemantics` and
    // `Semantics(selected:, enabled:)` around the destination's `InkWell` are
    // the well's own node here (ADR-0322 §1). Its switch is `enabled`, as the
    // well is interactive exactly when the destination is.
    let ink_well = ink_well.description(
        Description::merging(SemanticsRole::Tab)
            .selected(selected)
            // Its place among the tabs as its hint, so its name stays its
            // label, where Flutter 3.50.1 adds `tabLabel` to the label.
            .hint(position),
    );

    Expanded::new(ink_well)
}

impl StatelessView for NavigationBar {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let theme = Theme::of(ctx);
        let colors = theme.color_scheme;
        let nav_theme = theme.navigation_bar_theme.as_ref();

        let (height, elevation, background_color, indicator_color) =
            resolve_bar_geometry(self, nav_theme, &colors);

        let shadow_color = self
            .shadow_color
            .or(nav_theme.and_then(|t| t.shadow_color))
            .unwrap_or(Color::TRANSPARENT);

        let overlay_color = self
            .overlay_color
            .clone()
            .or_else(|| nav_theme.and_then(|t| t.overlay_color.clone()))
            .unwrap_or_else(|| WidgetStateProperty::all(None));
        let icon_color_theme = nav_theme.and_then(|t| t.icon_color.as_ref());
        let label_style_theme = nav_theme.and_then(|t| t.label_text_style.as_ref());
        let label_base = theme.text_theme.label_medium.clone().unwrap_or_default();

        let count = self.destinations.len();
        let children: Vec<BoxedView> = self
            .destinations
            .iter()
            .enumerate()
            .map(|(index, destination)| {
                let position = WidgetsMessages::tab_position(index + 1, count).resolve(ctx);
                build_destination(
                    &colors,
                    indicator_color,
                    icon_color_theme,
                    label_style_theme,
                    &label_base,
                    &overlay_color,
                    index,
                    index == self.selected_index,
                    destination,
                    self.on_destination_selected.as_ref(),
                    &self.motion,
                    position.into_shared(),
                )
                .boxed()
            })
            .collect();

        let content = Semantics::new()
            .role(SemanticsRole::TabList)
            .container(true)
            .explicit_child_nodes(true)
            .child(SizedBox::height(height).child(Row::new(children)));

        Material::new()
            .color(background_color)
            .elevation(elevation)
            .shadow_color(shadow_color)
            .child(SafeArea::new(content))
    }
}

/// One destination's icon theme, whose symbol effect bounces the icon each time the
/// destination becomes selected, and not when it stops being selected.
#[derive(Clone, StatefulView)]
struct SelectionBounce {
    selected: bool,
    theme: IconThemeData,
    icon: BoxedView,
}

impl std::fmt::Debug for SelectionBounce {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectionBounce")
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

/// How many times the destination has become selected, the bounce's trigger.
#[derive(Debug)]
struct SelectionBounceState {
    selections: u64,
}

impl StatefulView for SelectionBounce {
    type State = SelectionBounceState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        SelectionBounceState { selections: 0 }
    }
}

impl ViewState<SelectionBounce> for SelectionBounceState {
    fn did_update_view(&mut self, old_view: &SelectionBounce, new_view: &SelectionBounce) {
        if new_view.selected && !old_view.selected {
            // Only a change matters, so a wrap after 2^64 selections still plays.
            self.selections = self.selections.wrapping_add(1);
        }
    }

    fn build(&self, view: &SelectionBounce, _ctx: &dyn BuildContext) -> impl IntoView {
        IconTheme::new(
            view.theme
                .clone()
                .symbol_effect(SymbolEffect::bounce().on_change(self.selections)),
            view.icon.clone(),
        )
    }
}

/// One destination's selection indicator: a stadium whose painted width
/// follows an animated selection fraction (see [`NavigationBar`]'s
/// "Indicator" section).
#[derive(Clone, StatefulView)]
struct SelectionIndicator {
    selected: bool,
    color: Color,
    motion: MotionSpec,
}

impl std::fmt::Debug for SelectionIndicator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectionIndicator")
            .field("selected", &self.selected)
            .field("color", &self.color)
            .finish_non_exhaustive()
    }
}

/// The selection fraction for `selected`: `1.0` selected, `0.0` not.
fn selection_fraction(selected: bool) -> f64 {
    if selected { 1.0 } else { 0.0 }
}

/// Owns the indicator's animated selection fraction.
#[derive(Debug)]
struct SelectionIndicatorState {
    fraction: AnimatedValue<f64>,
}

impl StatefulView for SelectionIndicator {
    type State = SelectionIndicatorState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        let fraction =
            AnimatedValue::builder(selection_fraction(self.selected), self.motion.clone())
                .debug_label("NavigationBar indicator")
                .build_on(None)
                .expect("BUG: a selection fraction is 0 or 1, always finite");
        SelectionIndicatorState { fraction }
    }
}

impl SelectionIndicatorState {
    /// Follows the ambient frame clock.
    fn bind(&mut self, ctx: &dyn LifecycleContext) {
        if let Err(error) = self
            .fraction
            .rebind(AnimationRegistryScope::maybe_of(ctx).as_ref())
        {
            tracing::error!(%error, "NavigationBar indicator lost its frame registry");
        }
    }
}

impl ViewState<SelectionIndicator> for SelectionIndicatorState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.bind(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.bind(ctx);
    }

    fn did_update_view(&mut self, old_view: &SelectionIndicator, new_view: &SelectionIndicator) {
        let target = selection_fraction(new_view.selected);
        if (old_view.selected != new_view.selected || old_view.motion != new_view.motion)
            && let Err(error) = self.fraction.retarget(target, new_view.motion.clone())
        {
            // The selection still shows: a refused motion lands it at once.
            tracing::warn!(%error, "NavigationBar indicator motion refused; showing the selection");
            if let Err(error) = self.fraction.snap_to(target) {
                tracing::error!(%error, "NavigationBar indicator could not show the selection");
            }
        }
    }

    fn build(&self, view: &SelectionIndicator, _ctx: &dyn BuildContext) -> impl IntoView {
        CustomPaint::new().painter(IndicatorPainter {
            fraction: self.fraction.animation(),
            color: view.color,
        })
    }

    fn dispose(&mut self) {
        self.fraction.dispose();
    }
}

/// Paints the indicator stadium at the animated fraction of its box's
/// width, centred.
#[derive(Debug)]
struct IndicatorPainter {
    fraction: AnimatedValueView<f64>,
    color: Color,
}

impl CustomPainter for IndicatorPainter {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let canvas = ctx.canvas();
        let width = size.width * self.fraction.value().clamp(0.0, 1.0);
        if width <= 0.0 || size.height <= 0.0 {
            return;
        }
        let left = (size.width - width) / 2.0;
        let rect = Rect::from_ltrb(left, 0.0, left + width, size.height);
        // A narrow stadium is a pill, then a circle, then a dot: its radius
        // never exceeds half of either side.
        let radius = (size.height / 2.0).min(width / 2.0);
        canvas.draw_rrect(
            RRect::from_rect_circular(rect, radius),
            &Paint::fill(self.color),
        );
    }

    fn should_repaint(&self, old_delegate: &dyn CustomPainter) -> bool {
        // The fraction repaints through `repaint`.
        (old_delegate as &dyn Any)
            .downcast_ref::<Self>()
            .is_none_or(|old| old.color != self.color)
    }

    fn repaint(&self) -> Option<Rc<dyn Listenable>> {
        Some(Rc::new(self.fraction.clone()))
    }
}
