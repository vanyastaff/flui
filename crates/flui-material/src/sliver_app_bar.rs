//! [`SliverAppBar`] — a Material app bar that lives in a
//! [`CustomScrollView`](flui_sdk::widgets::CustomScrollView) and collapses,
//! pins, or floats as the user scrolls.
//!
//! # What this composes, and what it owns
//!
//! The toolbar itself — leading / title / actions / bottom, theming, and the
//! top safe-area inset — is [`AppBar`], reused whole. The scrolling box —
//! extent interpolation, pinning, floating re-reveal — is
//! [`SliverPersistentHeader`] over the four persistent-header render
//! objects. What this widget owns is the extent arithmetic joining the two,
//! and the layering of `flexible_space` behind the toolbar.

use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::styling::Color;
use flui_sdk::platform::SystemUiOverlayStyle;
use flui_sdk::view::element::SliverPersistentHeaderDelegate;
use flui_sdk::view::environment::MediaQuery;
use flui_sdk::view::prelude::StatelessView;
use flui_sdk::view::{BoxedView, BuildContext, IntoView, ViewExt};
use flui_sdk::widgets::PreferredSizeView;
use flui_sdk::widgets::{SizedBox, SliverPersistentHeader};

use crate::AppBar;

/// A Material app bar for a scroll view: collapses from
/// [`expanded_height`](Self::expanded_height) to its toolbar as the user
/// scrolls, optionally [`pinned`](Self::pinned) at the top edge and/or
/// [`floating`](Self::floating) back into view on any upward scroll.
///
/// The toolbar slots (`leading`, `title`, `actions`, `bottom`, colors,
/// elevation) forward to an inner [`AppBar`] and behave identically to the
/// standalone widget, including its "consumes the top inset itself"
/// contract.
///
/// # Examples
///
/// ```rust
/// use flui_material::SliverAppBar;
/// use flui_sdk::widgets::Text;
///
/// let _bar = SliverAppBar::new()
///     .title(Text::new("FLUI"))
///     .expanded_height(200.0)
///     .pinned(true);
/// ```
///
/// # Deferred, deliberately
///
/// - **Stretch and `FlexibleSpaceBar`** — over-scroll stretch is reachable
///   through a custom [`SliverPersistentHeaderDelegate`]'s
///   `stretch_configuration`; surfacing it here without a
///   `FlexibleSpaceBar` to consume the stretched box would stretch a blank
///   region.
/// - **Title fade / collapse interpolation** — the collapse fraction is
///   available to a delegate as `shrink_offset`; the `FlexibleSpaceBar`
///   treatment of it is its own widget.
#[derive(Clone, StatelessView)]
pub struct SliverAppBar {
    app_bar: AppBar,
    snap: bool,
    /// Mirrors of the inner app bar's height inputs, kept here because the
    /// extent arithmetic needs them and [`AppBar`] does not expose getters.
    toolbar_height: f64,
    bottom_height: f64,
    has_bottom: bool,
    expanded_height: Option<f64>,
    collapsed_height: Option<f64>,
    pinned: bool,
    floating: bool,
    #[view(site)]
    site: CreationSite,
}

impl SliverAppBar {
    /// A sliver app bar with an empty toolbar, no expansion, neither pinned
    /// nor floating.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            app_bar: AppBar::new(),
            snap: false,
            toolbar_height: crate::app_bar::DEFAULT_TOOLBAR_HEIGHT,
            bottom_height: 0.0,
            has_bottom: false,
            expanded_height: None,
            collapsed_height: None,
            pinned: false,
            floating: false,
            site: CreationSite::here(),
        }
    }

    /// Sets the widget in the leading slot. See [`AppBar::leading`].
    #[must_use]
    pub fn leading(mut self, leading: impl IntoView) -> Self {
        self.app_bar = self.app_bar.leading(leading);
        self
    }

    /// See [`AppBar::automatically_imply_leading`].
    #[must_use]
    pub fn automatically_imply_leading(mut self, imply: bool) -> Self {
        self.app_bar = self.app_bar.automatically_imply_leading(imply);
        self
    }

    /// See [`AppBar::automatically_imply_actions`].
    #[must_use]
    pub fn automatically_imply_actions(mut self, imply: bool) -> Self {
        self.app_bar = self.app_bar.automatically_imply_actions(imply);
        self
    }

    /// See [`AppBar::title_spacing`].
    #[must_use]
    pub fn title_spacing(mut self, spacing: f64) -> Self {
        self.app_bar = self.app_bar.title_spacing(spacing);
        self
    }

    /// Sets the title. See [`AppBar::title`].
    #[must_use]
    pub fn title(mut self, title: impl IntoView) -> Self {
        self.app_bar = self.app_bar.title(title);
        self
    }

    /// Sets the trailing actions. See [`AppBar::actions`].
    #[must_use]
    pub fn actions(mut self, actions: Vec<BoxedView>) -> Self {
        self.app_bar = self.app_bar.actions(actions);
        self
    }

    /// Sets the toolbar height. See [`AppBar::toolbar_height`].
    #[must_use]
    pub fn toolbar_height(mut self, toolbar_height: f64) -> Self {
        self.toolbar_height = toolbar_height;
        self.app_bar = self.app_bar.toolbar_height(toolbar_height);
        self
    }

    /// Sets the background color. See [`AppBar::background_color`].
    #[must_use]
    pub fn background_color(mut self, color: Color) -> Self {
        self.app_bar = self.app_bar.background_color(color);
        self
    }

    /// Sets the foreground color. See [`AppBar::foreground_color`].
    #[must_use]
    pub fn foreground_color(mut self, color: Color) -> Self {
        self.app_bar = self.app_bar.foreground_color(color);
        self
    }

    /// Sets the shadow color. See [`AppBar::shadow_color`].
    #[must_use]
    pub fn shadow_color(mut self, color: Color) -> Self {
        self.app_bar = self.app_bar.shadow_color(color);
        self
    }

    /// Sets the icons of the status bar over this bar. See [`AppBar::system_overlay_style`].
    #[must_use]
    pub fn system_overlay_style(mut self, style: SystemUiOverlayStyle) -> Self {
        self.app_bar = self.app_bar.system_overlay_style(style);
        self
    }

    /// Sets the elevation. See [`AppBar::elevation`].
    #[must_use]
    pub fn elevation(mut self, elevation: f64) -> Self {
        self.app_bar = self.app_bar.elevation(elevation);
        self
    }

    /// Sets the bottom widget (a tab bar, say). See [`AppBar::bottom`]; its
    /// preferred height joins the extent arithmetic.
    #[must_use]
    pub fn bottom(mut self, bottom: impl PreferredSizeView) -> Self {
        self.bottom_height = bottom.preferred_size().height;
        self.has_bottom = true;
        self.app_bar = self.app_bar.bottom(bottom);
        self
    }

    /// The height this app bar expands to when fully scrolled to the top,
    /// EXCLUDING the top safe-area inset — the ambient inset is added on
    /// top when the extents are computed, so a caller must not fold it in
    /// (that would double-count it).
    ///
    /// `None` (the default) means the bar is its toolbar (plus `bottom`) and
    /// never expands.
    #[must_use]
    pub fn expanded_height(mut self, expanded_height: f64) -> Self {
        self.expanded_height = Some(expanded_height);
        self
    }

    /// Overrides the height the bar collapses to, EXCLUDING the top
    /// safe-area inset and `bottom` — both are added on top when the
    /// extents are computed. Defaults to the toolbar height.
    #[must_use]
    pub fn collapsed_height(mut self, collapsed_height: f64) -> Self {
        self.collapsed_height = Some(collapsed_height);
        self
    }

    /// A widget painted behind the toolbar — above the bar's own
    /// [`Material`](crate::Material) surface, below its content, filling
    /// the bar's current extent: the canvas a cover image or gradient
    /// collapses with. Forwards to [`AppBar::flexible_space`].
    #[must_use]
    pub fn flexible_space(mut self, flexible_space: impl IntoView) -> Self {
        self.app_bar = self.app_bar.flexible_space(flexible_space);
        self
    }

    /// Keep the collapsed bar visible at the top edge instead of letting it
    /// scroll away.
    #[must_use]
    pub fn pinned(mut self, pinned: bool) -> Self {
        self.pinned = pinned;
        self
    }

    /// Re-reveal the bar as soon as the user scrolls toward the start.
    #[must_use]
    pub fn floating(mut self, floating: bool) -> Self {
        self.floating = floating;
        self
    }

    /// Snap a [`floating`](Self::floating) bar fully open when a scroll
    /// gesture toward the start ends, instead of leaving it partially
    /// revealed. Ignored unless `floating` is also set. The animation uses
    /// the default snap curve and duration (`curves.ease`, 300ms).
    #[must_use]
    pub fn snap(mut self, snap: bool) -> Self {
        self.snap = snap;
        self
    }
}

impl Default for SliverAppBar {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for SliverAppBar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SliverAppBar")
            .field("toolbar_height", &self.toolbar_height)
            .field("expanded_height", &self.expanded_height)
            .field("pinned", &self.pinned)
            .field("floating", &self.floating)
            .finish_non_exhaustive()
    }
}

/// The extent pair for a sliver app bar.
///
/// Collapsed =(collapsedHeight ?? toolbarHeight)
/// plus bottomHeight plus topPadding — except pinned + floating + a bottom,
/// where the toolbar contribution drops to `collapsedHeight ?? 0.0` (the
/// toolbar floats away and only the bottom stays pinned).
/// `flutter/flutter@3.50.1 packages/flutter/lib/src/material/app_bar.dart:1337-1344`: min = collapsed; max = max(topPadding +
/// (expandedHeight ?? toolbar + bottom), min).
struct ExtentInputs {
    toolbar_height: f64,
    bottom_height: f64,
    has_bottom: bool,
    expanded_height: Option<f64>,
    collapsed_height: Option<f64>,
    pinned: bool,
    floating: bool,
    top_padding: f64,
}

fn finite_non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn extents(inputs: &ExtentInputs) -> (f64, f64) {
    let toolbar_height = finite_non_negative(inputs.toolbar_height);
    let bottom_height = finite_non_negative(inputs.bottom_height);
    let top_padding = finite_non_negative(inputs.top_padding);
    let collapsed_base = inputs.collapsed_height.map(finite_non_negative);
    let expanded_base = inputs.expanded_height.map(finite_non_negative);

    let collapsed = if inputs.pinned && inputs.floating && inputs.has_bottom {
        finite_non_negative(collapsed_base.unwrap_or(0.0) + bottom_height + top_padding)
    } else {
        finite_non_negative(collapsed_base.unwrap_or(toolbar_height) + bottom_height + top_padding)
    };
    let expanded =
        finite_non_negative(top_padding + expanded_base.unwrap_or(toolbar_height + bottom_height));
    (collapsed, expanded.max(collapsed))
}

/// The toolbar's visible-fraction opacity — `flutter/flutter@3.50.1 packages/flutter/lib/src/material/app_bar.dart:1360-1373`
/// without its `accessibleNavigation` condition (not ported): pinned bars keep the toolbar opaque, except the
/// pinned+floating+bottom shape (whose collapsed extent omits the toolbar,
/// so it fades out as it scrolls away); everything else fades by the
/// toolbar's visible fraction.
struct ToolbarOpacityInputs {
    shrink_offset: f64,
    min_extent: f64,
    max_extent: f64,
    toolbar_height: f64,
    bottom_height: f64,
    has_bottom: bool,
    pinned: bool,
    floating: bool,
    top_padding: f64,
}

fn toolbar_opacity_for(inputs: &ToolbarOpacityInputs) -> f64 {
    let effective_toolbar_height = if inputs.toolbar_height.is_finite() {
        inputs.toolbar_height.max(0.0)
    } else {
        0.0
    };
    let visible_main_height = inputs.max_extent - inputs.shrink_offset - inputs.top_padding;
    let extra_toolbar_height =
        (inputs.min_extent - inputs.bottom_height - inputs.top_padding - effective_toolbar_height)
            .max(0.0);
    let visible_toolbar_height = visible_main_height - inputs.bottom_height - extra_toolbar_height;
    let is_pinned_with_opacity_fade =
        inputs.pinned && inputs.floating && inputs.has_bottom && extra_toolbar_height == 0.0;
    if !inputs.pinned || is_pinned_with_opacity_fade {
        if effective_toolbar_height <= 0.0 {
            0.0
        } else {
            let ratio = visible_toolbar_height / effective_toolbar_height;
            if ratio.is_finite() {
                ratio.clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
    } else {
        1.0
    }
}

/// The [`SliverPersistentHeaderDelegate`] a [`SliverAppBar`] resolves to.
///
/// Extents are resolved numbers by the time this exists — the top inset is
/// read at widget build time (the delegate's extent getters are
/// context-free, so `topPadding` is snapshotted the same way).
struct SliverAppBarDelegate {
    app_bar: AppBar,
    min_extent: f64,
    max_extent: f64,
    snap: bool,
    pinned: bool,
    floating: bool,
    has_bottom: bool,
    bottom_height: f64,
    toolbar_height: f64,
    top_padding: f64,
}

impl SliverPersistentHeaderDelegate for SliverAppBarDelegate {
    fn build(
        &self,
        _ctx: &dyn BuildContext,
        shrink_offset: f64,
        _overlaps_content: bool,
    ) -> BoxedView {
        // The collapse state, republished on every seam rebuild so a
        // FlexibleSpaceBar inside the flexible-space slot re-interpolates,
        // fed from the same shrink offset this build was called with.
        let current_extent = (self.max_extent - shrink_offset).max(self.min_extent);
        let toolbar_opacity = toolbar_opacity_for(&ToolbarOpacityInputs {
            shrink_offset,
            min_extent: self.min_extent,
            max_extent: self.max_extent,
            toolbar_height: self.toolbar_height,
            bottom_height: self.bottom_height,
            has_bottom: self.has_bottom,
            pinned: self.pinned,
            floating: self.floating,
            top_padding: self.top_padding,
        });
        // Expand to the header's current box: the bar's Material covers the
        // whole expanded area (the bar paints its background
        // across it), with the flexible space and toolbar layered INSIDE
        // that surface by the AppBar itself — the slot order that keeps the
        // opaque background behind the flexible content, never over it.
        crate::FlexibleSpaceBarSettings::new(
            crate::FlexibleSpaceBarData {
                min_extent: self.min_extent,
                max_extent: self.max_extent,
                current_extent,
                toolbar_opacity,
            },
            SizedBox::expand().child(self.app_bar.clone()),
        )
        .into_view()
        .boxed()
    }

    fn min_extent(&self) -> f64 {
        self.min_extent
    }

    fn max_extent(&self) -> f64 {
        self.max_extent
    }

    fn snap_configuration(
        &self,
    ) -> Option<flui_sdk::rendering::objects::FloatingHeaderSnapConfiguration> {
        // `FloatingHeaderSnapConfiguration`'s own defaults: `Curves.ease` over 300ms
        // (`flutter/flutter@3.50.1 packages/flutter/lib/src/rendering/sliver_persistent_header.dart:488-491`).
        // Flutter's `SliverAppBar` passes `Curves.easeOut` over 200ms instead
        // (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/app_bar.dart:2043-2046`);
        // this crate uses the defaults.
        self.snap.then(|| {
            flui_sdk::rendering::objects::FloatingHeaderSnapConfiguration::new(
                flui_sdk::animation::SharedCurve::new(flui_sdk::animation::curves::EASE),
                std::time::Duration::from_millis(300),
            )
        })
    }
}

impl StatelessView for SliverAppBar {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        // Snapshot the inset at build time — the delegate's extent getters
        // are context-free, exactly why `topPadding` is passed in.
        let top_padding = MediaQuery::maybe_of(ctx).map_or(0.0, |data| data.padding().top);
        let (min_extent, max_extent) = extents(&ExtentInputs {
            toolbar_height: self.toolbar_height,
            bottom_height: self.bottom_height,
            has_bottom: self.has_bottom,
            expanded_height: self.expanded_height,
            collapsed_height: self.collapsed_height,
            pinned: self.pinned,
            floating: self.floating,
            top_padding,
        });

        SliverPersistentHeader::new(SliverAppBarDelegate {
            app_bar: self.app_bar.clone(),
            min_extent,
            max_extent,
            snap: self.snap,
            pinned: self.pinned,
            floating: self.floating,
            has_bottom: self.has_bottom,
            bottom_height: self.bottom_height,
            toolbar_height: self.toolbar_height,
            top_padding,
        })
        .pinned(self.pinned)
        .floating(self.floating)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_toolbar_height_produces_finite_zero_toolbar_opacity() {
        let opacity = toolbar_opacity_for(&ToolbarOpacityInputs {
            shrink_offset: 0.0,
            min_extent: 0.0,
            max_extent: 0.0,
            toolbar_height: 0.0,
            bottom_height: 0.0,
            has_bottom: false,
            pinned: false,
            floating: false,
            top_padding: 0.0,
        });
        assert!(
            opacity.is_finite() && opacity == 0.0,
            "zero toolbar_height must return finite 0.0 opacity rather than NaN, got {opacity}"
        );
    }

    #[test]
    fn extents_sanitizes_negative_and_non_finite_heights() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -24.0] {
            let (min_e, max_e) = extents(&ExtentInputs {
                toolbar_height: bad,
                bottom_height: bad,
                has_bottom: true,
                expanded_height: Some(bad),
                collapsed_height: Some(bad),
                pinned: false,
                floating: false,
                top_padding: bad,
            });
            assert!(
                min_e.is_finite() && min_e >= 0.0 && max_e.is_finite() && max_e >= min_e,
                "extents must stay finite and non-negative for {bad:?}, got ({min_e}, {max_e})"
            );
        }
    }
}
