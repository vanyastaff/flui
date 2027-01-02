//! `RenderSliverClip<S>`: a sliver that passes layout through to its one sliver child and clips
//! it to a rectangle ([`RenderSliverClipRect`]) or a rounded rectangle
//! ([`RenderSliverClipRRect`]) built over the sliver's maximum paint rectangle.
//!
//! # The clip is one answer, computed from the kept layout
//!
//! The node keeps the constraints and the geometry of its last layout ([`Through<Kept>`](Through)),
//! and the shape is a function of them and of the configuration: [`MaxPaintRect`] of the two, with
//! its leading edge moved to the end of a preceding pinned sliver's overlap unless
//! [`ClipOverlapBehavior::None`] says otherwise. Paint, hit testing, semantics and the input regions
//! are cut by that one hook ([`Hooks::clip_in_paint`]), so a change of the corners or of the overlap
//! behaviour repaints and republishes, and lays nothing out.
//!
//! - **No layout, no child.** While the last layout failed the node keeps none, and the child is
//!   neither painted, hit nor published. A child whose layout panics, or fails with an
//!   error the walk does not hand back, is replaced by the walk's stand-in, over whose zero
//!   geometry the shape is empty. A later pass that serves the poisoned child the geometry it last
//!   committed keeps the constraints that geometry was laid out under, so the shape stays over the
//!   content the child paints. While an unpoisoned child keeps its parent unsettled
//!   (`RenderFlags::LAYOUT_UNSETTLED`), paint, hit testing and semantics skip that parent; once
//!   a failing box poisons at a zero stand-in, its enclosing annotations container is settled and
//!   at `Clip::None` nothing cuts its zero-area semantics node.
//! - **Finite.** Over a shape that is not finite (a constraint or a corner radius that is not) the
//!   child is not painted, hit or published while the behaviour clips, and at `Clip::None`, which
//!   reads no shape, it is shown whole. A negative corner radius is a square corner.
//! - **An empty shape** shows nothing and is not hit. Containment is inclusive on every edge, the
//!   form `Rect::contains` and `RRect::contains` give every clip render object until ADR-0098 §3
//!   is built (`docs/gaps.md`). The reported clip is the shape's bounding rectangle, through which
//!   the semantics and input-region walks cut the child by the rule every authored clip follows. At
//!   `Clip::None` the child is painted and hit whole and no clip is reported.
//!
//! Flutter's `describeApproximatePaintClip` of a sliver clip reports the maximum paint rectangle
//! before the overlap moves it; here it reports the moved shape, so the semantics of content under
//! a pinned header are cut where its paint is. Flutter's custom clipper is not offered: the
//! box clips keep one, and no report asks for the sliver form.

use flui_foundation::geometry::{Axis, RRect, Radius, Rect};
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::paint::Clip;
use flui_painting::styling::BorderRadius;
use flui_rendering::{
    RenderUpdateImpact,
    constraints::{AxisDirection, MovesAlong, SliverConstraints, SliverGeometry},
    layout::{Hooks, Kept, LaidOutNode, Render, RenderConfig, Through},
    traits::PaintClip,
};

use super::kept_place;
use super::max_paint_rect::MaxPaintRect;
use crate::shown::seen_otherwise;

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
    use super::{Axis, BorderRadius, Clip, ClipOverlapBehavior, PaintClip, RRect, Radius, Rect};

    /// What a sliver clip needs of its shape: building it over a rectangle, moving one of its
    /// edges and its paint clip. The trait is the sliver module's own, so the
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

        /// Whether every value of the shape is finite.
        fn is_finite(&self) -> bool;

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

        fn is_finite(&self) -> bool {
            Rect::is_finite(self)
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

        fn is_finite(&self) -> bool {
            RRect::is_finite(self)
        }

        fn to_paint_clip(self, behavior: Clip) -> PaintClip {
            PaintClip::RRect {
                rrect: self.into(),
                behavior,
            }
        }
    }
}

/// The clip shapes a [`RenderSliverClip`] takes: a rectangle and a rounded rectangle.
///
/// Sealed: only these two shapes implement it.
pub trait SliverClipGeometry: sealed::SliverClipShape {}

impl SliverClipGeometry for Rect {}
impl SliverClipGeometry for RRect {}

/// A sliver that clips its sliver child to a shape `S` over its maximum paint rectangle: see the
/// module documentation.
///
/// Use the aliases [`RenderSliverClipRect`] and [`RenderSliverClipRRect`].
///
/// ```
/// use flui_objects::{ClipOverlapBehavior, RenderSliverClipRRect};
/// use flui_painting::paint::Clip;
/// use flui_painting::styling::{BorderRadius, BorderRadiusExt as _};
///
/// let clip = RenderSliverClipRRect::new()
///     .with_border_radius(BorderRadius::circular(12.0))
///     .with_overlap_behavior(ClipOverlapBehavior::PreserveShape);
/// assert_eq!(clip.clip_behavior(), Clip::AntiAlias);
/// ```
#[derive(Debug, Clone, PartialEq, RenderConfig)]
pub struct RenderSliverClip<S: SliverClipGeometry> {
    #[affects(by = behavior_change)]
    clip_behavior: Clip,
    #[affects(by = seen_otherwise)]
    overlap_behavior: ClipOverlapBehavior,
    #[affects(by = seen_otherwise)]
    corners: S::Corners,
}

/// The paint, and the semantics where the clip begins or ends to cut them.
fn behavior_change(shown: &Clip, next: &Clip) -> RenderUpdateImpact {
    if (*shown == Clip::None) == (*next == Clip::None) && shown != next {
        RenderUpdateImpact::PAINT
    } else {
        seen_otherwise(shown, next)
    }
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
        }
    }

    /// How the edge of the shape is drawn; `Clip::None` clips nothing.
    #[must_use]
    pub fn with_clip_behavior(mut self, clip_behavior: Clip) -> Self {
        self.clip_behavior = clip_behavior;
        self
    }

    /// What the clip does where a pinned sliver before it overlaps it.
    #[must_use]
    pub fn with_overlap_behavior(mut self, overlap_behavior: ClipOverlapBehavior) -> Self {
        self.overlap_behavior = overlap_behavior;
        self
    }

    /// How the child is clipped; `Clip::None` clips nothing.
    #[must_use]
    pub fn clip_behavior(&self) -> Clip {
        self.clip_behavior
    }

    /// What the clip does where a pinned sliver before it overlaps it.
    #[must_use]
    pub fn overlap_behavior(&self) -> ClipOverlapBehavior {
        self.overlap_behavior
    }
}

impl RenderSliverClip<RRect> {
    /// The radii of the rounded clip's corners. Over a radius that is not finite the clip has no
    /// shape: while the behaviour clips the child is not shown, and at `Clip::None` it is shown
    /// whole. A negative radius is a square corner.
    #[must_use]
    pub fn with_border_radius(mut self, border_radius: BorderRadius) -> Self {
        self.corners = border_radius;
        self
    }

    /// The radii of the rounded clip's corners.
    #[must_use]
    pub fn border_radius(&self) -> BorderRadius {
        self.corners
    }
}

/// The shape over the last layout, moved by its overlap; `None` before a layout and where the
/// shape is not finite.
fn shape<S: SliverClipGeometry>(laid_out_node: &LaidOutNode<'_, RenderSliverClip<S>>) -> Option<S> {
    let node = laid_out_node.node;
    let laid = laid_out_node.laid()?;
    let whole = S::over(
        MaxPaintRect::of(&laid.constraints, &laid.geometry).rect(),
        node.corners,
    );
    let shape = match node.overlap_behavior {
        ClipOverlapBehavior::None => whole,
        behavior => moved_to_overlap(&whole, &laid.constraints, &laid.geometry, behavior),
    };
    shape.is_finite().then_some(shape)
}

impl<S: SliverClipGeometry> Render for RenderSliverClip<S> {
    type Children = Through<Kept>;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .clip_in_paint(|laid_out_node| {
            let behavior = laid_out_node.node.clip_behavior;
            // Without a shape nothing is left of the child.
            Some(shape(laid_out_node).map_or(
                PaintClip::Rect {
                    rect: Rect::ZERO,
                    behavior,
                },
                |shape| shape.to_paint_clip(behavior),
            ))
        })
        .visits(|laid_out_node, _| {
            laid_out_node.node.clip_behavior == Clip::None || shape(laid_out_node).is_some()
        })
        // Its edge stays at the one of the viewport, or at a header over it, while the content moves
        // on: rows that come back in from there are past it.
        .moves_along(|clip, constraints, child| {
            if clip.clip_behavior == Clip::None
                || clip.overlap_behavior == ClipOverlapBehavior::None
            {
                MovesAlong::FREELY
            } else {
                let begins = kept_place::distance_to_hold(constraints);
                // What the child pins stays in the clip past the end of it.
                let ends = if child.pinned_extent > 0.0 {
                    f64::INFINITY
                } else {
                    constraints.edge_distance + child.scroll_extent
                };
                kept_place::moves_outside(constraints, begins, ends)
            }
        })
        .inspect(|laid_out_node, out| {
            out.field("clip", &shape(laid_out_node).map(|shape| shape.bounds()));
        });
}

/// `shape` with its leading edge moved to the origin Flutter's `getClipOriginForOverlap` gives:
/// the part of the shape that may slide under the overlap (`inside_extent`, less what the sliver keeps
/// pinned past its end) is pushed up by the scroll offset, and the edge stays at or after minus that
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
    let flexible =
        (shape.inside_extent(constraints.axis(), behavior) - geometry.pinned_extent).max(0.0);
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
