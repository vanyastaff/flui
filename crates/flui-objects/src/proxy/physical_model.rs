//! [`RenderPhysicalModel`] and [`RenderPhysicalShape`]: a surface that casts a shadow, is filled,
//! and cuts its child to its outline.
//!
//! The two are one configuration, [`RenderPhysicalClip`], over how the outline follows from the
//! size: a [`SurfaceOutline`], which is data, or a [`PathClip`], which runs a function of the
//! application. An outline here is more than a [`ClipShape`](super::clip::ClipShape), which answers a
//! clip alone: the surface also fills it and casts its shadow from it.
//!
//! - **The child is hit inside the outline under every clip behaviour**, [`Clip::None`] included,
//!   so a round surface is not hit in the corners of its box.
//! - **[`Clip::None`] is the default**, unlike the other clips.

use std::fmt;

use flui_foundation::Single;
use flui_foundation::geometry::{Point, RRect, Radius, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect, Unit, Value};
use flui_painting::paint::{Clip, Paint, Path};
use flui_painting::styling::{
    Border, BorderRadius, BorderRadiusExt, BorderSide, BoxDecoration, Color, DecorationPaintOptions,
};
use flui_painting::{Canvas, PaintValue};
use flui_rendering::context::PaintContext;
use flui_rendering::layout::{Hooks, LaidOutNode, Render, RenderConfig, Through, Watched};
use flui_rendering::traits::{PaintClip, read_path_clip, resolve_path_clip};

use super::clip::PathClip;
use super::surface_paint::SurfacePaint;
use crate::shown::seen_otherwise;

/// The outline of a surface at one size: an [`RRect`] or a [`Path`].
pub trait PhysicalClipShape: 'static {
    /// The path [`Canvas::draw_shadow`] casts against.
    fn shadow_path(&self) -> Path;

    /// Fills the outline.
    fn fill(&self, canvas: &mut Canvas, paint: &Paint);

    /// The rounded rectangle a [side](RenderPhysicalModel::with_side) runs along; a path has none.
    fn sided(&self) -> Option<RRect> {
        None
    }

    /// The clip to the outline.
    fn to_paint_clip(self, behavior: Clip) -> PaintClip;
}

/// The engine draws and clips by a rectangle for less than by one with corners.
impl PhysicalClipShape for RRect {
    fn shadow_path(&self) -> Path {
        Path::from_rrect(*self)
    }

    fn fill(&self, canvas: &mut Canvas, paint: &Paint) {
        if self.is_rect() {
            canvas.draw_rect(self.rect, paint);
        } else {
            canvas.draw_rrect(*self, paint);
        }
    }

    fn sided(&self) -> Option<RRect> {
        Some(*self)
    }

    fn to_paint_clip(self, behavior: Clip) -> PaintClip {
        if self.is_rect() {
            PaintClip::Rect {
                rect: self.rect,
                behavior,
            }
        } else {
            PaintClip::RRect {
                rrect: self.into(),
                behavior,
            }
        }
    }
}

impl PhysicalClipShape for Path {
    fn shadow_path(&self) -> Path {
        self.clone()
    }

    fn fill(&self, canvas: &mut Canvas, paint: &Paint) {
        canvas.draw_path(self, paint);
    }

    fn to_paint_clip(self, behavior: Clip) -> PaintClip {
        PaintClip::Path {
            path: self,
            behavior,
        }
    }
}

/// How the outline of a surface follows from its size.
pub trait PhysicalClipSource: Clone + PartialEq + fmt::Debug + 'static {
    /// The outline at one size.
    type Shape: PhysicalClipShape;

    /// The name of the render object in diagnostics.
    const DIAGNOSTIC_NAME: &'static str;

    /// The outline of a box of `size` whose corner is the origin.
    fn compute_clip(&self, size: Size) -> Self::Shape;

    /// [`compute_clip`](Self::compute_clip) for the paint, which asks a function of the application
    /// anew. A hit test between two paints reads what the last one drew.
    fn painted_clip(&self, size: Size) -> Self::Shape {
        self.compute_clip(size)
    }

    /// Writes the fields of this source after those every surface has.
    fn inspect_extra(&self, out: &mut Fields<'_>);
}

/// The outline of a surface as a function of its size, held as data: a
/// [`RenderPhysicalModel`] compares two with `==`, and tests a point or fills
/// the shape without building a path.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum SurfaceOutline {
    /// A rectangle with a radius for each corner, reduced together where they do not fit.
    Rounded(BorderRadius),
    /// A rectangle whose ends are half circles: the radius is half the shorter side.
    Stadium,
    /// The ellipse that touches the four sides.
    Oval,
}

impl SurfaceOutline {
    /// Sharp corners.
    pub const RECTANGLE: Self = Self::Rounded(BorderRadius::ZERO);

    /// The outline of a box of `size` whose corner is the origin.
    #[must_use]
    pub fn resolve(self, size: Size) -> RRect {
        let rect = Rect::from_origin_size(Point::ZERO, size);
        match self {
            Self::Rounded(radius) => RRect::from_rect_and_corners(
                rect,
                radius.top_left,
                radius.top_right,
                radius.bottom_right,
                radius.bottom_left,
            )
            .normalized(),
            Self::Stadium => RRect::from_rect_and_radius(
                rect,
                Radius::circular(size.width.min(size.height) / 2.0),
            ),
            Self::Oval => RRect::from_rect_xy(rect, rect.width() * 0.5, rect.height() * 0.5),
        }
    }
}

impl Default for SurfaceOutline {
    fn default() -> Self {
        Self::RECTANGLE
    }
}

impl PhysicalClipSource for SurfaceOutline {
    type Shape = RRect;
    const DIAGNOSTIC_NAME: &'static str = "RenderPhysicalModel";

    fn compute_clip(&self, size: Size) -> RRect {
        self.resolve(size)
    }

    fn inspect_extra(&self, out: &mut Fields<'_>) {
        out.value(
            "outline",
            Value::Variant {
                ty: "SurfaceOutline",
                name: match self {
                    Self::Rounded(_) => "Rounded",
                    Self::Stadium => "Stadium",
                    Self::Oval => "Oval",
                },
            },
        );
        let Self::Rounded(radius) = self else {
            return;
        };
        for (name, corner) in [
            ("border_radius_top_left", radius.top_left),
            ("border_radius_top_right", radius.top_right),
            ("border_radius_bottom_right", radius.bottom_right),
            ("border_radius_bottom_left", radius.bottom_left),
        ] {
            out.field(name, &Size::new(corner.x, corner.y))
                .unit(Unit::LogicalPx);
        }
    }
}

/// [`RenderPhysicalShape`]'s clip source: the path a function gives, the whole box without one.
impl PhysicalClipSource for PathClip {
    type Shape = Path;
    const DIAGNOSTIC_NAME: &'static str = "RenderPhysicalShape";

    fn compute_clip(&self, size: Size) -> Path {
        match self.target() {
            Some(target) => read_path_clip(target.clone(), size),
            None => Path::rectangle(Rect::from_origin_size(Point::ZERO, size)),
        }
    }

    fn painted_clip(&self, size: Size) -> Path {
        match self.target() {
            Some(target) => resolve_path_clip(target.clone(), size),
            None => self.compute_clip(size),
        }
    }

    fn inspect_extra(&self, out: &mut Fields<'_>) {
        out.field("custom_clipper", &self.target().is_some())
            .default(&false);
    }
}

/// A surface: its shadow, its fill, and its child cut to an outline derived from `C`. A box without
/// a child is a surface too, unless it has no area.
///
/// The elevation, the fill colour and the shadow colour are each a [`PaintValue`]: fixed, or read
/// at paint from a source its owner writes, whose change repaints and lays nothing out (ADR-0423
/// §3).
///
/// ```
/// use flui_objects::{RenderPhysicalModel, SurfaceOutline};
/// use flui_painting::paint::Clip;
/// use flui_painting::styling::Color;
///
/// let surface = RenderPhysicalModel::new(Color::WHITE)
///     .with_outline(SurfaceOutline::Stadium)
///     .with_elevation(4.0)
///     .with_clip_behavior(Clip::AntiAlias);
/// assert_eq!(surface.elevation(), 4.0);
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderPhysicalClip<C: PhysicalClipSource> {
    #[affects(by = seen_otherwise)]
    clip_source: C,
    #[affects(by = seen_otherwise)]
    clip_behavior: Clip,
    #[affects(paint)]
    surface: Watched<SurfacePaint>,
}

/// The surface whose outline is a [`SurfaceOutline`].
pub type RenderPhysicalModel = RenderPhysicalClip<SurfaceOutline>;

/// The surface whose outline is a path, given by a function of the application.
pub type RenderPhysicalShape = RenderPhysicalClip<PathClip>;

impl<C: PhysicalClipSource> RenderPhysicalClip<C> {
    fn of(clip_source: C, color: PaintValue<Color>) -> Self {
        Self {
            clip_source,
            clip_behavior: Clip::None,
            surface: Watched::new(SurfacePaint::new(color)),
        }
    }

    fn with_surface(mut self, change: impl FnOnce(SurfacePaint) -> SurfacePaint) -> Self {
        self.surface = Watched::new(change(self.surface.source().clone()));
        self
    }

    /// The elevation a surface paints for a requested `elevation`: the value itself when it is
    /// finite and positive, else `0.0`, no shadow. No finite blur stands for `+∞`, and a
    /// shadow that covers the whole canvas is never what a caller meant.
    ///
    /// The surface applies it to every elevation it reads; an owner that writes a live elevation
    /// applies it too, so its source notifies only for a change the surface paints.
    #[must_use]
    pub fn shadow_elevation(elevation: f64) -> f64 {
        super::surface_paint::shadow_elevation(elevation)
    }

    /// How far above what lies under it the surface is, which its shadow shows; `0.0`, no shadow,
    /// unless given. Painted as [`shadow_elevation`](Self::shadow_elevation) says.
    #[must_use]
    pub fn with_elevation(self, elevation: impl Into<PaintValue<f64>>) -> Self {
        self.with_surface(|surface| surface.with_elevation(elevation.into()))
    }

    /// The fill colour.
    #[must_use]
    pub fn with_color(self, color: impl Into<PaintValue<Color>>) -> Self {
        self.with_surface(|surface| surface.with_color(color.into()))
    }

    /// The colour of the shadow; opaque black unless given.
    #[must_use]
    pub fn with_shadow_color(self, shadow_color: impl Into<PaintValue<Color>>) -> Self {
        self.with_surface(|surface| surface.with_shadow_color(shadow_color.into()))
    }

    /// How the edge the child is cut by is drawn; [`Clip::None`], unless given, cuts no picture.
    #[must_use]
    pub fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// The elevation to paint now: finite and not negative.
    #[must_use]
    pub fn elevation(&self) -> f64 {
        self.surface.source().elevation()
    }

    /// The fill colour to paint now.
    #[must_use]
    pub fn color(&self) -> Color {
        self.surface.source().color()
    }

    /// The colour of the shadow to paint now.
    #[must_use]
    pub fn shadow_color(&self) -> Color {
        self.surface.source().shadow_color()
    }

    /// How the edge the child is cut by is drawn.
    #[must_use]
    pub const fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// The clip of the child in a box of `size`, for a reader beside the paint.
    fn child_clip(&self, size: Size) -> PaintClip {
        self.clip_source
            .compute_clip(size)
            .to_paint_clip(self.clip_behavior)
    }
}

impl RenderPhysicalClip<SurfaceOutline> {
    /// A rectangle filled with `color`, without a shadow, that does not cut its child.
    #[must_use]
    pub fn new(color: impl Into<PaintValue<Color>>) -> Self {
        Self::of(SurfaceOutline::RECTANGLE, color.into())
    }

    /// The outline.
    #[must_use]
    pub const fn with_outline(mut self, outline: SurfaceOutline) -> Self {
        self.clip_source = outline;
        self
    }

    /// The outline.
    #[must_use]
    pub const fn outline(&self) -> SurfaceOutline {
        self.clip_source
    }

    /// The line along the outline, painted over the fill and under the child, so a focus ring in the
    /// child covers it: none unless given. It takes no room
    /// in layout. Its width is a whole number of device pixels, and
    /// [`stroke_align`](BorderSide::stroke_align) says how much of it lies outside.
    #[must_use]
    pub fn with_side(self, side: impl Into<PaintValue<BorderSide>>) -> Self {
        self.with_surface(|surface| surface.with_side(side.into()))
    }

    /// The line along the outline to paint now.
    #[must_use]
    pub fn side(&self) -> BorderSide {
        self.surface.source().side()
    }
}

impl RenderPhysicalClip<PathClip> {
    /// The whole box filled with `color`, without a shadow, that does not cut its child.
    #[must_use]
    pub fn new(color: impl Into<PaintValue<Color>>) -> Self {
        Self::of(PathClip::default(), color.into())
    }

    /// The path the surface has for its outline. The function that gives it stays in the owner lane.
    #[must_use]
    pub fn with_path_clip(mut self, path_clip: PathClip) -> Self {
        self.clip_source = path_clip;
        self
    }

    /// The path the surface has for its outline.
    #[must_use]
    pub const fn path_clip(&self) -> &PathClip {
        &self.clip_source
    }
}

impl<C: PhysicalClipSource> Inspect for RenderPhysicalClip<C> {
    fn kind(&self) -> &'static str {
        C::DIAGNOSTIC_NAME
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("elevation", &self.elevation())
            .unit(Unit::LogicalPx);
        out.field("color", &self.color());
        out.field("shadow_color", &self.shadow_color());
        out.field("clip_behavior", &self.clip_behavior);
        let side = self.surface.source().side();
        if side.is_visible() {
            out.field("side_color", &side.color);
            out.field("side_width", &side.width).unit(Unit::LogicalPx);
        }
        self.clip_source.inspect_extra(out);
    }
}

impl<C: PhysicalClipSource> Render for RenderPhysicalClip<C> {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(paint_surface)
        .hit_shape(|laid_out_node, at| {
            laid_out_node
                .node
                .child_clip(laid_out_node.size)
                .contains(Point::new(at.dx, at.dy))
        })
        .clip_child(|laid_out_node| Some(laid_out_node.node.child_clip(laid_out_node.size)));
}

/// Flutter 3.50.3's `RenderPhysicalModel.paint` returns before the shadow when its child is null,
/// so a sized `PhysicalModel` without one shows nothing there
/// (`packages/flutter/lib/src/rendering/proxy_box.dart:2205`); here it is a surface.
fn paint_surface<C: PhysicalClipSource>(
    laid_out_node: &LaidOutNode<'_, RenderPhysicalClip<C>>,
    ctx: &mut PaintContext<'_, Single>,
) {
    let node = laid_out_node.node;
    let has_child = ctx.child_count() != 0;
    if !has_child && laid_out_node.size.is_empty() {
        return;
    }
    let outline = node.clip_source.painted_clip(laid_out_node.size);
    let side = node.surface.source().side();
    let sided = outline
        .sided()
        .filter(|_| side.is_visible() && !side.color.is_transparent());
    let elevation = node.elevation();
    let shadow_color = node.shadow_color();
    // A transparent shadow, the default of several Material surfaces, records nothing.
    if elevation != 0.0 && !shadow_color.is_transparent() {
        ctx.canvas()
            .draw_shadow(&outline.shadow_path(), shadow_color, elevation);
    }
    // Under a save layer the fill goes inside the clip: the same edge is not anti-aliased twice.
    // Not with a line that reaches out of the outline, which the clip would cut.
    let fill = Paint::fill(node.color());
    let reaches_out = sided.is_some() && side.stroke_align > 0.0;
    let fills_inside =
        has_child && node.clip_behavior == Clip::AntiAliasWithSaveLayer && !reaches_out;
    if !fills_inside {
        outline.fill(ctx.canvas(), &fill);
        if let Some(outline) = sided {
            paint_side(ctx, outline, side);
        }
    }
    if has_child {
        ctx.with_clip(outline.to_paint_clip(node.clip_behavior), |ctx| {
            if fills_inside {
                ctx.canvas().draw_paint(&fill);
                if let Some(outline) = sided {
                    paint_side(ctx, outline, side);
                }
            }
            ctx.paint_child();
        });
    }
}

/// The corners of `outline` as a decorated box takes them: none for a rectangle, which costs less
/// to draw.
pub(crate) fn decorated_corners(outline: RRect) -> Option<BorderRadius> {
    (!outline.is_rect()).then(|| {
        BorderRadius::new(
            outline.top_left,
            outline.top_right,
            outline.bottom_right,
            outline.bottom_left,
        )
    })
}

/// Paints `side` along `outline` as a decorated box paints its border.
fn paint_side(ctx: &mut PaintContext<'_, Single>, outline: RRect, side: BorderSide) {
    let ratio = ctx.device_pixel_ratio();
    BoxDecoration::new()
        .set_border_radius(decorated_corners(outline))
        .set_border(Some(Border::all(side)))
        .paint(
            ctx.canvas(),
            outline.rect,
            ratio,
            DecorationPaintOptions::default(),
        );
}
