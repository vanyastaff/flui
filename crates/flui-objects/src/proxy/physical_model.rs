//! `RenderPhysicalModel` / `RenderPhysicalShape` — a clipped, shadow-casting,
//! filled surface around a single child.
//!
//! # Shape
//!
//! The two variants share their entire paint recipe, hit-test
//! recipe, and four field-level setters; only how the clip shape is
//! derived from `size` differs: a [`SurfaceOutline`], which is data, or an
//! owner-lane [`PathClipTarget`], which runs a function of the application.
//! That is collapsed to one generic body,
//! [`RenderPhysicalClip<C>`], monomorphised via [`RenderPhysicalModel`]
//! and [`RenderPhysicalShape`].
//!
//! Deliberately **not** built on [`super::clip::ClipGeometry`]: that trait's
//! `default_for_size(size: Size) -> Self` is a pure function of size alone,
//! with no room for the outline of a `RenderPhysicalModel`
//! instance, and it carries no shadow/fill vocabulary (plain
//! clips never draw a shape, only clip). [`PhysicalClipSource`] and
//! [`PhysicalClipShape`] are a small, local trait pair scoped to exactly
//! this family instead.
//!
//! # Design notes
//!
//! - **Hit-test always tests the clip shape for both variants.** Gating the
//!   test on a custom clipper being present would mean it never engages for
//!   `RenderPhysicalModel` (which has no public clipper), and a circular one
//!   would hit-test as its full bounding box. Instead the
//!   [`super::clip::RenderClip`] convention (always test the shape) applies
//!   to both variants. See [`RenderBox::hit_test`] below.
//! - **`Inspect` surfaces the real `shadow_color`.**
//! - **`clip_behavior` defaults to `Clip::None`**, not `Clip::AntiAlias` —
//!   the opposite of `RenderClip<S>`'s own default. Physical-model surfaces
//!   don't clip by default.

use std::fmt;

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Point, RRect, Radius, Rect, Size};
use flui_foundation::panic::FirstPanic;
use flui_painting::PaintValue;
use flui_painting::{Canvas, paint::Paint};
use flui_painting::{
    paint::{Clip, Path},
    styling::{BorderRadius, BorderRadiusExt, Color},
};

use flui_foundation::inspect::{Fields, Unit, Value};
use flui_interaction::pointer::PathClipTarget;
use flui_rendering::{
    RenderUpdateImpact,
    context::{BoxHitTestContext, PaintContext},
    parent_data::BoxParentData,
    pipeline::LocalRenderInvalidationHandle,
    traits::RenderBox,
};

use super::clip::{ClipSourceToken, PathSource};
use crate::paint_subscriptions::{LiveSources, PaintSubscriptions};

// =============================================================================
// PhysicalClipShape — shape-level operations (RRect, Path)
// =============================================================================

/// Shape-level operations shared by the two clip carriers physical-model
/// surfaces use ([`RRect`], [`Path`]).
///
/// Deliberately **not** [`super::clip::ClipGeometry`] — see the module doc
/// for why (extra per-instance config on the rectangle source, plus a
/// shadow/fill vocabulary `ClipGeometry` has no need for).
pub trait PhysicalClipShape: Clone + fmt::Debug + 'static {
    /// Returns `true` if the local-space `position` falls inside the shape.
    fn contains(&self, position: Point<f64>) -> bool;

    /// A rectangle that holds the whole shape.
    fn bounds(&self) -> Rect<f64>;

    /// The path [`Canvas::draw_shadow`] casts against.
    fn shadow_path(&self) -> Path;

    /// Fills the shape directly on the *current* canvas — used for the
    /// non-save-layer branch, drawn before the clip scope is entered.
    fn fill(&self, canvas: &mut Canvas, paint: &Paint);

    /// Opens this shape as a clip-layer scope covering everything recorded
    /// inside `f`, child subtree included.
    fn with_clip_scope(
        &self,
        ctx: &mut PaintContext<'_, Single>,
        clip_behavior: Clip,
        f: impl FnOnce(&mut PaintContext<'_, Single>),
    );
}

impl PhysicalClipShape for RRect {
    fn contains(&self, position: Point<f64>) -> bool {
        RRect::contains(self, position)
    }

    fn bounds(&self) -> Rect<f64> {
        self.rect
    }

    fn shadow_path(&self) -> Path {
        Path::from_rrect(*self)
    }

    fn fill(&self, canvas: &mut Canvas, paint: &Paint) {
        // The engine draws and clips by a rectangle for less than by one with corners.
        if self.is_rect() {
            canvas.draw_rect(self.rect, paint);
        } else {
            canvas.draw_rrect(*self, paint);
        }
    }

    fn with_clip_scope(
        &self,
        ctx: &mut PaintContext<'_, Single>,
        clip_behavior: Clip,
        f: impl FnOnce(&mut PaintContext<'_, Single>),
    ) {
        if self.is_rect() {
            ctx.with_clip_rect(self.rect, clip_behavior, f);
        } else {
            ctx.with_clip_rrect(*self, clip_behavior, f);
        }
    }
}

impl PhysicalClipShape for Path {
    fn contains(&self, position: Point<f64>) -> bool {
        // Resolves to the inherent `Path::contains` (fill-type-aware
        // ray-casting/winding test), not infinite recursion — inherent
        // methods take priority over trait methods in method resolution.
        self.contains(position)
    }

    fn bounds(&self) -> Rect<f64> {
        self.compute_bounds()
    }

    fn shadow_path(&self) -> Path {
        self.clone()
    }

    fn fill(&self, canvas: &mut Canvas, paint: &Paint) {
        canvas.draw_path(self, paint);
    }

    fn with_clip_scope(
        &self,
        ctx: &mut PaintContext<'_, Single>,
        clip_behavior: Clip,
        f: impl FnOnce(&mut PaintContext<'_, Single>),
    ) {
        ctx.with_clip_path(self.clone(), clip_behavior, f);
    }
}

// =============================================================================
// PhysicalClipSource — per-variant "size -> clip shape" derivation
// =============================================================================

/// Per-variant "how do I derive the clip shape from `size`" source.
pub trait PhysicalClipSource: Clone + fmt::Debug + 'static {
    /// The clip-shape type this source produces.
    type Shape: PhysicalClipShape;

    /// Diagnostics label (`RenderPhysicalModel`,
    /// `RenderPhysicalShape`), generic `RenderPhysicalClip<C>` would
    /// otherwise surface an unreadable monomorphised type name.
    const DIAGNOSTIC_NAME: &'static str;

    /// Computes the clip shape for a box of the given laid-out `size`,
    /// origin at `(0, 0)` in local coordinates.
    fn compute_clip(&self, size: Size) -> Self::Shape;

    /// [`compute_clip`](Self::compute_clip) for the paint, which asks a function of the application
    /// anew. A hit test between two paints reads what the last one drew.
    fn painted_clip(&self, size: Size) -> Self::Shape {
        self.compute_clip(size)
    }

    /// Writes the variant-specific fields (`outline` and its radii, or
    /// `custom_clipper`) after the shared elevation/color/shadow/clip fields.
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

/// [`RenderPhysicalShape`]'s clip source: an owner-local path clip target.
///
/// Stored as `Option` because clearing it falls back to the whole-box
/// rectangle default.
#[derive(Clone)]
pub struct PathClip {
    source: PathSource,
}

impl fmt::Debug for PathClip {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PathClip")
            .field("has_custom_clipper", &self.source.target().is_some())
            .field("has_source_token", &self.source.token().is_some())
            .finish()
    }
}

impl PhysicalClipSource for PathClip {
    type Shape = Path;
    const DIAGNOSTIC_NAME: &'static str = "RenderPhysicalShape";

    fn compute_clip(&self, size: Size) -> Path {
        match self.source.path(size) {
            Some(Ok(path)) => return path,
            Some(Err(error)) => {
                tracing::warn!(
                    ?error,
                    "RenderPhysicalShape path target resolution failed; using fallback clip"
                );
            }
            None => {}
        }

        // Default fallback — reachable once a path target is cleared or
        // cannot be resolved by the active owner lane.
        let mut path = Path::new();
        path.add_rect(Rect::from_origin_size(Point::ZERO, size));
        path
    }

    fn painted_clip(&self, size: Size) -> Path {
        self.source.forget();
        self.compute_clip(size)
    }

    fn inspect_extra(&self, out: &mut Fields<'_>) {
        out.field("custom_clipper", &self.source.target().is_some())
            .default(&false);
    }
}

// =============================================================================
// RenderPhysicalClip<C>, generic render object
// =============================================================================

/// A render object that casts a drop shadow, fills, and clips its child to a
/// shape derived from `C`.
///
/// Pick the ergonomic alias:
/// * [`RenderPhysicalModel`]: a [`SurfaceOutline`].
/// * [`RenderPhysicalShape`]: an owner-lane [`PathClipTarget`].
///
/// The elevation, the fill color and the shadow color are each a
/// [`PaintValue`]: fixed, or read at paint from a source its owner writes.
/// A live value's source is subscribed while the object is attached, once
/// for the values that read it, and marks the object for paint, not layout,
/// when it notifies (ADR-0423 §3).
// Not `Clone`: it holds the subscriptions of its live values and the
// self-dirty handle of its node, which a clone would not own.
#[derive(Debug)]
pub struct RenderPhysicalClip<C: PhysicalClipSource> {
    /// The per-variant clip-shape source.
    clip_source: C,
    /// Shadow elevation; read through `Self::shadow_elevation`, so a live value
    /// that is negative or not finite paints as `0.0`, no shadow.
    elevation: PaintValue<f64>,
    /// The fill color painted behind (or, under `AntiAliasWithSaveLayer`,
    /// inside) the clip.
    color: PaintValue<Color>,
    /// The drop-shadow color, used only when the elevation is not zero.
    shadow_color: PaintValue<Color>,
    /// Self-dirty handle, held between [`RenderBox::attach`] and
    /// [`RenderBox::detach`], and one subscription per source the live
    /// values read, through which it marks this node needing paint
    /// (ADR-0013).
    subscriptions: PaintSubscriptions<{ LiveSlot::COUNT }>,
    /// The clip behavior. Defaults to `Clip::None` — see module doc.
    clip_behavior: Clip,
    /// Whether a child is attached (tracked for hit testing, mirroring
    /// `RenderClip<S>`'s own `has_child` field — there is no
    /// `child_count()` on `BoxHitTestContext`).
    has_child: bool,
}

/// The subscription slot of each painted value of a physical model.
struct LiveSlot;

impl LiveSlot {
    const COLOR: usize = 0;
    const SHADOW_COLOR: usize = 1;
    const ELEVATION: usize = 2;
    const COUNT: usize = 3;
}

/// The surface whose outline is a [`SurfaceOutline`].
pub type RenderPhysicalModel = RenderPhysicalClip<SurfaceOutline>;

/// Arbitrary-path-target variant.
pub type RenderPhysicalShape = RenderPhysicalClip<PathClip>;

impl<C: PhysicalClipSource> RenderPhysicalClip<C> {
    /// The elevation a physical model paints for a requested `elevation`:
    /// the value itself when it is finite and positive, else `0.0` (no
    /// shadow). `+∞` maps to `0.0` too: no finite blur stands for it, and a
    /// shadow that covers the whole canvas is never what a caller meant.
    ///
    /// The model applies it to every elevation it reads; an owner that
    /// writes a live elevation applies it too, so its source notifies only for
    /// a change the model paints.
    #[must_use]
    pub fn shadow_elevation(elevation: f64) -> f64 {
        if elevation.is_finite() && elevation > 0.0 {
            elevation
        } else {
            0.0
        }
    }

    /// A fixed elevation stored as [`shadow_elevation`](Self::shadow_elevation)
    /// paints it, so two requests that paint alike compare equal; a live one
    /// is left to be normalized where it is read.
    fn fixed_elevation_normalized(elevation: PaintValue<f64>) -> PaintValue<f64> {
        match elevation {
            PaintValue::Fixed(value) => PaintValue::Fixed(Self::shadow_elevation(value)),
            live @ PaintValue::Live(_) => live,
        }
    }

    /// Shared field baseline: `elevation = 0.0`, `shadow_color` = opaque
    /// black, `clip_behavior = Clip::None`.
    fn with_clip_source(clip_source: C, color: PaintValue<Color>) -> Self {
        Self {
            clip_source,
            elevation: PaintValue::Fixed(0.0),
            color,
            shadow_color: PaintValue::Fixed(Color::BLACK),
            subscriptions: PaintSubscriptions::default(),
            clip_behavior: Clip::None,
            has_child: false,
        }
    }

    /// The elevation to paint now: finite and non-negative. Zero means no
    /// shadow is cast.
    #[inline]
    pub fn elevation(&self) -> f64 {
        Self::shadow_elevation(self.elevation.get())
    }

    /// Builder: sets the elevation, normalized as
    /// [`set_elevation`](Self::set_elevation) normalizes it.
    #[must_use]
    pub fn with_elevation(mut self, elevation: impl Into<PaintValue<f64>>) -> Self {
        self.elevation = Self::fixed_elevation_normalized(elevation.into());
        self
    }

    /// Replaces the elevation and reports paint when it paints from another
    /// source: another fixed value, or another field or source.
    ///
    /// A negative, NaN or infinite elevation paints as `0.0`, so the model
    /// casts no shadow rather than handing the canvas a blur it cannot draw.
    /// A fixed value is stored normalized; a live one is normalized each time
    /// it is read, whoever wrote its source.
    pub fn set_elevation(&mut self, elevation: impl Into<PaintValue<f64>>) -> RenderUpdateImpact {
        self.replace_value(
            |this| &mut this.elevation,
            Self::fixed_elevation_normalized(elevation.into()),
        )
    }

    /// The live source of each painted value, by its slot.
    fn live_sources(&self) -> LiveSources<{ LiveSlot::COUNT }> {
        let mut sources = [None, None, None];
        sources[LiveSlot::COLOR] = self.color.listenable();
        sources[LiveSlot::SHADOW_COLOR] = self.shadow_color.listenable();
        sources[LiveSlot::ELEVATION] = self.elevation.listenable();
        sources
    }

    /// Stores `value` in the field `field` names: nothing when it paints as
    /// the stored value does (an equal fixed value or the same field of the
    /// same source), otherwise the subscriptions follow the sources and the
    /// object repaints.
    fn replace_value<T: Copy + PartialEq + 'static>(
        &mut self,
        field: fn(&mut Self) -> &mut PaintValue<T>,
        value: PaintValue<T>,
    ) -> RenderUpdateImpact {
        if field(self).paints_alike(&value) {
            return RenderUpdateImpact::NONE;
        }
        let before = self.live_sources();
        let replaced = std::mem::replace(field(self), value);
        let mut failure = FirstPanic::new();
        self.subscriptions
            .follow(&before, &self.live_sources(), &mut failure);
        // The replaced source may be the owner's last: its destructor runs
        // its captures under containment.
        failure.retire((before, replaced));
        failure.resume();
        RenderUpdateImpact::PAINT
    }

    /// The fill color to paint now.
    #[inline]
    pub fn color(&self) -> Color {
        self.color.get()
    }

    /// Builder: sets the fill color.
    #[must_use]
    pub fn with_color(mut self, color: impl Into<PaintValue<Color>>) -> Self {
        self.color = color.into();
        self
    }

    /// Replaces the fill color and reports paint unless it paints as the
    /// stored one: an equal fixed color, or the same field of the same
    /// source, compared by its `Rc`, changes nothing.
    pub fn set_color(&mut self, color: impl Into<PaintValue<Color>>) -> RenderUpdateImpact {
        self.replace_value(|this| &mut this.color, color.into())
    }

    /// The shadow color to paint now.
    #[inline]
    pub fn shadow_color(&self) -> Color {
        self.shadow_color.get()
    }

    /// Builder: sets the shadow color.
    #[must_use]
    pub fn with_shadow_color(mut self, shadow_color: impl Into<PaintValue<Color>>) -> Self {
        self.shadow_color = shadow_color.into();
        self
    }

    /// Replaces the shadow color, as [`set_color`](Self::set_color) replaces
    /// the fill color.
    pub fn set_shadow_color(
        &mut self,
        shadow_color: impl Into<PaintValue<Color>>,
    ) -> RenderUpdateImpact {
        self.replace_value(|this| &mut this.shadow_color, shadow_color.into())
    }

    /// The current clip behavior.
    #[inline]
    pub fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// Builder: sets the clip behavior.
    #[must_use]
    pub fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// Replaces the clip behavior and returns the exact pipeline impact.
    pub fn set_clip_behavior(&mut self, clip_behavior: Clip) -> RenderUpdateImpact {
        if self.clip_behavior == clip_behavior {
            return RenderUpdateImpact::NONE;
        }
        self.clip_behavior = clip_behavior;
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }
}

impl RenderPhysicalClip<SurfaceOutline> {
    /// Creates a `RenderPhysicalModel` with sharp corners,
    /// `elevation = 0.0`, `shadow_color` = opaque
    /// black, `clip_behavior = Clip::None`.
    pub fn new(color: impl Into<PaintValue<Color>>) -> Self {
        Self::with_clip_source(SurfaceOutline::RECTANGLE, color.into())
    }

    /// Builder: sets the outline.
    #[must_use]
    pub fn with_outline(mut self, outline: SurfaceOutline) -> Self {
        self.clip_source = outline;
        self
    }

    /// The current outline.
    #[inline]
    #[must_use]
    pub fn outline(&self) -> SurfaceOutline {
        self.clip_source
    }

    /// Replaces the outline and returns the exact pipeline impact: paint, and
    /// the clipped semantics geometry. The outline never affects the size.
    pub fn set_outline(&mut self, outline: SurfaceOutline) -> RenderUpdateImpact {
        if self.clip_source == outline {
            return RenderUpdateImpact::NONE;
        }
        self.clip_source = outline;
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }
}

impl RenderPhysicalClip<PathClip> {
    /// Creates a `RenderPhysicalShape` with the whole-box fallback clip.
    ///
    /// Bounds-dependent path factories are registered in the owner runtime and
    /// connected with [`with_path_clip_target`](Self::with_path_clip_target);
    /// this render object never stores executable clipper callbacks.
    pub fn new(color: impl Into<PaintValue<Color>>) -> Self {
        Self::with_clip_source(
            PathClip {
                source: PathSource::default(),
            },
            color.into(),
        )
    }

    /// Builder: sets the owner-lane path clip target.
    #[must_use]
    pub fn with_path_clip_target(mut self, target: PathClipTarget) -> Self {
        self.clip_source.source.set_target(Some(target));
        self
    }

    /// Builder: records the widget-owned path source identity.
    #[must_use]
    pub fn with_path_clip_source_token(mut self, source_token: ClipSourceToken) -> Self {
        self.clip_source.source.set_token(&source_token);
        self
    }

    /// Replaces the widget-owned path source identity.
    pub fn set_path_clip_source_token(
        &mut self,
        source_token: &ClipSourceToken,
    ) -> RenderUpdateImpact {
        if !self.clip_source.source.set_token(source_token) {
            return RenderUpdateImpact::NONE;
        }
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }

    /// Returns the owner-lane path clip target, if one is installed.
    #[inline]
    #[must_use]
    pub fn path_clip_target(&self) -> Option<PathClipTarget> {
        self.clip_source.source.target().cloned()
    }

    /// Whether a clipper is currently installed.
    #[inline]
    pub fn has_custom_clipper(&self) -> bool {
        self.clip_source.source.target().is_some()
    }

    /// Replaces the path clip target; returns paint plus semantics if changed
    /// (`None` -> `Some`, `Some` -> `None`, or a swap between two distinct
    /// targets). `None` falls back to the whole-box rectangle default clip.
    ///
    /// Comparing the full `Option<PathClipTarget>`, not just presence, is
    /// load-bearing: a swap between two distinct non-null targets must signal
    /// a repaint, which a presence-only check would silently miss.
    pub fn set_path_clip_target(&mut self, target: Option<PathClipTarget>) -> RenderUpdateImpact {
        if !self.clip_source.source.set_target(target) {
            return RenderUpdateImpact::NONE;
        }
        RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
    }
}

impl<C: PhysicalClipSource> flui_foundation::inspect::Inspect for RenderPhysicalClip<C> {
    fn kind(&self) -> &'static str {
        C::DIAGNOSTIC_NAME
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("elevation", &self.elevation())
            .unit(flui_foundation::inspect::Unit::LogicalPx);
        out.field("color", &self.color());
        out.field("shadow_color", &self.shadow_color());
        out.field("clip_behavior", &self.clip_behavior);
        self.clip_source.inspect_extra(out);
    }
}

impl<C: PhysicalClipSource> RenderBox for RenderPhysicalClip<C> {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    /// Subscribes each source the live values read, once, to this node's
    /// self-dirty handle.
    fn attach(&mut self, handle: LocalRenderInvalidationHandle) {
        let mut failure = FirstPanic::new();
        let sources = self.live_sources();
        self.subscriptions.attach(handle, &sources, &mut failure);
        failure.resume();
    }

    /// Withdraws every live source's subscription and drops the handle,
    /// whose marks the owner refuses from now on.
    fn detach(&mut self) {
        let mut failure = FirstPanic::new();
        self.subscriptions.detach(&mut failure);
        failure.resume();
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect<f64>> {
        if self.clip_behavior == Clip::None {
            return None;
        }
        // Semantics uses the conservative bounds of the child's clip, not the shadow's spread.
        Some(self.clip_source.compute_clip(size).bounds())
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        // A childless model is still a surface: it takes the smallest size its
        // constraints allow and paints its shadow and fill there, as a
        // childless `DecoratedBox` paints its decoration. Flutter 3.50.3's
        // `RenderPhysicalModel.paint` returns before the shadow when `child`
        // is null, so a sized `PhysicalModel` with no child shows nothing
        // (`flutter/flutter@3.50.3`,
        // `packages/flutter/lib/src/rendering/proxy_box.dart:2205`).
        let size = ctx.size();
        let has_child = ctx.child_count() != 0;
        if !has_child && size.is_empty() {
            return;
        }

        let shape = self.clip_source.painted_clip(size);

        let elevation = self.elevation();
        if elevation != 0.0 {
            ctx.canvas()
                .draw_shadow(&shape.shadow_path(), self.shadow_color(), elevation);
        }

        // Without a child nothing is clipped, so the fill needs no clip scope.
        if !has_child {
            shape.fill(ctx.canvas(), &Paint::fill(self.color()));
            return;
        }

        // The `uses_save_layer` fork controls WHERE the fill is drawn, not
        // just whether: `!uses_save_layer` fills OUTSIDE the clip (on the
        // current canvas, before the scope is entered); `uses_save_layer`
        // fills INSIDE the clip scope via `draw_paint` (avoids double
        // anti-aliasing the same edge). Exactly one fill happens either way.
        let uses_save_layer = self.clip_behavior == Clip::AntiAliasWithSaveLayer;
        let fill_paint = Paint::fill(self.color());
        if !uses_save_layer {
            shape.fill(ctx.canvas(), &fill_paint);
        }

        shape.with_clip_scope(ctx, self.clip_behavior, |ctx| {
            if uses_save_layer {
                ctx.canvas().draw_paint(&fill_paint);
            }
            ctx.paint_child();
        });
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        // FLUI-wide convention (`RenderClip<S>`, `clip.rs`): always test
        // the shape. Gating on a custom clipper would never engage for
        // `RenderPhysicalModel` (it has no public clipper), so a circular or
        // rounded-corner one would hit-test as its full bounding box. See the
        // module doc.
        // `RenderPhysicalShape` uses the
        // same shape gate when an owner-lane path target is installed, and
        // otherwise falls back to the whole-box default clip.
        let shape = self.clip_source.compute_clip(ctx.own_size());
        if !shape.contains(Point::new(ctx.x(), ctx.y())) {
            return false;
        }
        if self.has_child {
            ctx.hit_test_child_at_offset(0, Offset::ZERO)
        } else {
            false
        }
    }
}

// =============================================================================
// Tests
// =============================================================================
