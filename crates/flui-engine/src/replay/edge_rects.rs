//! Which pixels of a pass its tessellated edges reach, and whether the pass
//! draws at four samples over those pixels alone or over its whole target
//! (ADR-0482).
//!
//! A bounded pass draws every run once at one sample over the target, then
//! again at four samples over each rect that holds an edge, seeded with what
//! the target held before the pass. A rect's pixels are then what a
//! four-sample pass over the whole target gives them, and every other pixel
//! holds no tessellated edge.

use std::ops::Range;

use flui_layer::DamageRect;
use smallvec::SmallVec;

use crate::{
    pixel_space::{AttachmentOrigin, RootRect},
    record::{
        command_ir::{DrawRun, DrawSegment, ScissorRect, spans_within},
        path_cache::PathCache,
    },
    replay::sample_pass::partial_attachment_size,
};

/// What a pass with tessellated edges draws at four samples (ADR-0482).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EdgeShape {
    /// The rects that hold its edges, or its whole target where that costs
    /// less.
    Cheaper,
    /// Its whole target.
    Whole,
    /// The rects that hold its edges, whatever they cost: what a bench and a
    /// readback of the rects' pixels pin.
    #[cfg(any(test, feature = "testing"))]
    Rects,
}

impl EdgeShape {
    /// The whole target on an adapter that keeps a transient attachment in
    /// tile memory: its four samples cost no bandwidth there, and a second
    /// pass costs a load and a store of the target.
    pub(crate) fn on(adapter: &wgpu::AdapterInfo) -> Self {
        if adapter.transient_saves_memory == Some(true) {
            Self::Whole
        } else {
            Self::Cheaper
        }
    }

    /// The pixels the rects of a pass over `whole` may cost.
    fn limit(self, whole: DamageRect) -> u64 {
        match self {
            Self::Cheaper => whole.area(),
            Self::Whole => 0,
            #[cfg(any(test, feature = "testing"))]
            Self::Rects => u64::MAX,
        }
    }
}

/// What a four-sample pass over a rect costs, in pixels of a pass over a whole
/// target: that pass is priced by the bandwidth its samples take, so the rects
/// are too. Fitted by `benches/edge_rects.rs` (ADR-0482).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RectCost {
    /// Opening the pass, encoding its runs again and copying it back.
    pass: u64,
    /// A texel of its attachment.
    texel: u64,
}

impl RectCost {
    /// On a GPU with memory of its own, whose bandwidth makes a pixel cheap
    /// beside a pass: a rect pays on a target well past 1920x1080.
    const DEDICATED_MEMORY: Self = Self {
        pass: 3_000_000,
        texel: 4,
    };

    /// On a GPU that shares the system's memory, and on a software one.
    const SHARED_MEMORY: Self = Self {
        pass: 100_000,
        texel: 2,
    };

    pub(crate) fn on(adapter: &wgpu::AdapterInfo) -> Self {
        match adapter.device_type {
            wgpu::DeviceType::DiscreteGpu => Self::DEDICATED_MEMORY,
            wgpu::DeviceType::IntegratedGpu
            | wgpu::DeviceType::Cpu
            | wgpu::DeviceType::VirtualGpu
            | wgpu::DeviceType::Other => Self::SHARED_MEMORY,
        }
    }

    /// What a pass over `rect` of a target of `size` costs.
    fn of(self, rect: DamageRect, size: (u32, u32)) -> u64 {
        let (width, height) = partial_attachment_size(rect, size);
        let texels = u64::from(width).saturating_mul(u64::from(height));
        self.pass.saturating_add(self.texel.saturating_mul(texels))
    }
}

/// How a target's passes choose where they draw at four samples.
#[derive(Clone, Copy, Debug)]
pub(crate) struct EdgePolicy {
    pub(crate) shape: EdgeShape,
    pub(crate) cost: RectCost,
}

impl EdgePolicy {
    pub(crate) fn on(adapter: &wgpu::AdapterInfo) -> Self {
        Self {
            shape: EdgeShape::on(adapter),
            cost: RectCost::on(adapter),
        }
    }
}

/// The box of some geometry, in root device pixels; it may lie outside the
/// target.
#[derive(Clone, Copy, Debug)]
struct Bounds {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl Bounds {
    fn of(points: impl IntoIterator<Item = [f32; 2]>) -> Self {
        points.into_iter().fold(
            Self {
                left: f32::INFINITY,
                top: f32::INFINITY,
                right: f32::NEG_INFINITY,
                bottom: f32::NEG_INFINITY,
            },
            |b, [x, y]| Self {
                left: b.left.min(x),
                top: b.top.min(y),
                right: b.right.max(x),
                bottom: b.bottom.max(y),
            },
        )
    }
}

/// The rects of a target's texels that hold a pass's tessellated edges, and
/// the pixels they may cost before a whole-target pass is the cheaper one.
pub(crate) struct EdgeRects {
    rects: SmallVec<[DamageRect; EdgeRects::MAX]>,
    /// The rect the last edge fell in, tried first: a path's triangles
    /// neighbour each other.
    last: usize,
    whole: DamageRect,
    origin: AttachmentOrigin,
    limit: u64,
    cost: RectCost,
}

impl EdgeRects {
    /// The most rects one pass is bounded to.
    pub(crate) const MAX: usize = 4;

    /// The rects a pass over `segment.runs[runs]` bounds its four samples to,
    /// in the texels of a target whose texel (0, 0) is root pixel `origin` and
    /// inside `whole`, the texels the pass may write; `None` when a pass over
    /// `whole` is the cheaper one, or when the pixels an edge reaches are not
    /// known here.
    pub(crate) fn plan(
        policy: EdgePolicy,
        segment: &DrawSegment,
        runs: Range<usize>,
        path_cache: Option<&PathCache>,
        whole: DamageRect,
        origin: AttachmentOrigin,
    ) -> Option<Self> {
        let mut plan = Self {
            rects: SmallVec::new(),
            last: 0,
            whole,
            origin,
            limit: policy.shape.limit(whole),
            cost: policy.cost,
        };
        for run in &segment.runs[runs] {
            plan.add_run(segment, &run.kind, path_cache)?;
        }
        plan.merge_neighbours();
        Some(plan)
    }

    pub(crate) fn rects(&self) -> &[DamageRect] {
        &self.rects
    }

    fn add_run(
        &mut self,
        segment: &DrawSegment,
        run: &DrawRun,
        path_cache: Option<&PathCache>,
    ) -> Option<()> {
        match run {
            DrawRun::Tess(range) => {
                for batch in &segment.tess_batches[range.clone()] {
                    let start = batch.index_start as usize;
                    let indices = &segment.indices[start..start + batch.index_count as usize];
                    let Some(scissor) = self.cut(batch.scissor) else {
                        continue;
                    };
                    for triangle in indices.as_chunks::<3>().0 {
                        let corners =
                            triangle.map(|index| segment.vertices[index as usize].position);
                        self.add(Bounds::of(corners), scissor)?;
                    }
                }
                Some(())
            }
            DrawRun::ResidentMesh(range) => {
                for batch in &segment.resident_mesh_batches[range.clone()] {
                    let Some(scissor) = self.cut(batch.scissor) else {
                        continue;
                    };
                    let [left, top, right, bottom] = path_cache?
                        .resident_mesh(batch.slot, batch.generation)?
                        .bounds;
                    let start = batch.instance_start as usize;
                    for draw in &segment.resident_mesh_instances
                        [start..start + batch.instance_count as usize]
                    {
                        let [m00, m01, m10, m11, tx, ty] = draw.affine;
                        let corners = [[left, top], [right, top], [left, bottom], [right, bottom]]
                            .map(|[x, y]| [m00 * x + m10 * y + tx, m01 * x + m11 * y + ty]);
                        self.add(Bounds::of(corners), scissor)?;
                    }
                }
                Some(())
            }
            DrawRun::LinearGradient(range) => {
                for (piece, run) in spans_within(&segment.linear_gradient_runs, range.clone()) {
                    if run.mesh.is_some() {
                        for inst in &segment.linear_gradient_batch.instances[piece] {
                            self.add_quad(
                                inst.bounds,
                                inst.transform,
                                inst.transform_translate,
                                run.scissor,
                            )?;
                        }
                    }
                }
                Some(())
            }
            DrawRun::RadialGradient(range) => {
                for (piece, run) in spans_within(&segment.radial_gradient_runs, range.clone()) {
                    if run.mesh.is_some() {
                        for inst in &segment.radial_gradient_batch.instances[piece] {
                            self.add_quad(
                                inst.bounds,
                                inst.transform,
                                inst.transform_translate,
                                run.scissor,
                            )?;
                        }
                    }
                }
                Some(())
            }
            DrawRun::SweepGradient(range) => {
                for (piece, run) in spans_within(&segment.sweep_gradient_runs, range.clone()) {
                    if run.mesh.is_some() {
                        for inst in &segment.sweep_gradient_batch.instances[piece] {
                            self.add_quad(
                                inst.bounds,
                                inst.transform,
                                inst.transform_translate,
                                run.scissor,
                            )?;
                        }
                    }
                }
                Some(())
            }
            DrawRun::Rect(_)
            | DrawRun::EllipticalRect(_)
            | DrawRun::Circle(_)
            | DrawRun::Arc(_)
            | DrawRun::Shadow(_)
            | DrawRun::Glyph(_)
            | DrawRun::CachedImage(_)
            | DrawRun::ExternalImage(_) => Some(()),
        }
    }

    /// Adds the quad a gradient mesh lies in.
    fn add_quad(
        &mut self,
        [left, top, width, height]: [f32; 4],
        [m11, m12, m21, m22]: [f32; 4],
        [tx, ty, _, _]: [f32; 4],
        scissor: ScissorRect,
    ) -> Option<()> {
        let Some(scissor) = self.cut(scissor) else {
            return Some(());
        };
        let (right, bottom) = (left + width, top + height);
        let corners = [[left, top], [right, top], [left, bottom], [right, bottom]]
            .map(|[x, y]| [m11 * x + m21 * y + tx, m12 * x + m22 * y + ty]);
        self.add(Bounds::of(corners), scissor)
    }

    /// The texels of `whole` a draw under `scissor` can write.
    fn cut(&self, scissor: ScissorRect) -> Option<DamageRect> {
        let Some(scissor) = scissor else {
            return Some(self.whole);
        };
        let shifted = RootRect::new(
            scissor.x.saturating_sub(self.origin.x),
            scissor.y.saturating_sub(self.origin.y),
            scissor.width,
            scissor.height,
        );
        clip(self.whole, shifted.bounds())
    }

    /// Adds the pixels an edge's triangles reach inside `scissor`: `None`
    /// once the rects cost more than a pass over `whole`.
    ///
    /// The bounds are not widened: a sample lies at least 1/8 px inside its
    /// pixel, further than the rasterizer's snapping moves a vertex.
    fn add(&mut self, bounds: Bounds, scissor: DamageRect) -> Option<()> {
        let (ox, oy) = (self.origin.x as f64, self.origin.y as f64);
        let left = f64::from(bounds.left) - ox;
        let top = f64::from(bounds.top) - oy;
        let right = f64::from(bounds.right) - ox;
        let bottom = f64::from(bounds.bottom) - oy;
        if !(left.is_finite() && top.is_finite() && right.is_finite() && bottom.is_finite()) {
            return None;
        }
        let Some(rect) = clip(
            scissor,
            flui_foundation::geometry::Rect::from_ltrb(left, top, right, bottom),
        ) else {
            return Some(());
        };
        if let Some(last) = self.rects.get(self.last)
            && last.union(rect) == *last
        {
            return Some(());
        }
        // The rect that grows least, by its own area: the attachment's rounding
        // hides which of two far rects a small triangle is nearer to.
        let nearest = self
            .rects
            .iter()
            .enumerate()
            .min_by_key(|(_, held)| held.union(rect).area() - held.area())
            .map(|(at, held)| (at, self.cost_of(held.union(rect)) - self.cost_of(*held)));
        match nearest {
            Some((at, growth)) if self.rects.len() == Self::MAX || growth <= self.cost_of(rect) => {
                self.rects[at] = self.rects[at].union(rect);
                self.last = at;
            }
            _ => {
                self.last = self.rects.len();
                self.rects.push(rect);
            }
        }
        let cost: u64 = self.rects.iter().map(|rect| self.cost_of(*rect)).sum();
        (cost < self.limit).then_some(())
    }

    fn cost_of(&self, rect: DamageRect) -> u64 {
        self.cost
            .of(rect, (self.whole.right(), self.whole.bottom()))
    }

    /// Joins each two rects one pass covers for no more than two.
    fn merge_neighbours(&mut self) {
        let mut at = 0;
        while at < self.rects.len() {
            let held = self.rects[at];
            let joined = (at + 1..self.rects.len()).find(|&other| {
                let other = self.rects[other];
                self.cost_of(held.union(other)) <= self.cost_of(held) + self.cost_of(other)
            });
            if let Some(other) = joined {
                self.rects[at] = held.union(self.rects.swap_remove(other));
                at = 0;
            } else {
                at += 1;
            }
        }
    }
}

/// The whole pixels of `within` that `rect` touches.
fn clip(within: DamageRect, rect: flui_foundation::geometry::Rect<f64>) -> Option<DamageRect> {
    let cut = flui_foundation::geometry::Rect::from_ltrb(
        rect.left().max(f64::from(within.left())),
        rect.top().max(f64::from(within.top())),
        rect.right().min(f64::from(within.right())),
        rect.bottom().min(f64::from(within.bottom())),
    );
    DamageRect::try_enclosing(cut, (within.right(), within.bottom())).ok()?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn planner(policy: EdgePolicy, size: (u32, u32)) -> EdgeRects {
        EdgeRects {
            rects: SmallVec::new(),
            last: 0,
            whole: texels(0.0, 0.0, f64::from(size.0), f64::from(size.1), size),
            origin: AttachmentOrigin::new(0, 0),
            limit: policy
                .shape
                .limit(texels(0.0, 0.0, f64::from(size.0), f64::from(size.1), size)),
            cost: policy.cost,
        }
    }

    fn texels(left: f64, top: f64, width: f64, height: f64, size: (u32, u32)) -> DamageRect {
        DamageRect::try_enclosing(
            flui_foundation::geometry::Rect::from_xywh(left, top, width, height),
            size,
        )
        .expect("a finite rect")
        .expect("a rect in the target")
    }

    fn on(device_type: wgpu::DeviceType) -> EdgePolicy {
        EdgePolicy::on(&wgpu::AdapterInfo::new(device_type, wgpu::Backend::Vulkan))
    }

    /// The rects of icons of `side` px at `places` in a window of `size`.
    fn rects_of(
        policy: EdgePolicy,
        size: (u32, u32),
        side: f32,
        places: &[(f32, f32)],
    ) -> Option<usize> {
        let mut plan = planner(policy, size);
        let whole = plan.whole;
        for &(left, top) in places {
            // An icon arrives as its triangles do, a small one first.
            for side in [side / 4.0, side] {
                let bounds = Bounds {
                    left,
                    top,
                    right: left + side,
                    bottom: top + side,
                };
                plan.add(bounds, whole)?;
            }
        }
        plan.merge_neighbours();
        Some(plan.rects().len())
    }

    /// The shapes `benches/edge_rects.rs` measured as the faster ones, on an
    /// integrated and on a discrete GPU.
    #[test]
    fn a_pass_takes_the_shape_measured_faster() {
        use wgpu::DeviceType::{DiscreteGpu, IntegratedGpu};
        const HD: (u32, u32) = (1280, 720);
        const FULL_HD: (u32, u32) = (1920, 1080);
        const UHD: (u32, u32) = (3840, 2160);
        let one = [(24.0, 24.0)];
        for (device, size, side, expected) in [
            (IntegratedGpu, HD, 16.0, Some(1)),
            (IntegratedGpu, HD, 256.0, Some(1)),
            (IntegratedGpu, FULL_HD, 600.0, Some(1)),
            (IntegratedGpu, UHD, 600.0, Some(1)),
            (DiscreteGpu, HD, 16.0, None),
            (DiscreteGpu, FULL_HD, 16.0, None),
            (DiscreteGpu, UHD, 16.0, Some(1)),
            (DiscreteGpu, UHD, 600.0, Some(1)),
        ] {
            assert_eq!(
                rects_of(on(device), size, side, &one),
                expected,
                "{device:?}, {size:?}, {side} px"
            );
        }
        let corners = [
            (24.0, 24.0),
            (3790.0, 24.0),
            (24.0, 2110.0),
            (3790.0, 2110.0),
        ];
        assert_eq!(rects_of(on(IntegratedGpu), UHD, 24.0, &corners), Some(4));
        // Two strips cost what the whole target does there.
        assert_eq!(rects_of(on(DiscreteGpu), UHD, 24.0, &corners), Some(2));
        let spread: Vec<_> = (0..25_u8)
            .map(|at| {
                (
                    f32::from(at % 5) * 942.0 + 24.0,
                    f32::from(at / 5) * 522.0 + 24.0,
                )
            })
            .collect();
        assert_eq!(rects_of(on(IntegratedGpu), UHD, 24.0, &spread), Some(4));
        assert_eq!(rects_of(on(DiscreteGpu), UHD, 24.0, &spread), None);
    }

    /// An adapter whose transient attachments stay in tile memory keeps one
    /// pass over the whole target.
    #[test]
    fn a_tile_memory_adapter_keeps_the_whole_target() {
        let mut adapter =
            wgpu::AdapterInfo::new(wgpu::DeviceType::IntegratedGpu, wgpu::Backend::Metal);
        assert_eq!(EdgeShape::on(&adapter), EdgeShape::Cheaper);
        adapter.transient_saves_memory = Some(false);
        assert_eq!(EdgeShape::on(&adapter), EdgeShape::Cheaper);
        adapter.transient_saves_memory = Some(true);
        assert_eq!(EdgeShape::on(&adapter), EdgeShape::Whole);
    }

    /// A vertex that is not a number bounds nothing, so the pass draws whole.
    #[test]
    fn a_non_finite_edge_bounds_no_rect() {
        let mut plan = planner(on(wgpu::DeviceType::IntegratedGpu), (1920, 1080));
        let whole = plan.whole;
        let bounds = Bounds {
            left: 0.0,
            top: 0.0,
            right: f32::INFINITY,
            bottom: 8.0,
        };
        assert_eq!(plan.add(bounds, whole), None);
    }
}
