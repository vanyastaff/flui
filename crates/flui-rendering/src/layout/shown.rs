//! What a mounted node shows of its last layout, as its hooks read it.

use std::fmt;

use flui_foundation::geometry::{Matrix4, Offset, PRECISION_ERROR_TOLERANCE, Point, Rect, Size};

use super::{KeepsPlace, Kept, One, Render, RenderConfig, Through};
use crate::constraints::{SliverConstraints, SliverFrame, SliverGeometry};
use crate::protocol::{BoxProtocol, MainAxisPosition};
use crate::traits::PaintTransform;

/// What a mounted node shows, lent to the hooks that draw or measure: its configuration and what
/// its last layout committed.
#[derive(Debug)]
#[non_exhaustive]
pub struct Shown<'a, T: RenderConfig> {
    /// The configuration.
    pub node: &'a T,
    /// The size of the box, or the absolute paint size of the sliver.
    pub size: Size,
    child: ChildPlace,
    laid: Option<&'a SliverLaid>,
    left: &'a T::Left,
}

impl<'a, T: RenderConfig> Shown<'a, T> {
    pub(super) const fn new(
        node: &'a T,
        size: Size,
        child: ChildPlace,
        laid: Option<&'a SliverLaid>,
        left: &'a T::Left,
    ) -> Self {
        Self {
            node,
            size,
            child,
            laid,
            left,
        }
    }
}

/// Of a box that keeps where its child lies: `Children = One<BoxProtocol, Kept>`.
impl<T: Render<Children = One<BoxProtocol, Kept>>> Shown<'_, T> {
    /// Where the last layout that had an end placed the child, in the coordinates of the box.
    /// `None` without a child, and for one the body did not place.
    #[must_use]
    pub const fn child_rect(&self) -> Option<Rect> {
        self.child.rect
    }

    /// The area that layout aligned the child in ([`Laid::place_in`](super::Laid::place_in)), in the
    /// coordinates of the box. `None` where it was [placed](super::Laid::place) in none.
    #[must_use]
    pub const fn child_area(&self) -> Option<Rect> {
        self.child.area
    }

    /// Whether [`child_rect`](Self::child_rect) is what the box shows: `false` before the first
    /// layout, and from a layout that failed, or rests on a stand-in for a failed descendant,
    /// until one that does not. The child may then lie elsewhere.
    #[must_use]
    pub const fn is_sound(&self) -> bool {
        self.child.is_sound
    }
}

/// Of a box that keeps where its children lie: `One<BoxProtocol, Kept>`, `Many<BoxProtocol, _, Kept>`.
impl<T: Render<Children: KeepsPlace>> Shown<'_, T> {
    /// Whether a child the box shows leaves it on a side by more than a rounding error, or may,
    /// since where it lies is not known: before the first layout, and from a layout that failed, or
    /// that rests such a child on a stand-in for a failed descendant, until one that does not. A box
    /// that cuts what leaves it cuts then.
    #[must_use]
    pub fn overflows(&self) -> bool {
        !self.child.is_sound
            || self
                .child
                .rect
                .is_some_and(|child| leaves(self.size, child))
    }
}

/// Of a node whose layout leaves something for its hooks: `#[keeps(G)]`.
impl<T, G: 'static> Shown<'_, T>
where
    T: RenderConfig<Left = Option<G>>,
{
    /// What the last layout that had an end gave to [`Cx::keep`](super::Cx::keep). `None` before the
    /// first one, and after one that left nothing.
    #[must_use]
    pub const fn kept(&self) -> Option<&G> {
        self.left.as_ref()
    }
}

/// Of a sliver that keeps its last layout: `Children = Through<Kept>`.
impl<T: Render<Children = Through<Kept>>> Shown<'_, T> {
    /// What the last layout was given and gave. `None` before the first one has ended, and from a
    /// layout that failed until one that does not: the node is neither painted, hit nor presented
    /// with its child then.
    #[must_use]
    pub const fn laid(&self) -> Option<&SliverLaid> {
        self.laid
    }
}

/// The last layout of a sliver, as [`Shown::laid`] lends it to its hooks.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct SliverLaid {
    /// The constraints the geometry follows from. Where the walk served the geometry of a child
    /// whose layout had failed, they are those the child had when it was laid out last, since that is
    /// where it paints.
    pub constraints: SliverConstraints,
    /// The geometry of the sliver, which the walk accepted.
    pub geometry: SliverGeometry,
}

impl SliverLaid {
    /// Where a hit position lies in the paint coordinates of the sliver.
    pub(super) fn paint_position(&self, at: MainAxisPosition) -> Point {
        let Self {
            constraints,
            geometry,
        } = self;
        SliverFrame::new(
            constraints.axis_direction,
            constraints.growth_direction,
            geometry.paint_extent,
        )
        .paint_position(at.main_axis, at.cross_axis)
    }
}

/// Whether `child` leaves a box of `size` on any side by more than [`PRECISION_ERROR_TOLERANCE`]:
/// a child aligned to the far edge ends at `(size - extent) + extent`, which can round past it.
fn leaves(size: Size, child: Rect) -> bool {
    child.left() < -PRECISION_ERROR_TOLERANCE
        || child.top() < -PRECISION_ERROR_TOLERANCE
        || child.right() - size.width > PRECISION_ERROR_TOLERANCE
        || child.bottom() - size.height > PRECISION_ERROR_TOLERANCE
}

/// Where the child of a node lies by its last layout, and whether that can be relied on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChildPlace {
    pub(super) rect: Option<Rect>,
    /// The area the child was aligned in, where the body said so.
    pub(super) area: Option<Rect>,
    pub(super) is_sound: bool,
}

impl ChildPlace {
    /// Of a node no layout has reached.
    pub(super) const UNKNOWN: Self = Self {
        rect: None,
        area: None,
        is_sound: false,
    };

    /// The child's origin: that of the node where nothing is kept, since such a child lies there.
    pub(super) fn origin(&self) -> Offset {
        self.rect.map_or(Offset::ZERO, |rect| {
            let Point { x, y, .. } = rect.origin();
            Offset::new(x, y)
        })
    }
}

/// What a node keeps of its last layout for its hooks: nothing, where a box placed the child, or
/// what a sliver was given and gave.
pub trait ChildRecord: fmt::Debug + 'static {
    /// Of a node no layout has reached.
    const EMPTY: Self;

    /// Where the child of a box lies.
    fn place(&self) -> ChildPlace {
        ChildPlace::UNKNOWN
    }

    /// The last layout of a sliver.
    fn laid(&self) -> Option<&SliverLaid> {
        None
    }

    /// Whether the node waits for the record before it shows anything.
    fn is_awaited(&self) -> bool {
        false
    }

    /// Writes down that a layout began: what it leaves is not known until it ends.
    fn begin(&mut self) {}

    /// Writes down where the layout of a box of `size` placed the child, or the bounds of them all.
    fn commit(&mut self, _place: ChildPlace, _size: Size) {}

    /// Writes down the layout of a sliver.
    fn commit_sliver(&mut self, _laid: SliverLaid) {}
}

impl ChildRecord for () {
    const EMPTY: Self = ();
}

impl ChildRecord for ChildPlace {
    const EMPTY: Self = Self::UNKNOWN;

    fn place(&self) -> ChildPlace {
        *self
    }

    fn begin(&mut self) {
        self.is_sound = false;
    }

    fn commit(&mut self, place: ChildPlace, _: Size) {
        *self = place;
    }
}

/// Whether a box holds each child it shows, by a layout that can be relied on. The bounds of the
/// children are not kept: a box that cuts what leaves it asks nothing else, and there is one for
/// each stack of a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holds(bool);

impl ChildRecord for Holds {
    const EMPTY: Self = Self(false);

    fn place(&self) -> ChildPlace {
        ChildPlace {
            is_sound: self.0,
            ..ChildPlace::UNKNOWN
        }
    }

    fn begin(&mut self) {
        self.0 = false;
    }

    fn commit(&mut self, place: ChildPlace, size: Size) {
        self.0 = place.is_sound && !place.rect.is_some_and(|children| leaves(size, children));
    }
}

impl ChildRecord for Option<SliverLaid> {
    const EMPTY: Self = None;

    fn laid(&self) -> Option<&SliverLaid> {
        self.as_ref()
    }

    fn is_awaited(&self) -> bool {
        self.is_none()
    }

    fn begin(&mut self) {
        *self = None;
    }

    fn commit_sliver(&mut self, laid: SliverLaid) {
        *self = Some(laid);
    }
}

/// How the child of a box is seen in it, by [`Hooks::present`](super::Hooks::present).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Presented {
    matrix: Matrix4,
    hits_follow: bool,
}

impl Presented {
    /// The child seen through `matrix`, which maps the coordinates the layout placed it in to
    /// those of the box, and hit where it is seen.
    #[must_use]
    pub const fn through(matrix: Matrix4) -> Self {
        Self {
            matrix,
            hits_follow: true,
        }
    }

    /// The child seen `offset` away from where the layout placed it, and hit where it is seen.
    #[must_use]
    pub fn moved_by(offset: Offset) -> Self {
        Self::through(Matrix4::translation(offset.dx, offset.dy, 0.0))
    }

    /// Whether the child is hit where it is seen, or where the layout placed it.
    #[must_use]
    pub const fn hits_follow(mut self, follow: bool) -> Self {
        self.hits_follow = follow;
        self
    }

    pub(super) const fn matrix(&self) -> &Matrix4 {
        &self.matrix
    }

    pub(super) const fn is_hit_where_seen(&self) -> bool {
        self.hits_follow
    }

    /// Whether nothing of the child can be seen: its plane is drawn as a line or a point, or
    /// nowhere.
    pub(super) fn is_collapsed(&self) -> bool {
        PaintTransform::at_rest(self.matrix).is_collapsed()
    }

    /// The move the matrix is, which needs no layer of its own.
    pub(super) fn as_move(&self) -> Option<Offset> {
        self.matrix
            .as_translation()
            .map(|(dx, dy)| Offset::new(dx, dy))
    }
}
