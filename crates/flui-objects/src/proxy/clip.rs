//! Clipping render-object family — `RenderClipRect`, `RenderClipRRect`,
//! `RenderClipRSuperellipse`, `RenderClipOval`, `RenderClipPath`.
//!
//! # Shape
//!
//! The clip family is **one generic struct + one sealed trait**, rather than
//! four classes that would each duplicate the same clip-shape /
//! `clip_behavior` field cluster and differ only in the default clip,
//! hit test, and which canvas clip call is used:
//!
//! ```text
//!  trait ClipGeometry        (sealed; Rect, RRect, RSuperellipse, Oval, Path)
//!  struct RenderClip<S: ClipGeometry>      ← single, generic, monomorphised
//!  ──────────────────────────────────────
//!  type RenderClipRect   = RenderClip<Rect>;
//!  type RenderClipRRect  = RenderClip<RRect>;
//!  type RenderClipRSuperellipse = RenderClip<RSuperellipse>;
//!  type RenderClipOval   = RenderClip<Oval>;
//!  type RenderClipPath   = RenderClip<Path>;
//! ```
//!
//! The trait carries the per-shape variation (`default_for_size`,
//! `contains`, `apply_to_canvas`) so the generic body never branches on
//! shape. Each instantiation monomorphises to a dedicated zero-cost
//! type — no `Box<dyn>`, no vtable dispatch in the hot paint/hit-test
//! path — and the sealed trait prevents downstream crates from adding
//! shapes the engine cannot render.
//!
//! Custom clipping is split at the ownership boundary. Render objects store
//! data-only shape configuration (`BorderRadius` for rounded rectangles) or an
//! owner-lane [`PathClipTarget`] for path factories; executable clipper
//! callbacks never live in render storage.

use std::{cell::RefCell, fmt, marker::PhantomData, rc::Rc};

use flui_foundation::Single;
use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Rect, Size};
use flui_painting::{
    paint::{Clip, Path},
    styling::BorderRadius,
};

use flui_interaction::pointer::{
    InteractionDispatchError, PathClipTarget, resolve_path_clip_target,
};
use flui_rendering::{
    RenderUpdateImpact,
    context::BoxHitTestContext,
    parent_data::BoxParentData,
    traits::{PaintClip, PaintEffects, RenderBox},
};

#[derive(Debug)]
struct ClipSourceMarker;

/// Stable identity for one widget-owned closure clip source.
///
/// A source token lets a render object distinguish a cloned widget
/// configuration from a separately constructed one without exposing callback
/// pointers or an integer identity protocol. Cloning the token preserves source
/// identity; call [`Self::fresh`] when constructing a new source.
///
/// # It answers a question Rust cannot
///
/// Two closures cannot be compared, so "did the clip change" has no structural
/// answer for a callback-shaped clip source, and this token is the substitute:
/// a new identity means a changed clip, and the render object reports a
/// composited-layer update — under a retained repaint boundary the clip layer
/// is patched in place and the clipped subtree is not repainted; without a
/// retained capture to patch it is a full repaint. That still makes minting
/// one **not free** — under the ordinary pattern of building a view fresh on
/// every rebuild, a token minted in the constructor invalidates the clip every
/// frame the surrounding tree rebuilds.
///
/// Prefer a clip that is DATA where the shape allows it: `ClipRect`,
/// `ClipOval` and `ClipRRect` take values compared with `==`, so they need no
/// token and cannot have this cost. This exists for `ClipPath`, where the
/// shape genuinely is a function the caller supplies.
///
/// The representation is deliberately private and has no accessor or raw-value
/// constructor.
///
/// ```
/// use flui_objects::ClipSourceToken;
///
/// let source = ClipSourceToken::fresh();
/// assert_eq!(source, source);
/// assert_ne!(source, ClipSourceToken::fresh());
/// ```
///
/// `tests/compile_fail/clip_source_token_has_no_public_field.rs` pins the diagnostic (the facade's `tests/thread_boundary_ui.rs`).
///
/// Minting a token through its public constructor is allowed:
///
/// ```
/// use flui_objects::ClipSourceToken;
///
/// let _ = ClipSourceToken::fresh();
/// ```
///
/// `tests/compile_fail/clip_source_token_has_no_raw_value.rs` pins the diagnostic (the facade's `tests/thread_boundary_ui.rs`).
///
/// Cloning a token preserves its opaque identity:
///
/// ```
/// use flui_objects::ClipSourceToken;
///
/// let raw = ClipSourceToken::fresh().clone();
/// # let _ = raw;
/// ```
#[derive(Clone)]
pub struct ClipSourceToken(Rc<ClipSourceMarker>);

impl fmt::Debug for ClipSourceToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ClipSourceToken(..)")
    }
}

impl PartialEq for ClipSourceToken {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ClipSourceToken {}

impl ClipSourceToken {
    /// Allocates a new source identity.
    #[must_use]
    pub fn fresh() -> Self {
        Self(Rc::new(ClipSourceMarker))
    }
}

/// A clip path that a function of the application gives for a size: the function's owner-lane
/// target, its identity, and the path it last gave.
///
/// A path is asked for at every paint. Between two paints the hit tests and the semantics read the
/// path kept from the first question about a size, so a pointer that moves over the clip runs the
/// function once and not at each event.
#[derive(Clone, Default)]
pub(super) struct PathSource {
    target: Option<PathClipTarget>,
    token: Option<ClipSourceToken>,
    given: RefCell<Option<(Size, Path)>>,
}

impl PathSource {
    pub(super) const fn target(&self) -> Option<&PathClipTarget> {
        self.target.as_ref()
    }

    pub(super) const fn token(&self) -> Option<&ClipSourceToken> {
        self.token.as_ref()
    }

    /// Whether `target` is another one.
    pub(super) fn set_target(&mut self, target: Option<PathClipTarget>) -> bool {
        if self.target == target {
            return false;
        }
        self.target = target;
        self.forget();
        true
    }

    /// Whether `token` is another identity.
    pub(super) fn set_token(&mut self, token: &ClipSourceToken) -> bool {
        if self.token.as_ref() == Some(token) {
            return false;
        }
        self.token = Some(token.clone());
        self.forget();
        true
    }

    /// Asks the function anew at the next question.
    pub(super) fn forget(&self) {
        let _given = self.given.take();
    }

    /// The path for `size`; `None` without a target. A target that cannot answer is asked again.
    pub(super) fn path(&self, size: Size) -> Option<Result<Path, InteractionDispatchError>> {
        let target = self.target.as_ref()?;
        if let Some((asked, path)) = &*self.given.borrow()
            && *asked == size
        {
            return Some(Ok(path.clone()));
        }
        // The function runs with nothing borrowed.
        let answer = resolve_path_clip_target(target.clone(), size);
        if let Ok(path) = &answer {
            let _replaced = self.given.replace(Some((size, path.clone())));
        }
        Some(answer)
    }
}

// =============================================================================
// Oval — newtype for elliptical hit-test semantics
// =============================================================================

/// An axis-aligned ellipse inscribed in a rectangle.
///
/// Hit-tests as the inscribed ellipse. Lifting the semantic to a distinct
/// type means the "treat this rect as an oval" intent is visible in the type
/// system — passing a bare `Rect` to a `RenderClip<Rect>` would clip
/// rectangularly (the wrong thing), so that mistake is unrepresentable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oval {
    /// The bounding rectangle of the ellipse.
    pub bounds: Rect<f64>,
}

impl Oval {
    /// Creates an oval inscribed in the given rectangle.
    #[inline]
    #[must_use]
    pub const fn from_rect(bounds: Rect<f64>) -> Self {
        Self { bounds }
    }

    /// Creates an oval inscribed in a rectangle of the given size at origin.
    #[must_use]
    pub fn from_size(size: Size) -> Self {
        Self::from_rect(Rect::from_origin_size(Point::ZERO, size))
    }

    /// Tests if a point lies inside the ellipse.
    ///
    /// Uses the standard ellipse equation:
    /// `((x − cx)/rx)² + ((y − cy)/ry)² ≤ 1`.
    #[must_use]
    pub fn contains(&self, point: Point<f64>) -> bool {
        let r = self.bounds;
        let rx = r.width() * 0.5;
        let ry = r.height() * 0.5;
        if rx <= 0.0 || ry <= 0.0 {
            return false;
        }
        let cx = r.left() + rx;
        let cy = r.top() + ry;
        let dx = (point.x - cx) / rx;
        let dy = (point.y - cy) / ry;
        dx * dx + dy * dy <= 1.0
    }
}

// =============================================================================
// Sealed trait: shape-specific clip semantics
// =============================================================================

mod sealed {
    pub trait Sealed {}
    impl Sealed for super::Rect<f64> {}
    impl Sealed for super::RRect {}
    impl Sealed for super::RSuperellipse {}
    impl Sealed for super::Oval {}
    impl Sealed for super::Path {}
}

/// Trait abstracting the clip shapes used by `RenderClip<S>`.
///
/// **Sealed.** Only the canonical shapes implement this trait.
/// Downstream crates cannot add new variants — this preserves engine-level
/// dispatch invariants and lets the compiler monomorphise the clip-emission
/// path per shape.
pub trait ClipGeometry: sealed::Sealed + Clone + fmt::Debug + PartialEq + 'static {
    /// Diagnostics label (`RenderClipRect`, `RenderClipRRect`, …).
    ///
    /// Generic `RenderClip<S>` would otherwise surface as
    /// `RenderClip<Rect>` via `type_name`, which breaks structured
    /// tree queries in the render harness.
    const DIAGNOSTIC_NAME: &'static str;

    /// Returns the default clip for a render box of `size` whose origin
    /// is at `(0, 0)` in local coordinates.
    fn default_for_size(size: Size) -> Self;

    /// Returns `true` if the local-space `position` falls inside the
    /// clip region. Used for hit testing: anything outside the clip
    /// shape is unreachable.
    fn contains(&self, position: Point<f64>) -> bool;

    /// An axis-aligned rect that CONTAINS this clip, in local coordinates.
    ///
    /// A conservative superset is allowed and expected — "approximate" is the
    /// reference's own word for it, and the semantics walk that consumes this
    /// only needs to know what is certainly outside. Returning something
    /// SMALLER than the true clip would drop content from the accessibility
    /// tree that is really on screen, which is the one direction that is a
    /// defect rather than a missed optimisation.
    fn approximate_bounds(shape: impl FnOnce() -> Self, size: Size) -> Rect<f64>;

    /// This geometry as the path a function of the application gave; `None` for
    /// every shape but [`Path`], which take no such function.
    fn from_given_path(_path: Path) -> Option<Self> {
        None
    }

    /// Produces a node-local [`PaintClip`] descriptor for an owner-lane path
    /// clip target, when this shape supports one — data only, no user code.
    ///
    /// Only [`Path`] overrides this, and it returns the TOKEN as a
    /// [`PaintClip::PathTarget`] rather than a resolved path: the paint walk
    /// resolves it through
    /// [`resolve_path_clip`](flui_rendering::traits::resolve_path_clip) inside
    /// the paint frame, so building this descriptor from
    /// [`RenderClip::paint_effects`] on a coordinate query (the default
    /// `apply_paint_transform`, outside any paint walk) runs no registered
    /// clipper. The path that hit-test and semantics read comes from the SAME
    /// target, so all three agree on the shape. Other clip geometries
    /// ignore owner-lane path targets and keep the default `None`.
    fn path_target_descriptor(
        _target: PathClipTarget,
        _size: Size,
        _behavior: Clip,
    ) -> Option<PaintClip> {
        None
    }

    /// Resolves a data-only border-radius source for this geometry, when the
    /// shape has corners to round.
    ///
    /// [`RRect`] and [`RSuperellipse`] implement this; other clip geometries
    /// remain pure defaults or owner-lane path targets.
    fn resolve_border_radius(_border_radius: BorderRadius, _size: Size) -> Option<Self> {
        None
    }

    /// Produces the node-local [`PaintClip`] descriptor for this shape at the
    /// given `behavior`. [`RenderClip::paint_effects`] reports the result,
    /// and the pipeline opens a LAYER scope around the node's entire
    /// fragment from it — not a canvas clip, because canvas state is
    /// run-local in the fragment paint model: it never extends across child
    /// markers, and the entire point of `RenderClip` is clipping the child.
    ///
    /// By value: every caller holds a freshly-owned value from
    /// `resolve_clip`, so consuming `shape` is a move.
    fn to_paint_clip(shape: Self, behavior: Clip) -> PaintClip;
}

// ---- Rect ------------------------------------------------------------------

impl ClipGeometry for Rect<f64> {
    const DIAGNOSTIC_NAME: &'static str = "RenderClipRect";

    fn approximate_bounds(shape: impl FnOnce() -> Self, _size: Size) -> Rect<f64> {
        shape()
    }

    fn default_for_size(size: Size) -> Self {
        Rect::from_origin_size(Point::ZERO, size)
    }

    fn contains(&self, position: Point<f64>) -> bool {
        Rect::contains(self, position)
    }

    fn to_paint_clip(shape: Self, behavior: Clip) -> PaintClip {
        PaintClip::Rect {
            rect: shape,
            behavior,
        }
    }
}

// ---- RRect -----------------------------------------------------------------

impl ClipGeometry for RRect {
    const DIAGNOSTIC_NAME: &'static str = "RenderClipRRect";

    fn approximate_bounds(shape: impl FnOnce() -> Self, _size: Size) -> Rect<f64> {
        // The corners round INWARD, so the bounding rect is a superset — the
        // allowed direction.
        shape().bounding_rect()
    }

    fn default_for_size(size: Size) -> Self {
        RRect::from_rect(Rect::from_origin_size(Point::ZERO, size))
    }

    fn contains(&self, position: Point<f64>) -> bool {
        RRect::contains(self, position)
    }

    fn resolve_border_radius(border_radius: BorderRadius, size: Size) -> Option<Self> {
        let bounds = Rect::from_origin_size(Point::ZERO, size);
        Some(RRect::from_rect_and_corners(
            bounds,
            border_radius.top_left,
            border_radius.top_right,
            border_radius.bottom_right,
            border_radius.bottom_left,
        ))
    }

    fn to_paint_clip(shape: Self, behavior: Clip) -> PaintClip {
        PaintClip::RRect {
            rrect: shape,
            behavior,
        }
    }
}

// ---- RSuperellipse ---------------------------------------------------------

impl ClipGeometry for RSuperellipse {
    const DIAGNOSTIC_NAME: &'static str = "RenderClipRSuperellipse";

    fn approximate_bounds(shape: impl FnOnce() -> Self, _size: Size) -> Rect<f64> {
        // The corners curve inward, so the outer rect is a superset.
        shape().outer_rect()
    }

    fn default_for_size(size: Size) -> Self {
        RSuperellipse::from(Rect::from_origin_size(Point::ZERO, size))
    }

    fn contains(&self, position: Point<f64>) -> bool {
        // The same normalized corner curve the engine's clip mask evaluates.
        RSuperellipse::contains(self, position)
    }

    fn resolve_border_radius(border_radius: BorderRadius, size: Size) -> Option<Self> {
        Some(RSuperellipse::from_rect_and_corners(
            Rect::from_origin_size(Point::ZERO, size),
            border_radius.top_left,
            border_radius.top_right,
            border_radius.bottom_right,
            border_radius.bottom_left,
        ))
    }

    fn to_paint_clip(shape: Self, behavior: Clip) -> PaintClip {
        PaintClip::RSuperellipse {
            rsuperellipse: shape,
            behavior,
        }
    }
}

// ---- Oval ------------------------------------------------------------------

impl ClipGeometry for Oval {
    const DIAGNOSTIC_NAME: &'static str = "RenderClipOval";

    fn approximate_bounds(shape: impl FnOnce() -> Self, _size: Size) -> Rect<f64> {
        // The inscribed ellipse is contained by its own bounding rect.
        shape().bounds
    }

    fn default_for_size(size: Size) -> Self {
        Oval::from_size(size)
    }

    fn contains(&self, position: Point<f64>) -> bool {
        Oval::contains(self, position)
    }

    fn to_paint_clip(shape: Self, behavior: Clip) -> PaintClip {
        // Approximate the oval with an RRect whose corner radii equal half
        // the bounding-rect dimensions — a perfect inscribed ellipse.
        // (The engine may specialise this in a future backend; the
        // approximation is exact for the inscribed-ellipse case.)
        let rx = shape.bounds.width() * 0.5;
        let ry = shape.bounds.height() * 0.5;
        PaintClip::RRect {
            rrect: RRect::from_rect_elliptical(shape.bounds, rx, ry),
            behavior,
        }
    }
}

// ---- Path ------------------------------------------------------------------

impl ClipGeometry for Path {
    const DIAGNOSTIC_NAME: &'static str = "RenderClipPath";

    fn approximate_bounds(_shape: impl FnOnce() -> Self, size: Size) -> Rect<f64> {
        // The whole box, not the path's own bounds. A superset is what the
        // contract asks for, and it is safe in the direction that matters: a
        // `ClipPath` narrows no accessibility rect it should have narrowed,
        // rather than dropping one it should have kept. `Path::compute_bounds`
        // would tighten it at the cost of walking a built path's curves on each query.
        Rect::from_origin_size(Point::ZERO, size)
    }

    fn default_for_size(size: Size) -> Self {
        // A path-shaped default is the rectangle outline of `size`.
        let mut p = Path::new();
        p.add_rect(Rect::from_origin_size(Point::ZERO, size));
        p
    }

    fn contains(&self, position: Point<f64>) -> bool {
        // Delegate to the fill-type-aware algorithm in flui_painting::paint::Path:
        // even-odd (ray-casting) or non-zero (winding number), selected
        // by the path's PathFillType.
        self.contains(position)
    }

    fn from_given_path(path: Path) -> Option<Self> {
        Some(path)
    }

    fn path_target_descriptor(
        target: PathClipTarget,
        size: Size,
        behavior: Clip,
    ) -> Option<PaintClip> {
        // The token, not a resolved path — see the trait doc for why.
        Some(PaintClip::PathTarget {
            target,
            size,
            behavior,
        })
    }

    fn to_paint_clip(shape: Self, behavior: Clip) -> PaintClip {
        PaintClip::Path {
            path: shape,
            behavior,
        }
    }
}

// =============================================================================
// RenderClip<S> — generic clip render object
// =============================================================================

/// A render object that clips its child to the geometry produced by `S`.
///
/// The shape parameter `S` is one of [`Rect`], [`RRect`], [`RSuperellipse`], [`Oval`],
/// or [`Path`] via the sealed [`ClipGeometry`] trait. Pick the right type
/// alias for ergonomic construction:
///
/// * [`RenderClipRect`] — axis-aligned rectangular clip.
/// * [`RenderClipRRect`] — rounded rectangle clip.
/// * [`RenderClipRSuperellipse`] — rounded superellipse clip.
/// * [`RenderClipOval`] — inscribed-ellipse clip.
/// * [`RenderClipPath`] — arbitrary path clip.
///
/// # Custom clip sources
///
/// By default the clip uses the entire box (`S::default_for_size(size)`).
/// `RenderClipRRect` can carry a data-only [`BorderRadius`], and
/// `RenderClipPath` can carry a data-only owner-lane [`PathClipTarget`].
pub struct RenderClip<S: ClipGeometry> {
    /// The clip behavior to use when applying the shape.
    clip_behavior: Clip,
    /// Optional rounded-rect border radius. Only meaningful for
    /// `RenderClipRRect`; other `RenderClip<S>` instantiations ignore it.
    border_radius_source: Option<BorderRadius>,
    /// The application's path function; only `RenderClipPath` has one.
    path_source: Option<Box<PathSource>>,
    /// A caller-supplied clip shape that replaces `S::default_for_size`.
    ///
    /// Data, not a callback — see `set_clip_shape` for why that is the right
    /// shape here and what it does not cover.
    clip_shape: Option<S>,
    /// Whether we have a child (tracked for hit testing).
    has_child: bool,
    /// Keeps the generic shape parameter part of the render object's type even
    /// when all runtime clip sources are data tokens.
    shape: PhantomData<S>,
}

impl<S: ClipGeometry> RenderClip<S> {
    /// Creates a clip render object with the given clip behavior and the
    /// default clipper (whole box).
    pub fn new(clip_behavior: Clip) -> Self {
        Self {
            clip_behavior,
            border_radius_source: None,
            path_source: None,
            clip_shape: None,
            has_child: false,
            shape: PhantomData,
        }
    }

    /// Creates an anti-aliased clip (`Clip::AntiAlias`).
    pub fn anti_alias() -> Self {
        Self::new(Clip::AntiAlias)
    }

    /// Creates a hard-edge clip (`Clip::HardEdge`).
    pub fn hard_edge() -> Self {
        Self::new(Clip::HardEdge)
    }

    /// Replaces the clip behavior and reports a composited-layer update
    /// when changed.
    ///
    /// The clip is a layer property read from [`Self::paint_effects`]: a
    /// behavior change patches the retained clip layer in the enclosing
    /// repaint boundary's capture rather than repainting the subtree. There
    /// is no structural threshold to cross here the way opacity has one at
    /// alpha 0/255 — the clip layer exists at every `Clip` value, including
    /// `Clip::None` (see [`PaintClip`]'s docs) — so this setter never needs
    /// a second impact bit for that reason.
    ///
    /// Switching to or from `Clip::None` also reports
    /// [`RenderUpdateImpact::SEMANTICS`](flui_rendering::RenderUpdateImpact::SEMANTICS):
    /// [`describe_approximate_paint_clip`](RenderBox::describe_approximate_paint_clip)
    /// clips the children's semantics only while a clip applies, so content
    /// outside the bounds turns hidden or visible to assistive technology.
    pub fn set_clip_behavior(&mut self, clip_behavior: Clip) -> flui_rendering::RenderUpdateImpact {
        if self.clip_behavior == clip_behavior {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        let clips_semantics = (self.clip_behavior == Clip::None) != (clip_behavior == Clip::None);
        self.clip_behavior = clip_behavior;
        // The patched layer asks the application's function anew.
        self.forget_given_path();
        if clips_semantics {
            flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
                | flui_rendering::RenderUpdateImpact::SEMANTICS
        } else {
            flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
        }
    }

    /// Returns the current clip behavior.
    #[inline]
    pub fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// Returns whether a custom clipper has been installed.
    #[inline]
    pub fn has_custom_clipper(&self) -> bool {
        self.border_radius_source.is_some() || self.path_target().is_some()
    }

    /// Returns the caller-supplied clip shape, if one replaces the default
    /// whole box.
    #[must_use]
    pub fn clip_shape(&self) -> Option<&S> {
        self.clip_shape.as_ref()
    }

    /// Replaces the default whole-box clip with a fixed shape.
    ///
    /// **Data, not a callback, and that is the whole design.** A callback
    /// clipper — an abstract type with `get_clip(size)` and a hand-written
    /// `should_reclip(old)` — is typically a fixed value that ignores the
    /// `size` it is handed and compares itself to the old one. In Rust that is
    /// a field and a `!=`.
    ///
    /// What that buys, concretely:
    ///
    /// * **No `should_reclip` to get wrong.** A hand-written version needs a
    ///   downcast that silently degrades to always- or never-reclip if written
    ///   badly. Here the comparison is the derived `PartialEq` the setter
    ///   already performs, so a wrong answer is not expressible.
    /// * **No identity token, so no repaint per rebuild.** A closure cannot be
    ///   compared, so a closure-based clipper needs an identity the caller has
    ///   to keep stable across rebuilds — the trap `ClipPath` carries today
    ///   (issue #856). A value has identity by construction.
    /// * **`Send + Sync`, so it lives in the render object** rather than in an
    ///   owner-lane side table resolved at paint time.
    ///
    /// **What it does not cover, stated rather than dropped:** a clip that is a
    /// FUNCTION of the box's size. If you need it, `ClipPath::new(|size| …)` takes a
    /// closure and a path can express any rect or oval, so the capability
    /// exists — it is these two convenience widgets that do not carry it.
    ///
    /// A changed shape reports a composited-layer update, plus semantics
    /// (the clipped accessibility rect moves with it): the shape is a layer
    /// property read from [`Self::paint_effects`], patched in place under a
    /// retained boundary rather than repainting the subtree.
    pub fn set_clip_shape(&mut self, shape: Option<S>) -> flui_rendering::RenderUpdateImpact {
        if self.clip_shape.as_ref() == shape.as_ref() {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.clip_shape = shape;
        flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
            | flui_rendering::RenderUpdateImpact::SEMANTICS
    }

    /// Builder form of [`set_clip_shape`](Self::set_clip_shape).
    #[must_use]
    pub fn with_clip_shape(mut self, shape: S) -> Self {
        self.clip_shape = Some(shape);
        self
    }

    fn path_target(&self) -> Option<&PathClipTarget> {
        self.path_source.as_ref()?.target()
    }

    fn forget_given_path(&self) {
        if let Some(source) = &self.path_source {
            source.forget();
        }
    }

    /// Computes the clip shape for the given laid-out `size`, eagerly
    /// resolving an owner-lane path target (running the registered clipper)
    /// when one is installed.
    ///
    /// Called from `hit_test()` and `describe_approximate_paint_clip()`,
    /// both `&self`; the size is supplied by the driver (`ctx.own_size()` /
    /// the semantics walk). [`Self::clip_descriptor`] is the paint-side
    /// counterpart: same source precedence, but a path target stays an
    /// unresolved token there — see its doc for why.
    fn resolve_clip(&self, size: Size) -> S {
        if let Some(shape) = &self.clip_shape {
            return shape.clone();
        }
        self.border_radius_source
            .and_then(|border_radius| S::resolve_border_radius(border_radius, size))
            .or_else(|| {
                // A target that cannot answer leaves the whole box, as the paint walk does
                // with it (`resolve_path_clip`).
                let path = self.path_source.as_ref()?.path(size)?.ok()?;
                S::from_given_path(path)
            })
            .unwrap_or_else(|| S::default_for_size(size))
    }

    /// Produces the node-local [`PaintClip`] descriptor for the laid-out
    /// `size`, following exactly [`Self::resolve_clip`]'s source precedence:
    /// a fixed `clip_shape`, then a data-only `border_radius_source`, then an
    /// owner-lane path target, then the shape's whole-box default.
    ///
    /// Unlike `resolve_clip`, an owner-lane path target here does NOT run
    /// the registered clipper: `S::path_target_descriptor` hands back the
    /// token as data, and the paint walk resolves it through
    /// [`resolve_path_clip`](flui_rendering::traits::resolve_path_clip) inside
    /// the paint frame. That purity is what
    /// makes it safe to call from [`RenderBox::paint_effects`] below on a
    /// coordinate query (`transform_to`'s default `apply_paint_transform`)
    /// outside any paint walk — building this value never runs a caller's
    /// clipper. Paint, hit-test and semantics still resolve the same target
    /// eagerly through `resolve_clip`, so all three agree on the shape.
    fn clip_descriptor(&self, size: Size) -> PaintClip {
        if let Some(shape) = &self.clip_shape {
            return S::to_paint_clip(shape.clone(), self.clip_behavior);
        }
        if let Some(shape) = self
            .border_radius_source
            .and_then(|border_radius| S::resolve_border_radius(border_radius, size))
        {
            return S::to_paint_clip(shape, self.clip_behavior);
        }
        if let Some(descriptor) = self
            .path_target()
            .cloned()
            .and_then(|target| S::path_target_descriptor(target, size, self.clip_behavior))
        {
            return descriptor;
        }
        S::to_paint_clip(S::default_for_size(size), self.clip_behavior)
    }
}

/// Clip shapes with corners a [`BorderRadius`] can round: the rounded
/// rectangle and the rounded superellipse.
///
/// Sealed with [`ClipGeometry`], so only those shapes get the border-radius
/// setters on [`RenderClip`].
pub trait RoundedClipGeometry: ClipGeometry {}

impl RoundedClipGeometry for RRect {}
impl RoundedClipGeometry for RSuperellipse {}

impl<S: RoundedClipGeometry> RenderClip<S> {
    /// Returns the data-only border radius used to compute the rounded
    /// clip, if one is installed.
    #[must_use]
    pub const fn border_radius(&self) -> Option<BorderRadius> {
        self.border_radius_source
    }

    /// Builder: sets the data-only border radius.
    #[must_use]
    pub fn with_border_radius(mut self, border_radius: BorderRadius) -> Self {
        self.border_radius_source = Some(border_radius);
        self
    }

    /// Replaces the border-radius source and reports a composited-layer
    /// update plus semantics when changed.
    ///
    /// The radius is a layer property read from [`Self::paint_effects`]: a
    /// changed radius patches the retained clip layer in the enclosing
    /// repaint boundary's capture rather than repainting the subtree.
    pub fn set_border_radius(
        &mut self,
        border_radius: Option<BorderRadius>,
    ) -> flui_rendering::RenderUpdateImpact {
        if self.border_radius_source == border_radius {
            return flui_rendering::RenderUpdateImpact::NONE;
        }
        self.border_radius_source = border_radius;
        flui_rendering::RenderUpdateImpact::COMPOSITED_LAYER_UPDATE
            | flui_rendering::RenderUpdateImpact::SEMANTICS
    }
}

impl RenderClip<Path> {
    fn path_source_mut(&mut self) -> &mut PathSource {
        self.path_source.get_or_insert_default()
    }

    /// Builder form of [`Self::set_path_clip_source_token`].
    #[must_use]
    pub fn with_path_clip_source_token(mut self, source_token: ClipSourceToken) -> Self {
        let _new = self.path_source_mut().set_token(&source_token);
        self
    }

    /// Replaces the stable path-factory identity.
    ///
    /// A different source changes both the painted clip and clipped
    /// semantics geometry, reported as a composited-layer update plus
    /// semantics: the clip shape is a layer property read from
    /// [`Self::paint_effects`], patched in place under a retained boundary
    /// rather than repainting the subtree. An identical token is a no-op.
    pub fn set_path_clip_source_token(
        &mut self,
        source_token: &ClipSourceToken,
    ) -> RenderUpdateImpact {
        if !self.path_source_mut().set_token(source_token) {
            return RenderUpdateImpact::NONE;
        }
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    }

    /// Returns the owner-local path clip target, if one is installed.
    #[must_use]
    pub fn path_clip_target(&self) -> Option<PathClipTarget> {
        self.path_target().cloned()
    }

    /// Tells the clip that the function behind its target was replaced, so the next hit test asks
    /// the new one. It marks nothing: whether the clip changed is what the
    /// [source token](Self::set_path_clip_source_token) says.
    pub fn path_clipper_replaced(&mut self) {
        self.forget_given_path();
    }

    /// Replaces the owner-local path clip target.
    ///
    /// A changed target reports a composited-layer update plus semantics:
    /// the resolved clip is a layer property read from
    /// [`Self::paint_effects`], patched in place under a retained boundary
    /// rather than repainting the subtree.
    pub fn set_path_clip_target(&mut self, target: Option<PathClipTarget>) -> RenderUpdateImpact {
        if self.path_target() == target.as_ref() || !self.path_source_mut().set_target(target) {
            return RenderUpdateImpact::NONE;
        }
        RenderUpdateImpact::COMPOSITED_LAYER_UPDATE | RenderUpdateImpact::SEMANTICS
    }
}

// `Clone` cannot be derived because `dyn Fn` is not Clone, but Arc is.
impl<S: ClipGeometry> Clone for RenderClip<S> {
    fn clone(&self) -> Self {
        Self {
            clip_behavior: self.clip_behavior,
            border_radius_source: self.border_radius_source,
            path_source: self.path_source.clone(),
            clip_shape: self.clip_shape.clone(),
            has_child: self.has_child,
            shape: PhantomData,
        }
    }
}

impl<S: ClipGeometry> fmt::Debug for RenderClip<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RenderClip")
            .field("clip_behavior", &self.clip_behavior)
            .field(
                "has_custom_clipper",
                &(self.border_radius_source.is_some() || self.path_target().is_some()),
            )
            .field("has_border_radius", &self.border_radius_source.is_some())
            .field("has_path_clip_target", &self.path_target().is_some())
            .field(
                "path_clip_source_token",
                &self.path_source.as_ref().and_then(|source| source.token()),
            )
            .field("has_clip_shape", &self.clip_shape.is_some())
            .field("has_child", &self.has_child)
            .finish()
    }
}

impl<S: ClipGeometry> Default for RenderClip<S> {
    fn default() -> Self {
        Self::anti_alias()
    }
}

impl<S: ClipGeometry> flui_foundation::inspect::Inspect for RenderClip<S> {
    fn kind(&self) -> &'static str {
        S::DIAGNOSTIC_NAME
    }

    fn inspect(&self, out: &mut flui_foundation::inspect::Fields<'_>) {
        out.field("clip_behavior", &self.clip_behavior);
        out.field(
            "custom_clipper",
            &(self.border_radius_source.is_some()
                || self.path_target().is_some()
                || self.clip_shape.is_some()),
        )
        .default(&false);
    }
}

impl<S: ClipGeometry> RenderBox for RenderClip<S> {
    type Arity = Single;
    type ParentData = BoxParentData;

    /// `hit_test` misses outside the size before anything else, and the type
    /// has no hit-test transform or expanded hit area (ADR-0440).
    const HIT_TEST_STAYS_IN_SIZE: bool = true;

    flui_rendering::forward_single_child_box_layout!();

    flui_rendering::forward_single_child_box_queries!();

    /// Splices the child's fragment directly — no scope push here.
    ///
    /// The clip is reported through [`Self::paint_effects`] instead: the
    /// pipeline wraps the node's entire fragment (this splice) in the
    /// `PaintClip` layer `paint_effects` describes, BEFORE replaying it —
    /// the same split `RenderTransform::paint` makes between `paint` and
    /// `paint_effects` for its own layer (`crates/flui-objects/src/layout/transform.rs`).
    /// Pushing the clip again here would wrap the child in it twice.
    fn paint(&self, ctx: &mut flui_rendering::context::PaintContext<'_, Single>) {
        // The paint walk asks the application's function for the path it draws; what a hit test
        // kept before may be another one. `paint_effects` answers coordinate queries too, so it
        // forgets nothing.
        self.forget_given_path();
        ctx.paint_child();
    }

    /// Reports this node's clip as a composited-layer-patchable effect.
    ///
    /// Unconditional, including at [`Clip::None`]: a [`PaintClip`] with
    /// `behavior: Clip::None` is still a layer scope the engine skips
    /// pushing, not the absence of one (see [`PaintClip`]'s own docs) — so
    /// `set_clip_behavior` crossing `Clip::None` is a property update on an
    /// existing layer, never a structural add/remove of one.
    fn paint_effects(&self, size: Size) -> PaintEffects {
        PaintEffects::NONE.with_clip(self.clip_descriptor(size))
    }

    /// Content this clip paints over carries no accessibility presence.
    ///
    /// Reports the clip when the behaviour is not `None`. Without this the
    /// semantics walk saw the trait's `None` default, so a `ClipRect` published full-size rects for children it visibly cut
    /// in half — the clip was honoured by paint and by hit-test, and by
    /// nothing a screen reader could see.
    ///
    /// No `describe_semantics_clip` counterpart: a clip keeps no cache area
    /// the way a viewport does, so it has nothing wider than its paint clip to
    /// grant. Content it clips away is gone, not merely off-screen.
    fn describe_approximate_paint_clip(&self, _child_slot: usize, size: Size) -> Option<Rect<f64>> {
        if self.clip_behavior == Clip::None {
            return None;
        }
        Some(S::approximate_bounds(|| self.resolve_clip(size), size))
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Single, BoxParentData>) -> bool {
        if !ctx.is_within_own_size() {
            return false;
        }
        // Honour the clip: a hit outside the clip shape doesn't reach
        // the child. At `Clip::None` nothing is clipped — paint pushes no
        // clip and semantics reports none — so hits are not clipped either.
        if self.clip_behavior != Clip::None {
            let position = Point::new(ctx.x(), ctx.y());
            let shape = self.resolve_clip(ctx.own_size());
            if !S::contains(&shape, position) {
                return false;
            }
        }
        if self.has_child {
            ctx.hit_test_child_at_offset(0, Offset::ZERO)
        } else {
            false
        }
    }
}

// =============================================================================
// Type aliases — ergonomic per-shape names.
// =============================================================================

/// Rectangular clip.
pub type RenderClipRect = RenderClip<Rect<f64>>;

/// Rounded-rectangle clip.
pub type RenderClipRRect = RenderClip<RRect>;

/// Rounded-superellipse clip: corners blend continuously into the edges.
pub type RenderClipRSuperellipse = RenderClip<RSuperellipse>;

/// Oval (inscribed-ellipse) clip.
pub type RenderClipOval = RenderClip<Oval>;

/// Arbitrary-path clip.
pub type RenderClipPath = RenderClip<Path>;

// =============================================================================
// Tests
// =============================================================================
