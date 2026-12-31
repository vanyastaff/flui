//! [`Material`] — a piece of material: a colored, elevated, shaped surface.
//!
//! # A configuration of one render object
//!
//! `Material` is a thin configuration object over
//! [`flui_sdk::rendering::objects::RenderPhysicalModel`]
//! (`crates/flui-objects/src/proxy/physical_model.rs`), the render object
//! that implements the clip, the shadow, the fill and the side. Its elevation is a shadow
//! the canvas casts, not a lookup table of box shadows.
//!
//! Every [`MaterialShape`] is a rounded rectangle for a given size, so the
//! surface hands its shape down as data
//! ([`SurfaceOutline`](flui_sdk::rendering::objects::SurfaceOutline)): a hit
//! test and a comparison of two shapes build no path.

use std::cell::OnceCell;

use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::PaintValue;
use flui_sdk::painting::paint::Clip;
use flui_sdk::painting::styling::{BorderSide, Color};
use flui_sdk::rendering::BoxProtocol;
use flui_sdk::rendering::objects::RenderPhysicalModel;
use flui_sdk::view::prelude::*;
use flui_sdk::view::{Child, ConfiguredView, RenderObjectContext, impl_render_view};
use flui_sdk::widgets::DefaultTextStyle;

use crate::color_scheme::ColorScheme;
use crate::shape::MaterialShape;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// A colored, elevated, shaped surface.
///
/// See [`Material`]'s docs for what this crate does and does not implement
/// (clipping + elevation + shadow + the theme's body text style: yes;
/// ink-feature registry, implicit animation: named
/// deferrals).
///
/// ```
/// use flui_material::Material;
/// use flui_sdk::painting::styling::Color;
/// use flui_sdk::widgets::Text;
///
/// // Painted the theme's `color_scheme.surface`.
/// let _surface = Material::new().child(Text::new("On the surface"));
/// // Painted a color of its own.
/// let _tinted = Material::new().color(Color::rgb(30, 60, 90)).elevation(2.0);
/// ```
///
/// # Responsibilities
///
/// `Material` clips to a shape, casts the shadow of its elevation, draws a
/// [side](Material::side) along the shape and gives its subtree the theme's
/// body text style. It hosts no ink (splashes, highlights) below its
/// children: see "Scope" below.
///
/// # Surface color
///
/// A `Material` with no [`color`](Material::color) of its own paints the
/// theme's `color_scheme.surface`, depending on the `color_scheme` slot
/// only, so it follows a theme change.
///
/// # Body text style
///
/// Under a [`Theme`], `Material` wraps its child in a
/// `DefaultTextStyle` carrying `text_theme.body_medium`, so plain `Text` on a
/// surface reads as body copy instead of `MaterialApp`'s deliberately loud
/// fallback. `DefaultTextStyle` replaces the enclosing style rather than
/// merging with it, so a component that publishes its own style inside its
/// surface (a `ListTile` title, a dialog's content) still wins. The lookup
/// depends on the `text_theme` slot only. With no `Theme` ancestor nothing is
/// published, and the subtree keeps whatever style it inherited. The style
/// is not animated: `AnimatedTheme` already interpolates `text_theme` frame
/// by frame, and a second animation would trail it.
///
/// # Shadow color
///
/// The shadow an elevation casts is the theme's `color_scheme.shadow` until
/// [`shadow_color`](Material::shadow_color) names another. The M3 tables give
/// an app bar, a navigation bar, a dialog and a drawer a transparent shadow:
/// they stand out by their container color, and those components pass
/// [`Color::TRANSPARENT`].
///
/// # No surface tint
///
/// There is no counterpart of Flutter's `surfaceTintColor`, which mixes a
/// color into the fill by the elevation. Material 3 replaced the mechanism
/// with the surface container roles
/// ([`ColorScheme::surface_container`](crate::ColorScheme::surface_container)
/// and its neighbours), and Flutter's own M3 tables leave it transparent. A
/// surface that should be tinted is given the [`color`](Material::color) it
/// is to have.
///
/// # Scope: no ink-features registry
///
/// A full `Material` also acts as an ink controller: a
/// render object that ink effects (`InkSplash`,
/// `InkHighlight`) register onto and paint through, so a splash can bleed
/// outside its originating `InkWell`'s bounds when the `Material` ancestor
/// is larger. **FLUI has no such registry**: each [`crate::InkWell`] owns its
/// state layer and ripple (`crate::ripple`) and paints them under its child,
/// clipped to its own shape. Consequences:
///
/// - No `Material::of`/`maybeOf` lookup, no `MaterialInkController` trait.
/// - Ink can never visually exceed its own `InkWell`'s bounds, so two
///   adjacent wells never bleed into each other.
/// - M3's splash shader (`InkSparkle`) is not used; the ripple is a
///   geometric wave.
///
/// # Scope: no implicit shape/elevation animation
///
/// Flutter's `_MaterialInterior` (`material.dart`) animates `elevation`,
/// `shadowColor` and `shape` over
/// `Material.animationDuration` using an implicit `AnimatedWidget`-style
/// tween. `Material` here applies every prop change immediately (paint-only,
/// no interpolation) — a named divergence, not an oversight. It can be
/// layered on later as an `AnimatedMaterial` wrapper (mirroring
/// `flui-widgets::animated`'s existing `ImplicitController` machinery)
/// without changing this type's shape.
#[derive(Clone, Debug, StatelessView)]
pub struct Material {
    /// `None` paints the theme's `color_scheme.surface`, resolved in `build`.
    color: Option<PaintValue<Color>>,
    elevation: PaintValue<f64>,
    /// `None` casts the shadow in the theme's `color_scheme.shadow`.
    shadow_color: Option<PaintValue<Color>>,
    shape: MaterialShape,
    side: PaintValue<BorderSide>,
    clip_behavior: Clip,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl Material {
    /// A flat (`elevation: 0`), sharp-cornered (`MaterialShape::rectangle()`),
    /// unclipped (`Clip::None`) surface painted the theme's
    /// [`ColorScheme::surface`](crate::ColorScheme::surface), with every
    /// other parameter left at its default.
    ///
    /// The surface color is Flutter's default for its default
    /// `MaterialType.canvas`: `Material.color ?? theme.canvasColor`
    /// (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/material.dart:457`),
    /// whose Material 3 value is `colorScheme.surface`. FLUI has no
    /// `MaterialType`: a card, a button or a transparent surface sets
    /// its own [`color`](Self::color).
    ///
    /// Without a [`Theme`] ancestor the default is the light baseline
    /// scheme's surface, as Flutter's `Theme.of` falls back to
    /// `ThemeData.fallback()`.
    #[must_use]
    #[track_caller]
    pub fn new() -> Self {
        Self {
            color: None,
            elevation: PaintValue::Fixed(0.0),
            shadow_color: None,
            shape: MaterialShape::default(),
            side: PaintValue::Fixed(BorderSide::NONE),
            clip_behavior: Clip::None,
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Sets the fill color in place of the theme's surface color: a fixed
    /// color, or a [`PaintValue::Live`] value the surface reads at paint and
    /// repaints on when it changes, with no build (ADR-0423 §3).
    #[must_use]
    pub fn color(mut self, color: impl Into<PaintValue<Color>>) -> Self {
        self.color = Some(color.into());
        self
    }

    /// Sets the elevation. Applied straight to the render object with no
    /// snapping or curve — a continuous z-depth, matching Flutter's own
    /// `double elevation` (M3 has no discrete elevation "levels" at the
    /// `Material` layer; token tables like `_surfaceTintElevationOpacities`
    /// operate on the same continuous value). A negative or non-finite
    /// elevation casts no shadow: the render object paints it as `0.0`
    /// (where Flutter asserts `elevation >= 0.0`). A [`PaintValue::Live`]
    /// value is read at paint, as [`color`](Self::color)'s is.
    #[must_use]
    pub fn elevation(mut self, elevation: impl Into<PaintValue<f64>>) -> Self {
        self.elevation = elevation.into();
        self
    }

    /// Sets the color of the shadow the elevation casts, in place of the
    /// theme's [`ColorScheme::shadow`](crate::ColorScheme::shadow).
    /// [`Color::TRANSPARENT`] casts none at any elevation. A
    /// [`PaintValue::Live`] value is read at paint, as [`color`](Self::color)'s
    /// is.
    #[must_use]
    pub fn shadow_color(mut self, color: impl Into<PaintValue<Color>>) -> Self {
        self.shadow_color = Some(color.into());
        self
    }

    /// Sets the surface shape (both the clip boundary and the shape the
    /// shadow is cast from).
    #[must_use]
    pub fn shape(mut self, shape: MaterialShape) -> Self {
        self.shape = shape;
        self
    }

    /// Sets the line along the shape, painted over the fill and under the
    /// child, whose focus ring covers it: an outlined
    /// button's or chip's. None is painted unless given, and it takes no room
    /// in layout. A [`PaintValue::Live`] value is read at paint, as
    /// [`color`](Self::color)'s is.
    #[must_use]
    pub fn side(mut self, side: impl Into<PaintValue<BorderSide>>) -> Self {
        self.side = side.into();
        self
    }

    /// Sets the clip behavior. Defaults to [`Clip::None`], for performance.
    #[must_use]
    pub fn clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Sets the child painted on top of the surface.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }
}

impl Default for Material {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

impl StatelessView for Material {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        let mut child = self.child.clone();
        if child.is_some()
            && let Some(body) = ctx
                .depend_on_field::<Theme, _, _>(ThemeData::FIELD_TEXT_THEME, |text| {
                    text.body_medium.clone().unwrap_or_default()
                })
        {
            child = Child::from_option(
                child
                    .into_inner()
                    .map(|view| DefaultTextStyle::new(body, view)),
            );
        }
        // Depends on the color scheme alone, so a change to another slot of the
        // theme does not rebuild every surface. No `Theme` ancestor: the light
        // baseline, as Flutter's `Theme.of` falls back to
        // `ThemeData.fallback()`.
        // Read at most once, and not at all by a surface that names both colors.
        let scheme = OnceCell::new();
        let scheme = || {
            scheme.get_or_init(|| Theme::color_scheme_of(ctx).unwrap_or_else(ColorScheme::light))
        };
        let color = match &self.color {
            Some(color) => color.clone(),
            None => PaintValue::Fixed(scheme().surface),
        };
        // A surface that stays flat casts nothing, so it does not depend on the
        // scheme for its shadow.
        let flat = matches!(self.elevation, PaintValue::Fixed(elevation)
            if RenderPhysicalModel::shadow_elevation(elevation) == 0.0);
        let shadow_color = match &self.shadow_color {
            Some(color) => color.clone(),
            None if flat => PaintValue::Fixed(Color::TRANSPARENT),
            None => PaintValue::Fixed(scheme().shadow),
        };
        MaterialSurface {
            color,
            elevation: self.elevation.clone(),
            shadow_color,
            shape: self.shape,
            side: self.side.clone(),
            clip_behavior: self.clip_behavior,
            child,
        }
    }
}

/// The render half of [`Material`]: the physical shape it paints, with the
/// child already wrapped in the theme's body text style.
#[derive(Clone, Debug)]
struct MaterialSurface {
    color: PaintValue<Color>,
    elevation: PaintValue<f64>,
    shadow_color: PaintValue<Color>,
    shape: MaterialShape,
    side: PaintValue<BorderSide>,
    clip_behavior: Clip,
    child: Child,
}

impl ConfiguredView for MaterialSurface {
    type Protocol = BoxProtocol;
    type Render = RenderPhysicalModel;

    fn configure(
        &self,
        _ctx: &RenderObjectContext<'_>,
        _shown: Option<&RenderPhysicalModel>,
    ) -> RenderPhysicalModel {
        RenderPhysicalModel::new(self.color.clone())
            .with_elevation(self.elevation.clone())
            .with_shadow_color(self.shadow_color.clone())
            .with_clip_behavior(self.clip_behavior)
            .with_outline(self.shape.outline())
            .with_side(self.side.clone())
    }

    flui_sdk::view::single_child_view_children!();
}

impl_render_view!(MaterialSurface);
