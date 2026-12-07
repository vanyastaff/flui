//! `RenderSliverClip<S>`: a sliver that passes layout through to its one sliver child and clips
//! it to a rectangle ([`RenderSliverClipRect`]) or a rounded rectangle
//! ([`RenderSliverClipRRect`]) built over the sliver's maximum paint rectangle.
//!
//! # The clip is one answer, written when layout commits
//!
//! The layout lays the child out under the sliver's own constraints, reports the child's geometry
//! as its own, and then builds the clip: the shape over [`MaxPaintRect`] of those constraints and
//! that geometry, with its leading edge moved to the end of a preceding pinned sliver's overlap
//! unless [`ClipOverlapBehavior::None`] says otherwise. The shape and the frame a hit position
//! is read in ([`SliverFrame`]) are kept as one record. `paint`, `hit_test`, the semantics visit
//! and `describe_approximate_paint_clip` read it and compute nothing of their own, so a child is
//! painted, hit, published and reports its input regions inside the same shape:
//!
//! - **One writer, on every exit.** A layout empties the record before it lays the child out. An
//!   error the walk hands back from the child returns before the record is written, and a panic
//!   of the clip's own layout leaves it empty as well: the child is then neither painted, hit nor
//!   published until a layout of the clip succeeds. A child whose layout panics, or fails with an
//!   error the walk does not hand back, is replaced by the walk's stand-in and the pass returns
//!   `Ok`, so the record is built over the stand-in geometry: zero in the pass that fails, over
//!   which the shape is empty, and the last committed geometry in a later pass that serves the
//!   poisoned child, which the clip shows as the pipeline serves it, as every pass-through sliver
//!   does. That shape is the one the constraints the geometry was computed under build
//!   (`ComputedUnder`, `max_paint_rect.rs`), so it holds what the child paints, at whatever
//!   scroll offset the later pass runs, and a child laid out again while a descendant of it
//!   still fails is clipped where it lays out, at a new width too. The layout context answers only
//!   `descendant_layout_degraded`, which such a later pass sets too, so the clip cannot refuse
//!   the failing pass alone; at `Clip::None` the semantics walk publishes the failed child in
//!   that pass (`docs/gaps.md`, "A lazy sliver whose child's layout fails is hit and published
//!   before it is painted"). The geometry handed on is the child's, which the walk has already
//!   accepted, so a pass that writes the record is one the walk stores.
//! - **Finite.** A shape that is not finite (a constraint or a corner radius that is not) is
//!   refused: the record keeps the frame and no shape, so while the behaviour clips the child is
//!   not painted, hit or published, and at `Clip::None`, which reads no shape, it is shown whole.
//!   A negative corner radius is a square corner.
//! - **Readers delegate.** While the behaviour clips, `paint` draws nothing when the shape is
//!   empty and otherwise draws the child inside it; the pipeline paints no sliver whose geometry
//!   is not visible (`pipeline/owner/paint.rs`), so the record keeps no flag for it. `hit_test`
//!   maps the hit to paint coordinates and, while the behaviour clips, refuses a point outside the
//!   shape (the rounded shape's own containment, not its bounding rectangle) and every point of
//!   an empty one. Containment is inclusive on every edge, the form `Rect::contains` and
//!   `RRect::contains` give every clip render object until ADR-0098 §3 is built (`docs/gaps.md`).
//!   The reported clip is the shape's bounding rectangle, through which the semantics and
//!   input-region walks cut the child by the rule every authored clip follows. At `Clip::None`
//!   the child is painted and hit whole and no clip is reported.
//!
//! Flutter's `describeApproximatePaintClip` of a sliver clip reports the maximum paint rectangle
//! before the overlap moves it; here it reports the moved shape, so the semantics of content under
//! a pinned header are cut where its paint is. Flutter's custom clipper is not offered: the
//! box clips keep one, and no report asks for the sliver form.

use std::fmt;

use flui_foundation::Single;
use flui_foundation::geometry::{Axis, Point, RRect, Radius, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::paint::Clip;
use flui_painting::styling::BorderRadius;
use flui_rendering::{
    RenderResult, RenderUpdateImpact,
    constraints::{AxisDirection, SliverConstraints, SliverGeometry},
    context::{PaintContext, SliverHitTestContext, SliverLayoutContext},
    parent_data::SliverPhysicalParentData,
    traits::{PaintClip, RenderSliver},
};

use super::max_paint_rect::{ComputedUnder, MaxPaintRect};
use super::pass_through;
use crate::shown::SliverFrame;

/// What a sliver clip does where a pinned sliver before it overlaps it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, flui_foundation::inspect::Inspect)]
#[non_exhaustive]
pub enum ClipOverlapBehavior {
    /// The clip keeps its whole rectangle: content under the overlap is painted and hit there,
    /// and shows through a translucent header.
    None,
    /// The clip's leading edge moves to the end of the overlap, so nothing the overlap covers is
    /// painted, hit or published. A rounded clip keeps its corner radii at the moved edge.
    #[default]
    FollowEdge,
    /// The leading edge moves as under [`FollowEdge`](Self::FollowEdge), but a rounded clip
    /// stops shrinking once only its corners are left and then moves with its content, so its
    /// corners slide under the overlap instead of being squeezed. A rectangle has no corners to
    /// keep, and for it this is [`FollowEdge`](Self::FollowEdge).
    PreserveShape,
}

mod sealed {
    use super::{
        Axis, BorderRadius, Clip, ClipOverlapBehavior, PaintClip, Point, RRect, Radius, Rect,
    };

    /// What a sliver clip needs of its shape: building it over a rectangle, moving one of its
    /// edges, its containment and its paint clip. The trait is the sliver module's own, so the
    /// module imports nothing of the box clips in `proxy`, which import `sliver` (ADR-0081 §5).
    pub trait SliverClipShape: Clone + std::fmt::Debug + PartialEq + 'static {
        /// What the shape is built from besides its rectangle: nothing for a rectangle, the
        /// corner radii for a rounded one.
        type Corners: Copy + PartialEq + Default + std::fmt::Debug + 'static;

        /// The behaviour a new clip of this shape takes, Flutter's default for it.
        const DEFAULT_CLIP: Clip;

        /// The render object's name in diagnostics.
        const KIND: &'static str;

        /// The shape over `rect`.
        fn over(rect: Rect, corners: Self::Corners) -> Self;

        /// The shape's bounding rectangle.
        fn bounds(&self) -> Rect;

        /// The same shape with the bounding rectangle `rect`; a rounded shape keeps its radii.
        fn with_bounds(&self, rect: Rect) -> Self;

        /// How much of the shape's extent along `axis` may slide under an overlap before its
        /// leading edge moves, under `behavior`.
        fn inside_extent(&self, axis: Axis, behavior: ClipOverlapBehavior) -> f64;

        /// Whether the shape encloses no area.
        fn is_empty(&self) -> bool;

        /// Whether every value of the shape is finite.
        fn is_finite(&self) -> bool;

        /// Whether `at` lies in the shape, edges included: the shape's own containment, the
        /// form every clip render object reads until ADR-0098 §3 is built.
        fn contains(&self, at: Point) -> bool;

        /// The paint clip of the shape at `behavior`.
        fn to_paint_clip(self, behavior: Clip) -> PaintClip;
    }

    impl SliverClipShape for Rect {
        type Corners = ();

        const DEFAULT_CLIP: Clip = Clip::HardEdge;
        const KIND: &'static str = "RenderSliverClipRect";

        fn over(rect: Rect, _corners: ()) -> Self {
            rect
        }

        fn bounds(&self) -> Rect {
            *self
        }

        fn with_bounds(&self, rect: Rect) -> Self {
            rect
        }

        fn inside_extent(&self, axis: Axis, _behavior: ClipOverlapBehavior) -> f64 {
            match axis {
                Axis::Horizontal => self.width(),
                Axis::Vertical => self.height(),
            }
        }

        fn is_empty(&self) -> bool {
            Rect::is_empty(self)
        }

        fn is_finite(&self) -> bool {
            Rect::is_finite(self)
        }

        fn contains(&self, at: Point) -> bool {
            Rect::contains(self, at)
        }

        fn to_paint_clip(self, behavior: Clip) -> PaintClip {
            PaintClip::Rect {
                rect: self,
                behavior,
            }
        }
    }

    impl SliverClipShape for RRect {
        type Corners = BorderRadius;

        const DEFAULT_CLIP: Clip = Clip::AntiAlias;
        const KIND: &'static str = "RenderSliverClipRRect";

        /// A negative radius is a square corner, as in Flutter's `BorderRadius.toRRect`; a radius
        /// that is not finite is kept, so the shape is refused as not finite.
        fn over(rect: Rect, corners: BorderRadius) -> Self {
            let square_if_negative = |radius: Radius<f64>| {
                let length = |value: f64| {
                    if value < 0.0 && value.is_finite() {
                        0.0
                    } else {
                        value
                    }
                };
                Radius::elliptical(length(radius.x), length(radius.y))
            };
            RRect::from_rect_and_corners(
                rect,
                square_if_negative(corners.top_left),
                square_if_negative(corners.top_right),
                square_if_negative(corners.bottom_right),
                square_if_negative(corners.bottom_left),
            )
        }

        fn bounds(&self) -> Rect {
            self.bounding_rect()
        }

        fn with_bounds(&self, rect: Rect) -> Self {
            RRect::new(
                rect,
                self.top_left,
                self.top_right,
                self.bottom_right,
                self.bottom_left,
            )
        }

        /// Under [`ClipOverlapBehavior::PreserveShape`], the extent of the part between the
        /// corners as they are drawn ([`RRect::normalized`]), so radii longer than the shape
        /// count at the length they are drawn; under the others, the whole extent.
        fn inside_extent(&self, axis: Axis, behavior: ClipOverlapBehavior) -> f64 {
            let preserves = behavior == ClipOverlapBehavior::PreserveShape;
            let drawn = self.normalized();
            match axis {
                Axis::Horizontal if preserves => {
                    self.width()
                        - drawn.top_left.x.max(drawn.bottom_left.x)
                        - drawn.top_right.x.max(drawn.bottom_right.x)
                }
                Axis::Vertical if preserves => {
                    self.height()
                        - drawn.top_left.y.max(drawn.top_right.y)
                        - drawn.bottom_left.y.max(drawn.bottom_right.y)
                }
                Axis::Horizontal => self.width(),
                Axis::Vertical => self.height(),
            }
        }

        fn is_empty(&self) -> bool {
            RRect::is_empty(self)
        }

        fn is_finite(&self) -> bool {
            self.rect.is_finite()
                && [
                    self.top_left,
                    self.top_right,
                    self.bottom_right,
                    self.bottom_left,
                ]
                .iter()
                .all(|radius| radius.x.is_finite() && radius.y.is_finite())
        }

        fn contains(&self, at: Point) -> bool {
            RRect::contains(self, at)
        }

        fn to_paint_clip(self, behavior: Clip) -> PaintClip {
            PaintClip::RRect {
                rrect: self,
                behavior,
            }
        }
    }
}

/// The clip shapes a [`RenderSliverClip`] takes: a rectangle and a rounded rectangle, the shape
/// parameters of `RenderClipRect` and `RenderClipRRect`.
///
/// Sealed: only these two shapes implement it.
pub trait SliverClipGeometry: sealed::SliverClipShape {}

impl SliverClipGeometry for Rect {}
impl SliverClipGeometry for RRect {}

/// What the last committed layout shows of the child: the shape it is clipped to and how a hit
/// position is read. A shown record beside `OverflowClip` and `SliverParts` (`crate::shown`):
/// the harness's keeper guard names it, so its keeper runs the shared row.
#[derive(Debug, Clone)]
struct ShownClip<S> {
    /// In the sliver's paint coordinates; `None` when the shape is not finite, which leaves the
    /// child unshown while the behaviour clips and shown whole at `Clip::None`, where no shape
    /// is read.
    shape: Option<S>,
    frame: SliverFrame,
}

/// A sliver that clips its sliver child to a shape `S` over its maximum paint rectangle: see the
/// module documentation.
///
/// Use the aliases [`RenderSliverClipRect`] and [`RenderSliverClipRRect`].
#[derive(Clone)]
pub struct RenderSliverClip<S: SliverClipGeometry> {
    clip_behavior: Clip,
    overlap_behavior: ClipOverlapBehavior,
    corners: S::Corners,
    /// Written by `perform_layout` alone; `None` until a layout succeeds.
    shown: Option<ShownClip<S>>,
    /// The constraints of the layout that computed the geometry the shape is built over.
    computed: ComputedUnder,
}

/// A sliver clipped to a rectangle; it clips with `Clip::HardEdge` by default.
pub type RenderSliverClipRect = RenderSliverClip<Rect>;

/// A sliver clipped to a rounded rectangle; it clips with `Clip::AntiAlias` by default.
pub type RenderSliverClipRRect = RenderSliverClip<RRect>;

impl<S: SliverClipGeometry> RenderSliverClip<S> {
    /// A clip with the shape's default behaviour, [`ClipOverlapBehavior::FollowEdge`] and, for a
    /// rounded clip, square corners.
    #[must_use]
    pub fn new() -> Self {
        Self {
            clip_behavior: S::DEFAULT_CLIP,
            overlap_behavior: ClipOverlapBehavior::default(),
            corners: S::Corners::default(),
            shown: None,
            computed: ComputedUnder::default(),
        }
    }

    /// How the child is clipped; `Clip::None` clips nothing.
    #[must_use]
    pub fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// Sets how the child is clipped. The shape is kept, so the change repaints; crossing
    /// `Clip::None` also changes what the semantics walk is told and republishes semantics.
    pub fn set_clip_behavior(&mut self, clip_behavior: Clip) -> RenderUpdateImpact {
        if self.clip_behavior == clip_behavior {
            return RenderUpdateImpact::NONE;
        }
        let crosses_none = (self.clip_behavior == Clip::None) != (clip_behavior == Clip::None);
        self.clip_behavior = clip_behavior;
        if crosses_none {
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
        } else {
            RenderUpdateImpact::PAINT
        }
    }

    /// What the clip does where a pinned sliver before it overlaps it.
    #[must_use]
    pub fn overlap_behavior(&self) -> ClipOverlapBehavior {
        self.overlap_behavior
    }

    /// Sets what the clip does under an overlap. The shape is built in layout, so a change lays
    /// the sliver out again.
    pub fn set_overlap_behavior(&mut self, behavior: ClipOverlapBehavior) -> RenderUpdateImpact {
        if self.overlap_behavior == behavior {
            return RenderUpdateImpact::NONE;
        }
        self.overlap_behavior = behavior;
        RenderUpdateImpact::LAYOUT
    }

    /// The shape of a layout under `constraints` that committed `geometry`, built and moved by
    /// its rule; `None` when the shape is not finite.
    fn shape_of(&self, constraints: &SliverConstraints, geometry: &SliverGeometry) -> Option<S> {
        let shape = S::over(MaxPaintRect::of(constraints, geometry).rect(), self.corners);
        let shape = if self.overlap_behavior == ClipOverlapBehavior::None {
            shape
        } else {
            moved_to_overlap(&shape, constraints, geometry, self.overlap_behavior)
        };
        shape.is_finite().then_some(shape)
    }
}

impl RenderSliverClip<RRect> {
    /// The radii of the rounded clip's corners.
    #[must_use]
    pub fn border_radius(&self) -> BorderRadius {
        self.corners
    }

    /// Sets the corner radii. The shape is built in layout, so a change lays the sliver out
    /// again. A radius that is not finite leaves the clip without a shape: while the behaviour
    /// clips the child is not shown, and at `Clip::None` it is shown whole. A negative radius is a
    /// square corner.
    pub fn set_border_radius(&mut self, border_radius: BorderRadius) -> RenderUpdateImpact {
        if self.corners == border_radius {
            return RenderUpdateImpact::NONE;
        }
        self.corners = border_radius;
        RenderUpdateImpact::LAYOUT
    }
}

/// `shape` with its leading edge moved to the origin Flutter's `getClipOriginForOverlap` gives:
/// the part of the shape that may slide under the overlap (`inside_extent`, less the sliver's own
/// obstruction) is pushed up by the scroll offset, and the edge stays at or after minus that
/// part and at or before the end of the overlap. A negative overlap (a preceding sliver that
/// lays out more than it paints, which the commit only warns about) leaves nothing to keep
/// clear of, so the edge stays at or before the sliver's own. The moved edge never passes the
/// opposite one: a child whose maximum paint extent is shorter than half its scroll extent,
/// scrolled past twice that extent, leaves an empty shape at the opposite edge, not an inverted
/// one the walks would read as a rectangle. Where the axis and the growth direction point up or
/// left, the leading edge is the far one, measured back from the paint extent.
fn moved_to_overlap<S: SliverClipGeometry>(
    shape: &S,
    constraints: &SliverConstraints,
    geometry: &SliverGeometry,
    behavior: ClipOverlapBehavior,
) -> S {
    let flexible = (shape.inside_extent(constraints.axis(), behavior)
        - geometry.max_scroll_obstruction_extent)
        .max(0.0);
    // Flutter's lower bound is `-min(flexible, scroll_offset)`. It differs from `-flexible` only
    // where the scroll offset is below `flexible`, and there `flexible - scroll_offset` is above
    // both bounds, so the origin is the same.
    let origin = (flexible - constraints.scroll_offset)
        .max(-flexible)
        .min(constraints.overlap.max(0.0));
    let bounds = shape.bounds();
    let (left, top, right, bottom) = (bounds.left(), bounds.top(), bounds.right(), bounds.bottom());
    let far = geometry.paint_extent - origin;
    shape.with_bounds(
        match constraints
            .growth_direction
            .apply_to_axis_direction(constraints.axis_direction)
        {
            AxisDirection::TopToBottom => {
                Rect::from_ltrb(left, top.max(origin).min(bottom), right, bottom)
            }
            AxisDirection::BottomToTop => {
                Rect::from_ltrb(left, top, right, bottom.min(far).max(top))
            }
            AxisDirection::LeftToRight => {
                Rect::from_ltrb(left.max(origin).min(right), top, right, bottom)
            }
            AxisDirection::RightToLeft => {
                Rect::from_ltrb(left, top, right.min(far).max(left), bottom)
            }
        },
    )
}

impl<S: SliverClipGeometry> Default for RenderSliverClip<S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<S: SliverClipGeometry> fmt::Debug for RenderSliverClip<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct(S::KIND)
            .field("clip_behavior", &self.clip_behavior)
            .field("overlap_behavior", &self.overlap_behavior)
            .field("corners", &self.corners)
            .field("shown", &self.shown)
            .field("computed", &self.computed)
            .finish()
    }
}

impl<S: SliverClipGeometry> Inspect for RenderSliverClip<S> {
    fn kind(&self) -> &'static str {
        S::KIND
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("clip_behavior", &self.clip_behavior)
            .default(&S::DEFAULT_CLIP);
        out.field("overlap_behavior", &self.overlap_behavior)
            .default(&ClipOverlapBehavior::FollowEdge);
    }
}

impl<S: SliverClipGeometry> RenderSliver for RenderSliverClip<S> {
    type Arity = Single;
    type ParentData = SliverPhysicalParentData;

    fn inspect_layout(&self, out: &mut Fields<'_>) {
        let shape = self.shown.as_ref().and_then(|shown| shown.shape.as_ref());
        out.field("clip", &shape.map(sealed::SliverClipShape::bounds));
    }

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Single, SliverPhysicalParentData>,
    ) -> RenderResult<SliverGeometry> {
        self.shown = None;
        let constraints = *ctx.constraints();
        let geometry = pass_through::lay_out_child(ctx, constraints)?;
        let computed_under =
            self.computed
                .constraints(constraints, geometry, ctx.descendant_layout_degraded());
        self.shown = Some(ShownClip {
            shape: self.shape_of(&computed_under, &geometry),
            frame: SliverFrame::new(&constraints, &geometry),
        });
        Ok(geometry)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Single>) {
        let Some(shown) = &self.shown else {
            return;
        };
        if self.clip_behavior == Clip::None {
            ctx.paint_child();
            return;
        }
        let Some(shape) = shown.shape.as_ref().filter(|shape| !shape.is_empty()) else {
            return;
        };
        ctx.with_clip(
            shape.clone().to_paint_clip(self.clip_behavior),
            PaintContext::<Single>::paint_child,
        );
    }

    fn hit_test(
        &self,
        ctx: &mut SliverHitTestContext<'_, Single, SliverPhysicalParentData>,
    ) -> bool {
        let Some(shown) = &self.shown else {
            return false;
        };
        if self.clip_behavior != Clip::None {
            let at = shown
                .frame
                .paint_position(ctx.main_axis(), ctx.cross_axis());
            let inside = shown
                .shape
                .as_ref()
                .is_some_and(|shape| !shape.is_empty() && shape.contains(at));
            if !inside {
                return false;
            }
        }
        pass_through::hit_test_child(ctx)
    }

    fn visits_child_for_semantics(&self, _child_slot: usize, _size: Size) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| self.clip_behavior == Clip::None || shown.shape.is_some())
    }

    fn describe_approximate_paint_clip(&self, _child_slot: usize, _size: Size) -> Option<Rect> {
        if self.clip_behavior == Clip::None {
            return None;
        }
        let shape = self.shown.as_ref().and_then(|shown| shown.shape.as_ref());
        shape.map(sealed::SliverClipShape::bounds)
    }
}
