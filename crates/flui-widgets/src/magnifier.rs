//! [`RawMagnifier`]: a loupe that shows what is painted behind it, enlarged.

use std::any::Any;

use flui_foundation::CreationSite;
use flui_foundation::geometry::{DevicePixelRatio, Offset, Point, RRect, Radius, Rect, Size};
use flui_objects::StackFit;
use flui_painting::BoxShape;
use flui_painting::paint::{Clip, ClipOp, ImageFilter, ImageSampling, ImageTransform, Path};
use flui_painting::styling::{
    Border, BorderRadius, BorderSide, BoxDecoration, BoxShadow, DecorationPaintOptions,
};
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_view::prelude::{BuildContext, StatelessView};
use flui_view::{BoxedView, Child, IntoView, ViewExt};

use crate::{
    BackdropFilter, ClipOval, ClipRRect, CustomPaint, DecoratedBox, LayoutBuilder, SizedBox, Stack,
};

/// How many times a [`RawMagnifier`] enlarges: finite and above zero.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MagnifierScale(f64);

/// A [`MagnifierScale`] that is not finite or not above zero.
#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("a magnifier's scale must be finite and above zero, not {0}")]
pub struct InvalidMagnifierScale(pub f64);

impl MagnifierScale {
    /// `scale` times.
    ///
    /// # Errors
    ///
    /// [`InvalidMagnifierScale`] for a `scale` that is NaN, infinite, zero
    /// or negative.
    pub fn try_new(scale: f64) -> Result<Self, InvalidMagnifierScale> {
        if scale.is_finite() && scale > 0.0 {
            Ok(Self(scale))
        } else {
            Err(InvalidMagnifierScale(scale))
        }
    }

    /// The factor.
    #[must_use]
    pub fn get(self) -> f64 {
        self.0
    }
}

/// The outline of a [`RawMagnifier`]: what it clips the enlarged backdrop
/// to, and what its [`MagnifierDecoration`] follows.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
#[non_exhaustive]
pub enum MagnifierShape {
    /// The circle centred in the box, as wide as its shorter side.
    #[default]
    Circle,
    /// The box with its corners rounded by `radius`.
    RoundedRect {
        /// The corner radius.
        radius: f64,
    },
    /// The box with fully rounded ends.
    Capsule,
}

/// What a [`RawMagnifier`] draws at its edge, in its shape: a border and
/// shadows.
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub struct MagnifierDecoration {
    /// The line along the outline.
    pub border: Option<BorderSide>,
    /// The shadows the magnifier casts: outside its shape, never over what it
    /// shows, or inside it for an inset one.
    pub shadows: Vec<BoxShadow>,
}

impl MagnifierDecoration {
    /// No border and no shadow.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The line along the outline.
    #[must_use]
    pub fn border(mut self, side: BorderSide) -> Self {
        self.border = Some(side);
        self
    }

    /// Adds a shadow.
    #[must_use]
    pub fn shadow(mut self, shadow: BoxShadow) -> Self {
        self.shadows.push(shadow);
        self
    }
}

/// A loupe of a fixed size that shows the painting behind it enlarged.
///
/// The point [`focal_offset`](Self::focal_offset) away from its centre is
/// shown at its centre, [`MagnifierScale`] times larger, read with linear
/// sampling. The enlarged backdrop is clipped to its [`MagnifierShape`], and
/// its child, if any, paints over it. It takes hits and shows to assistive
/// technology as its child does: a selection's loupe wraps it in
/// [`IgnorePointer`](crate::IgnorePointer) and
/// [`ExcludeSemantics`](crate::ExcludeSemantics).
///
/// A size or an offset that makes the enlargement non-finite draws the
/// shape without the backdrop, and logs an error.
///
/// It is built for the size it is laid out at, as a [`LayoutBuilder`] is, so it has no dry
/// layout, and no intrinsic size along a side asked for as infinite.
#[derive(Clone, Debug, StatelessView)]
pub struct RawMagnifier {
    size: Size<f64>,
    scale: MagnifierScale,
    focal_offset: Offset<f64>,
    shape: MagnifierShape,
    decoration: MagnifierDecoration,
    child: Child,
    #[view(site)]
    site: CreationSite,
}

impl RawMagnifier {
    /// A circular loupe of `size`, enlarging `scale` times what is under
    /// its centre.
    #[must_use]
    #[track_caller]
    pub fn new(size: Size<f64>, scale: MagnifierScale) -> Self {
        Self {
            size,
            scale,
            focal_offset: Offset::ZERO,
            shape: MagnifierShape::Circle,
            decoration: MagnifierDecoration::new(),
            child: Child::empty(),
            site: CreationSite::here(),
        }
    }

    /// Shows the point `offset` away from the centre, in place of the one
    /// under it: a loupe above a finger shows what the finger covers.
    #[must_use]
    pub fn focal_offset(mut self, offset: Offset<f64>) -> Self {
        self.focal_offset = offset;
        self
    }

    /// The outline. Defaults to [`MagnifierShape::Circle`].
    #[must_use]
    pub fn shape(mut self, shape: MagnifierShape) -> Self {
        self.shape = shape;
        self
    }

    /// The border along the edge and the shadows it casts. An outer shadow
    /// falls outside the outline and never over what the magnifier shows.
    #[must_use]
    pub fn decoration(mut self, decoration: MagnifierDecoration) -> Self {
        self.decoration = decoration;
        self
    }

    /// Painted over the enlarged backdrop, inside the outline.
    #[must_use]
    pub fn child(mut self, child: impl IntoView) -> Self {
        self.child = Child::some(child.into_view());
        self
    }

    /// The transform of a loupe of `size` that shows the point `focal_offset` from the centre at
    /// the centre, `scale` times larger: `p ↦ c + s·(p − (c + f))`.
    fn filter(&self, size: Size<f64>) -> Option<ImageFilter> {
        let s = self.scale.get();
        let centre = Point::new(size.width / 2.0, size.height / 2.0);
        let focal = Point::new(
            centre.x + self.focal_offset.dx,
            centre.y + self.focal_offset.dy,
        );
        match ImageTransform::try_new(
            s,
            0.0,
            0.0,
            s,
            centre.x - s * focal.x,
            centre.y - s * focal.y,
        ) {
            Ok(transform) => Some(ImageFilter::Transform {
                transform,
                sampling: ImageSampling::Linear,
            }),
            Err(error) => {
                tracing::error!(
                    ?size,
                    focal_offset = ?self.focal_offset,
                    %error,
                    "a RawMagnifier cannot enlarge"
                );
                None
            }
        }
    }

    fn clip(&self, size: Size<f64>, content: BoxedView) -> BoxedView {
        let Size { width, height } = size;
        match self.shape {
            MagnifierShape::Circle => {
                let side = width.min(height);
                ClipOval::new()
                    .clipper(Rect::from_xywh(
                        (width - side) / 2.0,
                        (height - side) / 2.0,
                        side,
                        side,
                    ))
                    .child(content)
                    .boxed()
            }
            MagnifierShape::RoundedRect { radius } => {
                ClipRRect::circular(radius).child(content).boxed()
            }
            MagnifierShape::Capsule => ClipRRect::circular(width.min(height) / 2.0)
                .child(content)
                .boxed(),
        }
    }

    /// `decoration` in the outline's shape at `size`.
    fn shaped(&self, size: Size<f64>, mut decoration: BoxDecoration) -> BoxDecoration {
        match self.shape {
            MagnifierShape::Circle => decoration.shape = BoxShape::Circle,
            MagnifierShape::RoundedRect { radius } => {
                decoration.border_radius = Some(BorderRadius::all(Radius::circular(radius)));
            }
            MagnifierShape::Capsule => {
                let radius = size.width.min(size.height) / 2.0;
                decoration.border_radius = Some(BorderRadius::all(Radius::circular(radius)));
            }
        }
        decoration
    }

    /// The shadows cast outside the outline, cut out of it: they are painted
    /// over the enlarged backdrop, which they must not darken, and painted
    /// under it they would be enlarged with it.
    fn cast_shadows(&self, size: Size<f64>) -> Option<BoxedView> {
        let shadows: Vec<BoxShadow> = self
            .decoration
            .shadows
            .iter()
            .filter(|shadow| !shadow.inset)
            .copied()
            .collect();
        (!shadows.is_empty()).then(|| {
            let painter = CastShadows {
                decoration: self.shaped(size, BoxDecoration::new().set_box_shadow(Some(shadows))),
            };
            CustomPaint::new()
                .foreground_painter(painter)
                .child(SizedBox::expand())
                .boxed()
        })
    }

    /// The magnifier laid out at `size`: the enlargement, the glass, its shadows and its border
    /// all follow that one size, which is not the requested one where the parent's constraints
    /// do not allow it.
    fn laid_out(&self, size: Size<f64>) -> impl IntoView + use<> {
        let content = match self.child.clone().into_inner() {
            Some(child) => child,
            None => SizedBox::expand().boxed(),
        };
        let content = match self.filter(size) {
            Some(filter) => BackdropFilter::new(filter).child(content).boxed(),
            None => content,
        };
        let mut layers = vec![self.clip(size, content)];
        layers.extend(self.cast_shadows(size));
        layers.extend(self.outline(size));
        Stack::new(layers).fit(StackFit::Expand)
    }

    /// The border and the shadows cast inside the outline.
    fn outline(&self, size: Size<f64>) -> Option<BoxedView> {
        let MagnifierDecoration { border, shadows } = &self.decoration;
        let inner: Vec<BoxShadow> = shadows
            .iter()
            .filter(|shadow| shadow.inset)
            .copied()
            .collect();
        if border.is_none() && inner.is_empty() {
            return None;
        }
        let mut decoration = BoxDecoration::new();
        decoration.border = border.map(Border::all);
        decoration.box_shadow = (!inner.is_empty()).then_some(inner);
        Some(
            DecoratedBox::new(self.shaped(size, decoration))
                .child(SizedBox::expand())
                .boxed(),
        )
    }
}

/// Paints a decoration's outer shadows everywhere but inside its shape.
#[derive(Debug, PartialEq)]
struct CastShadows {
    decoration: BoxDecoration,
}

impl CustomPainter for CastShadows {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let size = ctx.size();
        let rect = Rect::from_xywh(0.0, 0.0, size.width, size.height);
        let canvas = ctx.canvas();
        canvas.save();
        match (self.decoration.shape, self.decoration.border_radius) {
            // The circle's own path, which clips where it stands: a sharp circle's shadow is
            // drawn there, where a rounded rectangle is fitted to the device grid
            // (ADR-0425 §4) and would leave a wider ring on one side.
            (BoxShape::Circle, _) => canvas.clip_path_with(
                &Path::circle(rect.center(), size.width.min(size.height) / 2.0),
                ClipOp::Difference,
                Clip::AntiAlias,
            ),
            (BoxShape::Rectangle, radii) => {
                let radii = radii.unwrap_or_default();
                let outline = RRect::from_rect_and_corners(
                    rect,
                    radii.top_left,
                    radii.top_right,
                    radii.bottom_right,
                    radii.bottom_left,
                );
                canvas.clip_rrect_with(outline, ClipOp::Difference, Clip::AntiAlias);
            }
        }
        self.decoration.paint(
            canvas,
            rect,
            DevicePixelRatio::ONE,
            DecorationPaintOptions::default(),
        );
        canvas.restore();
    }

    fn writes_text(&self) -> bool {
        false
    }

    fn should_repaint(&self, old: &dyn CustomPainter) -> bool {
        (old as &dyn Any).downcast_ref::<Self>() != Some(self)
    }
}

impl StatelessView for RawMagnifier {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        let magnifier = self.clone();
        SizedBox::new(self.size.width, self.size.height).child(LayoutBuilder::new(
            move |_ctx, constraints| magnifier.laid_out(constraints.biggest()),
        ))
    }
}
