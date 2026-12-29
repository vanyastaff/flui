//! [`RenderSpace3d`]: boxes that stand in one 3D space (ADR-0586).

mod order;

use std::cell::OnceCell;

use flui_foundation::geometry::{Matrix4, Offset, Size};
use flui_foundation::{Variable, inspect};
use flui_rendering::{
    RenderResult, RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{
        BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext, BoxLayoutContext,
        PaintContext,
    },
    parent_data::BoxParentData,
    traits::{Motion, PaintTransform, RenderBox},
};

use order::{Eye, Quad, from_the_farthest};

/// What the back of a plane in a [`RenderSpace3d`] shows once it is turned towards the viewer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum BackFace {
    /// What is on the front, mirrored, as on a pane of glass.
    #[default]
    Mirrored,
    /// Nothing: the plane is not drawn, not hit and not spoken of, as one of the two sides of a card.
    Hidden,
}

/// Where one child of a [`RenderSpace3d`] stands.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub struct Placement3d {
    /// From the child's own plane, its middle at the origin, into the space.
    pub pose: Matrix4,
    /// What its back shows.
    pub back: BackFace,
}

impl Placement3d {
    /// Stands a child by `pose`.
    #[must_use]
    pub const fn new(pose: Matrix4, back: BackFace) -> Self {
        Self { pose, back }
    }
}

/// Stands its children in one 3D space, each a plane with a [`Placement3d`] of its own, and draws them
/// from the farthest (ADR-0586).
///
/// The origin of the space is the middle of the box; `x` points right, `y` down and `z` towards the
/// viewer. Each child is laid out in the loosened constraints of the box, which takes the size of the
/// largest. A pose does not change the layout.
///
/// The nearest plane is hit first. What a plane is nearer than is read off the planes themselves, so a
/// wide one behind a narrow one is drawn before it, whichever has the nearer middle. Two that cross are
/// drawn whole, the one with the nearer middle last.
#[derive(Debug)]
pub struct RenderSpace3d {
    placements: Vec<Placement3d>,
    perspective: Option<f64>,
    pose: Matrix4,
    motion: Motion,
    size: Size,
    /// By child, as the last layout left them.
    children: Vec<Size>,
    /// The children that show, from the farthest. Emptied by what it is worked out from.
    drawn: OnceCell<Vec<usize>>,
}

impl RenderSpace3d {
    /// A space with a place for each child, seen from without end far away.
    #[must_use]
    pub const fn new(placements: Vec<Placement3d>) -> Self {
        Self {
            placements,
            perspective: None,
            pose: Matrix4::IDENTITY,
            motion: Motion::AtRest,
            size: Size::ZERO,
            children: Vec::new(),
            drawn: OnceCell::new(),
        }
    }

    /// Looks at the space from `distance` in front of its origin. One that is not finite and positive
    /// is no camera.
    #[must_use]
    pub fn with_perspective(mut self, distance: Option<f64>) -> Self {
        self.perspective = distance.filter(|distance| distance.is_finite() && *distance > 0.0);
        self
    }

    /// Moves the whole space by `pose` before it is looked at.
    #[must_use]
    pub const fn with_pose(mut self, pose: Matrix4) -> Self {
        self.pose = pose;
        self
    }

    /// States whether a run or a gesture is changing a pose or the camera (ADR-0425 §2).
    #[must_use]
    pub const fn with_motion(mut self, motion: Motion) -> Self {
        self.motion = motion;
        self
    }

    /// Takes the places, the camera, the pose and the motion of `next`, a space that was never laid out.
    pub fn set_space(&mut self, next: Self) -> RenderUpdateImpact {
        let is_moved = self.placements != next.placements
            || self.perspective != next.perspective
            || self.pose != next.pose;
        let is_restated = self.motion != next.motion;
        self.placements = next.placements;
        self.perspective = next.perspective;
        self.pose = next.pose;
        self.motion = next.motion;
        if is_moved {
            self.drawn.take();
            RenderUpdateImpact::PAINT | RenderUpdateImpact::SEMANTICS
        } else if is_restated {
            RenderUpdateImpact::PAINT
        } else {
            RenderUpdateImpact::NONE
        }
    }

    fn placement(&self, child: usize) -> Placement3d {
        let unplaced = Placement3d::new(Matrix4::IDENTITY, BackFace::Mirrored);
        self.placements.get(child).copied().unwrap_or(unplaced)
    }

    /// From the box, as it would lie flat, to where `child` is seen.
    fn matrix(&self, child: usize) -> Matrix4 {
        let (x, y) = (self.size.width / 2.0, self.size.height / 2.0);
        let camera = self
            .perspective
            .map_or(Matrix4::IDENTITY, Matrix4::camera_at);
        let seen = camera * self.pose * self.placement(child).pose;
        Matrix4::translation(x, y, 0.0) * seen * Matrix4::translation(-x, -y, 0.0)
    }

    /// Where `child` lies in the box before its pose.
    fn offset(&self, child: usize) -> Offset {
        let own = self.children.get(child).copied().unwrap_or(Size::ZERO);
        Offset::new(
            (self.size.width - own.width) / 2.0,
            (self.size.height - own.height) / 2.0,
        )
    }

    fn drawn(&self) -> &[usize] {
        self.drawn.get_or_init(|| {
            let eye = self.perspective.map_or(Eye::Far, Eye::At);
            let (children, quads): (Vec<_>, Vec<_>) = self
                .children
                .iter()
                .enumerate()
                .filter_map(|(child, size)| {
                    let Placement3d { pose, back } = self.placement(child);
                    let quad = Quad::new(&(self.pose * pose), *size, eye)?;
                    let shows = quad.shows_front() || back == BackFace::Mirrored;
                    shows.then_some((child, quad))
                })
                .unzip();
            let order = from_the_farthest(&quads);
            order.into_iter().map(|index| children[index]).collect()
        })
    }

    fn largest(
        constraints: BoxConstraints,
        count: usize,
        mut child: impl FnMut(usize, BoxConstraints) -> RenderResult<Size>,
    ) -> RenderResult<Size> {
        let mut largest = Size::ZERO;
        for index in 0..count {
            let size = child(index, constraints.loosen())?;
            largest = Size::new(
                largest.width.max(size.width),
                largest.height.max(size.height),
            );
        }
        Ok(constraints.constrain(largest))
    }

    fn most(
        ctx: &mut BoxIntrinsicsContext<'_>,
        child: impl Fn(&mut BoxIntrinsicsContext<'_>, usize) -> RenderResult<f64>,
    ) -> RenderResult<f64> {
        (0..ctx.child_count()).try_fold(0.0, |most, index| Ok(f64::max(most, child(ctx, index)?)))
    }
}

impl inspect::Inspect for RenderSpace3d {
    fn kind(&self) -> &'static str {
        "RenderSpace3d"
    }

    fn inspect(&self, out: &mut inspect::Fields<'_>) {
        let poses: Vec<_> = self.placements.iter().map(|place| place.pose).collect();
        let is_hidden = |place: &Placement3d| place.back == BackFace::Hidden;
        let hidden_backs: Vec<_> = self.placements.iter().map(is_hidden).collect();
        out.field("poses", &poses);
        out.field("hidden_backs", &hidden_backs);
        out.field("perspective", &self.perspective);
        out.field("pose", &self.pose);
        out.field("under_way", &(self.motion != Motion::AtRest));
    }
}

impl RenderBox for RenderSpace3d {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        self.drawn.take();
        self.children.clear();
        let children = &mut self.children;
        let constraints = *ctx.constraints();
        self.size = Self::largest(constraints, ctx.child_count(), |index, constraints| {
            let size = ctx.layout_child(index, constraints)?;
            children.push(size);
            Ok(size)
        })?;
        for index in 0..self.children.len() {
            ctx.position_child(index, self.offset(index));
        }
        Ok(self.size)
    }

    fn compute_dry_layout(
        &self,
        constraints: BoxConstraints,
        ctx: &mut BoxDryLayoutContext<'_>,
    ) -> RenderResult<Size> {
        Self::largest(constraints, ctx.child_count(), |index, constraints| {
            ctx.child_dry_layout(index, constraints)
        })
    }

    fn compute_min_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Self::most(ctx, |ctx, child| {
            ctx.child_min_intrinsic_width(child, height)
        })
    }

    fn compute_max_intrinsic_width(
        &self,
        height: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Self::most(ctx, |ctx, child| {
            ctx.child_max_intrinsic_width(child, height)
        })
    }

    fn compute_min_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Self::most(ctx, |ctx, child| {
            ctx.child_min_intrinsic_height(child, width)
        })
    }

    fn compute_max_intrinsic_height(
        &self,
        width: f64,
        ctx: &mut BoxIntrinsicsContext<'_>,
    ) -> RenderResult<f64> {
        Self::most(ctx, |ctx, child| {
            ctx.child_max_intrinsic_height(child, width)
        })
    }

    fn visits_child_for_semantics(&self, child_slot: usize, _size: Size) -> bool {
        self.drawn().contains(&child_slot)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        for &child in self.drawn() {
            let transform = PaintTransform::new(self.matrix(child), self.motion);
            ctx.with_transform(transform, |ctx| ctx.paint_child(child));
        }
    }

    fn apply_paint_transform(
        &self,
        child: usize,
        child_offset: Offset,
        _size: Size,
        transform: &mut Matrix4,
    ) {
        *transform *= self.matrix(child).flattened()
            * Matrix4::translation(child_offset.dx, child_offset.dy, 0.0);
    }

    fn hit_test(&self, ctx: &mut BoxHitTestContext<'_, Variable, BoxParentData>) -> bool {
        let position = *ctx.position();
        for &child in self.drawn().iter().rev() {
            let matrix = self.matrix(child);
            let on_plane = matrix
                .flattened()
                .try_inverse()
                .and_then(|inverse| inverse.unproject_to_plane(position.dx, position.dy));
            let Some((x, y)) = on_plane else { continue };
            let offset = self.offset(child);
            let whole = matrix.flattened() * Matrix4::translation(offset.dx, offset.dy, 0.0);
            let is_hit = ctx.with_transform(whole, |ctx| {
                ctx.hit_test_child(child, Offset::new(x - offset.dx, y - offset.dy))
            });
            if is_hit {
                return true;
            }
        }
        false
    }
}
