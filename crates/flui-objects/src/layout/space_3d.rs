//! [`RenderSpace3d`]: boxes that stand in one 3D space (ADR-0591).

mod order;

use std::cell::OnceCell;

use flui_foundation::geometry::{Matrix4, Offset, Point, Size};
use flui_foundation::{Variable, inspect};
use flui_layer::{ClipPathLayer, CrossingLayer, PlanePart};
use flui_painting::paint::{Clip, Path, PathFillType};
use flui_rendering::{
    RenderResult, RenderUpdateImpact,
    constraints::BoxConstraints,
    context::{
        BoxDryBaselineContext, BoxDryLayoutContext, BoxHitTestContext, BoxIntrinsicsContext,
        BoxLayoutContext, PaintContext,
    },
    parent_data::BoxParentData,
    traits::{PaintTransform, RenderBox, TextBaseline, TransformMotion},
};

use order::{Keep, Part, Plane, PlaneClip, from_the_farthest};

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
/// from the farthest (ADR-0591).
///
/// The origin of the space is the middle of the box; `x` points right, `y` down and `z` towards the
/// viewer. Each child is laid out in the loosened constraints of the box, which takes the size of the
/// largest. A pose does not change the layout.
///
/// The nearest plane is hit first. Which of two is nearer is asked where their boxes share the screen,
/// so a wide one behind a narrow one is drawn before it, whichever has the nearer middle. Of two that
/// cross, one is drawn in two parts, before the other and after it, and a hit takes the one that shows.
/// What a child draws past its box is not asked about, and a cut goes through it. The line of its text is
/// that of the highest child, before any pose.
#[derive(Debug)]
pub struct RenderSpace3d {
    placements: Vec<Placement3d>,
    perspective: Option<f64>,
    pose: Matrix4,
    motion: TransformMotion,
    size: Size,
    /// By child, as the last layout left them.
    children: Vec<Size>,
    /// The alphabetic line and the ideographic one.
    lines: [Option<f64>; 2],
    /// The children that show, or parts of them, from the farthest. Emptied by what it is worked out
    /// from.
    drawn: OnceCell<Vec<Part>>,
}

impl RenderSpace3d {
    /// A space with a place for each child, seen from without end far away.
    #[must_use]
    pub const fn new(placements: Vec<Placement3d>) -> Self {
        Self {
            placements,
            perspective: None,
            pose: Matrix4::IDENTITY,
            motion: TransformMotion::AtRest,
            size: Size::ZERO,
            children: Vec::new(),
            lines: [None; 2],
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
    pub const fn with_motion(mut self, motion: TransformMotion) -> Self {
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

    /// From the plane of `child`, its middle at the origin, to the screen about the middle of the box.
    fn seen(&self, child: usize) -> Matrix4 {
        let camera = self
            .perspective
            .map_or(Matrix4::IDENTITY, Matrix4::camera_at);
        camera * self.pose * self.placement(child).pose
    }

    /// From the box, as it would lie flat, to where `child` is seen.
    fn matrix(&self, child: usize) -> Matrix4 {
        let (x, y) = (self.size.width / 2.0, self.size.height / 2.0);
        Matrix4::translation(x, y, 0.0) * self.seen(child) * Matrix4::translation(-x, -y, 0.0)
    }

    /// Where `child` lies in the box before its pose.
    fn offset(&self, child: usize) -> Offset {
        let own = self.children.get(child).copied().unwrap_or(Size::ZERO);
        middle(self.size, own)
    }

    fn drawn(&self) -> &[Part] {
        self.drawn.get_or_init(|| {
            let (children, planes): (Vec<_>, Vec<_>) = self
                .children
                .iter()
                .enumerate()
                .filter_map(|(child, size)| {
                    let plane = Plane::new(&self.seen(child), *size)?;
                    let is_mirrored = self.placement(child).back == BackFace::Mirrored;
                    let shows = plane.shows_front() || is_mirrored;
                    shows.then_some((child, plane))
                })
                .unzip();
            let mut order = from_the_farthest(&planes);
            for part in &mut order {
                part.plane = children[part.plane];
            }
            order
        })
    }

    fn clip(&self, clip: &PlaneClip) -> ClipPathLayer {
        let middle = (self.size.width / 2.0, self.size.height / 2.0);
        let mut path = Path::new();
        let mut add = |corners: Vec<(f64, f64)>| {
            let corners = corners.into_iter();
            let mut corners = corners.map(|(x, y)| Point::new(x + middle.0, y + middle.1));
            if let Some(first) = corners.next() {
                path.move_to(first);
                corners.for_each(|corner| {
                    path.line_to(corner);
                });
                path.close();
            }
        };
        clip.shapes().for_each(&mut add);
        if clip.keep() == Keep::Outside {
            PlaneClip::whole().shapes().for_each(&mut add);
            path.set_fill_type(PathFillType::EvenOdd);
        }
        let edge = if clip.keep() == Keep::SmoothlyInside {
            Clip::AntiAlias
        } else {
            Clip::HardEdge
        };
        ClipPathLayer::new(path, edge)
    }

    /// The parts of each plane that shows, those of the farthest first.
    fn crossing(&self) -> Vec<(usize, Vec<PlanePart>)> {
        let mut planes: Vec<(usize, Vec<PlanePart>)> = Vec::new();
        for (place, part) in (0..).zip(self.drawn()) {
            let clips = part.cuts.iter().map(|cut| self.clip(cut)).collect();
            let clipped = PlanePart::new(place, clips);
            match planes.iter_mut().find(|(plane, _)| *plane == part.plane) {
                Some((_, parts)) => parts.push(clipped),
                None => planes.push((part.plane, vec![clipped])),
            }
        }
        planes
    }

    fn paint_plane(&self, ctx: &mut PaintContext<'_, Variable>, plane: usize) {
        let transform = PaintTransform::new(self.matrix(plane), self.motion);
        ctx.with_transform(transform, |ctx| ctx.paint_child(plane));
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

const LINES: [TextBaseline; 2] = [TextBaseline::Alphabetic, TextBaseline::Ideographic];

/// Where a box of size `own` lies in the middle of one of size `whole`.
fn middle(whole: Size, own: Size) -> Offset {
    Offset::new(
        (whole.width - own.width) / 2.0,
        (whole.height - own.height) / 2.0,
    )
}

/// The higher of `line` and the line `own` of a child at `offset`.
fn higher(line: Option<f64>, own: Option<f64>, offset: Offset) -> Option<f64> {
    let own = own.map(|own| own + offset.dy).filter(|own| own.is_finite());
    match (line, own) {
        (Some(line), Some(own)) => Some(line.min(own)),
        (line, own) => line.or(own),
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
        out.field("under_way", &(self.motion != TransformMotion::AtRest));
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
        self.lines = [None; 2];
        for index in 0..self.children.len() {
            let offset = self.offset(index);
            ctx.position_child(index, offset);
            for (line, kind) in self.lines.iter_mut().zip(LINES) {
                let own = ctx.child_distance_to_actual_baseline(index, kind)?;
                *line = higher(*line, own, offset);
            }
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

    fn compute_distance_to_actual_baseline(
        &self,
        baseline: TextBaseline,
    ) -> RenderResult<Option<f64>> {
        let mut lines = LINES.into_iter().zip(self.lines);
        Ok(lines.find_map(|(kind, line)| line.filter(|_| kind == baseline)))
    }

    fn compute_dry_baseline(
        &self,
        constraints: BoxConstraints,
        baseline: TextBaseline,
        ctx: &mut BoxDryBaselineContext<'_>,
    ) -> RenderResult<Option<f64>> {
        let mut children = Vec::with_capacity(ctx.child_count());
        let size = Self::largest(constraints, ctx.child_count(), |index, constraints| {
            let size = ctx.child_dry_layout(index, constraints)?;
            children.push(size);
            Ok(size)
        })?;
        let mut line = None;
        for (index, own) in children.into_iter().enumerate() {
            let below = ctx.child_dry_baseline(index, constraints.loosen(), baseline)?;
            line = higher(line, below, middle(size, own));
        }
        Ok(line)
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
        self.drawn().iter().any(|part| part.plane == child_slot)
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        let drawn = self.drawn();
        if drawn.iter().all(|part| part.cuts.is_empty()) {
            for part in drawn {
                self.paint_plane(ctx, part.plane);
            }
            return;
        }
        ctx.with_crossing(CrossingLayer::space(), |ctx| {
            for (plane, parts) in self.crossing() {
                let layer = CrossingLayer::plane(parts);
                ctx.with_crossing(layer, |ctx| self.paint_plane(ctx, plane));
            }
        });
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
        let (x, y) = (self.size.width / 2.0, self.size.height / 2.0);
        for part in self.drawn().iter().rev() {
            if !part.holds(position.dx - x, position.dy - y) {
                continue;
            }
            let child = part.plane;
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
