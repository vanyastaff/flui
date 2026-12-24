//! [`Material`] — a piece of material: a colored, elevated, shaped surface.
//!
//! # Wraps the existing render object — no new paint code
//!
//! `Material` is a thin configuration object over
//! [`flui_sdk::rendering::objects::RenderPhysicalShape`] (`RenderPhysicalClip<PathClip>`,
//! `crates/flui-objects/src/proxy/physical_model.rs`) — the render object
//! that already implements clip + `Canvas::draw_shadow` + fill. This mirrors
//! Flutter directly: `Material.build` constructs a `PhysicalModel` or
//! `PhysicalShape` render object (`material.dart`, `_RenderInkFeatures`'s
//! `createRenderObject`), **not** a `kElevationToShadow` lookup table — that
//! table belongs to `BoxShadow`-based widgets (`Card`'s pre-M3 fallback,
//! `PopupMenu`), which `Material` itself has never used. It is not ported
//! here.
//!
//! `Material` always renders through the `RenderPhysicalShape` (path-clip)
//! variant, even for [`MaterialShape::RoundedRect`] — never
//! `RenderPhysicalModel`'s `BoxShape`+`BorderRadius` clip source. Both
//! `MaterialShape` variants resolve to a path via
//! [`MaterialShape::to_path`], registered as one owner-lane path clipper
//! (see [`ClipPath`](crate) 's identical pattern in `flui-widgets`) — so
//! the private surface view's `RenderView::RenderObject` associated type
//! does not need to vary with which shape is configured.

use flui_sdk::foundation::CreationSite;
use flui_sdk::painting::PaintValue;
use flui_sdk::painting::paint::Clip;
use flui_sdk::painting::styling::Color;
use flui_sdk::rendering::BoxProtocol;
use flui_sdk::rendering::objects::{PathClipConfiguration, RenderPhysicalShape};
use flui_sdk::view::prelude::*;
use flui_sdk::view::{Child, RenderView, impl_render_view};
use flui_sdk::widgets::DefaultTextStyle;

use crate::color_scheme::ColorScheme;
use crate::shape::MaterialShape;
use crate::theme::Theme;
use crate::theme_data::ThemeData;

/// A colored, elevated, shaped surface.
///
/// See [`Material`]'s docs for what this crate does and does not implement
/// (clipping + elevation + shadow + the theme's body text style: yes;
/// ink-feature registry, implicit animation, `surfaceTintColor`: named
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
/// `Material` is responsible for four things:
/// clipping to a shape, elevating on the Z axis with a shadow, giving its
/// subtree the theme's body text style, and hosting ink effects
/// (splashes/highlights) below its children. This crate ships the first
/// three; see "Scope" below for the fourth.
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
/// # `surfaceTintColor`: not ported
///
/// `elevation_overlay.dart` (`flutter/flutter@3.50.1 packages/flutter/lib/src/material/elevation_overlay.dart:31`) confirms
/// `ElevationOverlay.applySurfaceTint` is still live in Flutter 3.50.1 — M3
/// components didn't remove the mechanism, they mostly opt out of it by
/// passing `surfaceTintColor: Colors.transparent` in their own
/// `_TokenDefaults` (a per-component default, not a `Material`-level
/// retirement). `Material.surfaceTintColor` also requires a `BuildContext`
/// (`Theme.of(context)`) to resolve `useMaterial3`/elevation opacity, which
/// this crate does not wire up — `Material` reads only the theme's
/// `text_theme` and `color_scheme` slots. Not implementing `surfaceTintColor` is therefore a
/// named deferral (not a "this API is gone" claim), most likely landing
/// alongside a future button family's token defaults.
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
/// `shadowColor`, `surfaceTintColor`, and `shape` over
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
    shape: MaterialShape,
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
            shape: MaterialShape::default(),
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

    /// Sets the surface shape (both the clip boundary and the shape the
    /// shadow is cast from).
    #[must_use]
    pub fn shape(mut self, shape: MaterialShape) -> Self {
        self.shape = shape;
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
            && let Some(body) = Theme::depend_on_fields(ctx, ThemeData::FIELD_TEXT_THEME, |theme| {
                theme.text_theme.body_medium.clone().unwrap_or_default()
            })
        {
            child = Child::from_option(
                child
                    .into_inner()
                    .map(|view| DefaultTextStyle::new(body, view)),
            );
        }
        let color = match &self.color {
            Some(color) => color.clone(),
            // Depends on the color scheme alone, so a change to another
            // slot of the theme does not rebuild every surface.
            // No `Theme` ancestor: the light baseline, as Flutter's `Theme.of`
            // falls back to `ThemeData.fallback()`.
            None => PaintValue::Fixed(
                Theme::color_scheme_of(ctx)
                    .unwrap_or_else(ColorScheme::light)
                    .surface,
            ),
        };
        MaterialSurface {
            color,
            elevation: self.elevation.clone(),
            shape: self.shape,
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
    shape: MaterialShape,
    clip_behavior: Clip,
    child: Child,
}

impl MaterialSurface {
    /// Registers (or re-targets) the owner-lane path clipper that resolves
    /// `self.shape` against the render object's laid-out size each paint —
    /// the same pattern `flui_sdk::widgets::ClipPath` uses for its owner-local
    /// `Fn(Size) -> Path` clipper.
    fn sync_path_clip_target(
        &self,
        ctx: &flui_sdk::view::RenderObjectContext<'_>,
        render_object: &mut RenderPhysicalShape,
    ) -> flui_sdk::rendering::RenderUpdateImpact {
        let shape = self.shape;
        match render_object.path_clip_target() {
            Some(target) => {
                if let Err(error) =
                    ctx.replace_path_clipper(target.clone(), move |size| shape.to_path(size))
                {
                    tracing::warn!(?error, "Material shape clipper replacement failed");
                    flui_sdk::rendering::RenderUpdateImpact::NONE
                } else {
                    render_object.set_path_clip_target(Some(target))
                }
            }
            None => match ctx.register_path_clipper(move |size| shape.to_path(size)) {
                Ok(target) => render_object.set_path_clip_target(Some(target)),
                Err(error) => {
                    tracing::debug!(
                        ?error,
                        "Material mounted without an active interaction lane; \
                         shape clip will not be resolved"
                    );
                    flui_sdk::rendering::RenderUpdateImpact::NONE
                }
            },
        }
    }

    fn path_clip_configuration(&self) -> PathClipConfiguration {
        match self.shape {
            MaterialShape::RoundedRect(radius) => PathClipConfiguration::RoundedRect(radius),
            MaterialShape::Stadium => PathClipConfiguration::Stadium,
        }
    }
}

impl RenderView for MaterialSurface {
    type Protocol = BoxProtocol;
    type RenderObject = RenderPhysicalShape;

    fn create_render_object(
        &self,
        ctx: &flui_sdk::view::RenderObjectContext<'_>,
    ) -> Self::RenderObject {
        let mut render_object = RenderPhysicalShape::new(self.color.clone())
            .with_elevation(self.elevation.clone())
            .with_clip_behavior(self.clip_behavior)
            .with_path_clip_configuration(self.path_clip_configuration());
        // Creation is not a mounted update; the initial target is already
        // reflected in the new render object's first frame.
        let _initial_target_impact = self.sync_path_clip_target(ctx, &mut render_object);
        render_object
    }

    fn update_render_object(
        &self,
        ctx: &flui_sdk::view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) -> flui_sdk::rendering::RenderUpdateImpact {
        let mut impact = render_object.set_color(self.color.clone());
        impact |= render_object.set_elevation(self.elevation.clone());
        impact |= render_object.set_clip_behavior(self.clip_behavior);
        let shape_impact =
            render_object.set_path_clip_configuration(self.path_clip_configuration());
        if !shape_impact.is_none() {
            impact |= self.sync_path_clip_target(ctx, render_object);
            impact |= shape_impact;
        }
        impact
    }

    fn did_unmount_render_object(
        &self,
        ctx: &flui_sdk::view::RenderObjectContext<'_>,
        render_object: &mut Self::RenderObject,
    ) {
        if let Some(target) = render_object.path_clip_target() {
            if let Err(error) = ctx.unregister_path_clipper(target) {
                tracing::debug!(?error, "Material shape clipper unregistration failed");
            }
            // Unmount has no owner-side update application; unregistering
            // removes the target before the render node is disposed.
            let _unmount_target_impact = render_object.set_path_clip_target(None);
        }
    }

    flui_sdk::view::single_child_view_children!();
}

impl_render_view!(MaterialSurface);
