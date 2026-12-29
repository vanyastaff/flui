//! [`MaterialShape`] — the minimal shape vocabulary [`crate::material::Material`]
//! clips and paints its surface to.

use flui_sdk::{
    geometry::{RRect, Radius, Size},
    painting::CustomPaintContext,
    painting::styling::{
        Border, BorderRadius, BorderSide, BoxDecoration, Color, DecorationPaintOptions,
    },
    rendering::objects::SurfaceOutline,
};

/// The shape a [`crate::material::Material`] surface clips and paints to.
///
/// Each variant is a rounded rectangle once the [`Size`] is known
/// ([`to_rrect`](Self::to_rrect)): the corners of a [`Stadium`](Self::Stadium) follow the
/// shorter side.
///
/// # Scope
///
/// A surface's shape is resolved (M3's pill-shaped stadium, or a rectangle)
/// into a path at paint time. FLUI ships the two concrete shapes
/// `Material` actually needs today — a plain/rounded rectangle and the M3
/// stadium (pill) shape — rather than the full `ShapeBorder` hierarchy
/// (`RoundedRectangleBorder`, `CircleBorder`, `ContinuousRectangleBorder`,
/// `StarBorder`, a user's own `ShapeBorder` subclass, …). [`MaterialShape`]
/// is `#[non_exhaustive]` so more shapes can be added without a breaking
/// change; a `ShapeBorder`-equivalent open trait is a larger, deliberately
/// deferred design (see the crate-level scope note in `material.rs`).
///
/// # Named deferral: `OutlinedBorder` sides
///
/// A full `ShapeBorder`/`OutlinedBorder` hierarchy also carries a
/// `BorderSide` (stroke color/width/style) rendered on top of the fill.
/// [`MaterialShape`] is fill-and-clip-only — no
/// side is drawn. `Material.shape`'s border painting is deferred to when a
/// component actually needs an outlined surface (M3's `OutlinedButton`,
/// not yet built).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum MaterialShape {
    /// A rectangle with per-corner radii — a zero [`BorderRadius`] is a
    /// plain sharp-cornered rectangle (the canvas-material default).
    RoundedRect(BorderRadius),
    /// A pill shape: both ends fully rounded to a semicircle whose radius is
    /// half the shortest side — the M3 default shape for filled buttons.
    Stadium,
}

impl MaterialShape {
    /// A plain, sharp-cornered rectangle — [`MaterialShape`]'s default.
    #[must_use]
    pub fn rectangle() -> Self {
        Self::RoundedRect(BorderRadius::all(Radius::ZERO))
    }

    /// The outline [`crate::material::Material`] gives its surface.
    pub(crate) const fn outline(self) -> SurfaceOutline {
        match self {
            Self::RoundedRect(radius) => SurfaceOutline::Rounded(radius),
            Self::Stadium => SurfaceOutline::Stadium,
        }
    }

    /// This shape for a box of `size` whose corner is the origin.
    #[must_use]
    pub fn to_rrect(self, size: Size) -> RRect {
        self.outline().resolve(size)
    }
}

impl Default for MaterialShape {
    /// [`Self::rectangle`].
    fn default() -> Self {
        Self::rectangle()
    }
}

/// Paints `side` around `shape`, over `fill`, as a decorated box paints its border: at a whole
/// number of device pixels and where [`BorderSide::stroke_align`] puts it.
///
/// The one form of a ring in the painters of this crate: a ring between a shape and a copy of it
/// moved in by the authored width takes neither.
pub(crate) fn paint_outlined(
    ctx: &mut CustomPaintContext<'_>,
    shape: RRect,
    fill: Option<Color>,
    side: BorderSide,
) {
    let ratio = ctx.device_pixel_ratio();
    let radii = BorderRadius::new(
        shape.top_left,
        shape.top_right,
        shape.bottom_right,
        shape.bottom_left,
    );
    BoxDecoration::new()
        .set_color(fill)
        .set_border_radius(Some(radii))
        .set_border(Some(Border::all(side)))
        .paint(
            ctx.canvas(),
            shape.rect,
            ratio,
            DecorationPaintOptions::default(),
        );
}
