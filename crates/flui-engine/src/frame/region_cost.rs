//! How a partial frame redraws a region of several rects: one pass per rect,
//! or one pass under the region's bounding box (ADR-0304 §9).
//!
//! A pass costs what it records or replays of every chunk it reaches and the
//! pixels it clears and fills. One pass per rect redraws only the rects, but
//! draws a chunk that meets several of them once in each; the bounding box
//! draws every chunk it reaches once, the gap between the rects included. The
//! planner prices a pass as
//!
//! `Σ (commands + CHUNK_COST) + PIXEL_COST · area + PASS_COST`
//!
//! over the chunks its rect reaches, and takes the cheaper of the rects' passes
//! together and the box's one ([`shape`]). One walk prices every rect, culled by
//! all of them at once. The box replays at least the chunks the rects reach, so
//! when those and its pixels already cost as much as the rects, it is not
//! walked; otherwise its walk stops at the chunk that brings it to their cost.
//! A walk still tests each child boundary, and each chunk under an effect of
//! its own, once.
//!
//! An effect costs only through the chunks under it: what a pass pays
//! for each effect it reaches (a backdrop snapshot, a save-layer's
//! offscreen, an opacity group) is not weighed, so a region over many
//! effects is planned as if they were free.
//!
//! Flutter's raster cache redraws one bounding rect of its damage, and
//! Chromium's compositor collapses damage to a few rects or their union. The
//! three weights were fitted to the CPU and GPU time of the `region_cost`
//! bench on a discrete and an integrated desktop GPU under Direct3D 12; a
//! tiling mobile GPU is owed a run (the
//! `partial-frames-redrawn-by-their-damage-region` row of
//! `crates/flui-native/platform-parity.toml`).

use std::ops::ControlFlow;

use flui_foundation::geometry::Rect;
use flui_layer::{Chunk, DamageRect, Region, SceneVersion};
use smallvec::SmallVec;

use crate::layers::walk::walk_culled_chunks;

/// What a pass pays for each chunk it replays beyond the chunk's own
/// commands, in commands.
const CHUNK_COST: f64 = 40.0;

/// What a pixel a pass clears and fills costs, in commands.
const PIXEL_COST: f64 = 0.015;

/// What a pass costs beyond its chunks and pixels (its clear, scissor and
/// walk), in commands.
const PASS_COST: f64 = 2000.0;

/// How a partial frame redraws a region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RegionShape {
    /// One pass per rect.
    Rects,
    /// One pass under the region's bounding box.
    Bounds,
}

/// The shape `region` of `version` is predicted to redraw cheaper in; the
/// rects on a tie, which write fewer pixels.
pub(crate) fn shape(version: &SceneVersion, region: &Region) -> RegionShape {
    if region.rects().len() <= 1 {
        return RegionShape::Rects;
    }
    let RectsCost { rects, least_box } = rects_cost(version, region);
    if least_box < rects && pass_cost(version, region.bounds(), rects) < rects {
        RegionShape::Bounds
    } else {
        RegionShape::Rects
    }
}

/// What one walk under a region's rects prices, in commands.
struct RectsCost {
    /// A pass per rect.
    rects: f64,
    /// The least one pass under the bounding box costs: its pixels and each
    /// chunk some rect reaches, once.
    least_box: f64,
}

fn rects_cost(version: &SceneVersion, region: &Region) -> RectsCost {
    let rects: SmallVec<[Rect<f64>; Region::MAX]> =
        region.rects().iter().map(|rect| rect.to_rect()).collect();
    let mut cost = RectsCost {
        rects: PASS_COST * rects.len() as f64 + PIXEL_COST * region.area() as f64,
        least_box: PASS_COST + PIXEL_COST * region.bounds().area() as f64,
    };
    walk_culled_chunks(version, version.region_cull(region), |at, chunk, cull| {
        let replay = replay_cost(chunk);
        cost.rects += replay * cull.rects_met_by_chunk(at, &rects) as f64;
        cost.least_box += replay;
        ControlFlow::Continue(())
    });
    cost
}

/// What one pass over `rect` of `version` is predicted to cost, in commands,
/// or some cost of at least `limit` once it reaches that.
fn pass_cost(version: &SceneVersion, rect: DamageRect, limit: f64) -> f64 {
    let mut cost = PASS_COST + PIXEL_COST * rect.area() as f64;
    if cost < limit {
        walk_culled_chunks(
            version,
            version.subtree_cull(rect.to_rect()),
            |_, chunk, _| {
                cost += replay_cost(chunk);
                if cost < limit {
                    ControlFlow::Continue(())
                } else {
                    ControlFlow::Break(())
                }
            },
        );
    }
    cost
}

/// What replaying `chunk` once costs, in commands.
fn replay_cost(chunk: &Chunk) -> f64 {
    chunk.commands().len() as f64 + CHUNK_COST
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use flui_foundation::RenderId;
    use flui_foundation::geometry::Rect;
    use flui_layer::{
        BoundaryContent, Chunk, DamageRect, DamageRegion, Region, Scene, SceneOp, SceneOwner,
        SurfaceKey,
    };
    use flui_painting::styling::Color;
    use flui_painting::{Canvas, paint::Paint};

    use crate::frame::protocol::FrameProtocol;

    /// A version whose root draws `root` (one chunk of that many 4×4
    /// rects, spread over the surface) and then a chunk per cell of a
    /// `cells` × `cells` grid, each a filled cell and its border.
    fn version(side: u32, root: usize, cells: u32) -> flui_layer::SceneVersion {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root_node = writer.current().root();
        let mut content = BoundaryContent::builder();
        let chunk = |canvas: Canvas, index: usize, writer: &mut flui_layer::SceneWriter<'_>| {
            let version = writer.next_content_version().expect("a content version");
            Arc::new(Chunk::new(
                RenderId::new(index + 2),
                0,
                version,
                canvas.finish(),
            ))
        };
        if root > 0 {
            let mut canvas = Canvas::new();
            let step = f64::from(side) / (root as f64).sqrt();
            let across = (f64::from(side) / step) as usize;
            for index in 0..root {
                let (x, y) = (
                    (index % across) as f64 * step,
                    (index / across) as f64 * step,
                );
                canvas.draw_rect(Rect::from_xywh(x, y, 4.0, 4.0), &Paint::fill(Color::BLUE));
            }
            content.chunk(chunk(canvas, 0, &mut writer));
        }
        let cell = f64::from(side) / f64::from(cells.max(1));
        for index in 0..(cells * cells) as usize {
            let (x, y) = (
                f64::from(index as u32 % cells) * cell,
                f64::from(index as u32 / cells) * cell,
            );
            let mut canvas = Canvas::new();
            canvas.draw_rect(Rect::from_xywh(x, y, cell, cell), &Paint::fill(Color::RED));
            canvas.draw_rect(
                Rect::from_xywh(x + 1.0, y + 1.0, cell - 2.0, cell - 2.0),
                &Paint::fill(Color::GREEN),
            );
            content.chunk(chunk(canvas, index + 1, &mut writer));
        }
        writer.push(SceneOp::Publish {
            node: root_node,
            content: Arc::new(content.finish()),
        });
        owner
            .apply(SurfaceKey {
                size: (side, side),
                generation: flui_foundation::SurfaceGeneration::ZERO,
            })
            .expect("the scene applies");
        owner.current().clone()
    }

    fn square(x: u32, y: u32, side: u32) -> DamageRect {
        DamageRect::try_enclosing(
            Rect::from_xywh(f64::from(x), f64::from(y), f64::from(side), f64::from(side)),
            (4096, 4096),
        )
        .expect("finite")
        .expect("on the surface")
    }

    /// The rects a frame owing `rects` over `version` redraws, as the frame
    /// protocol plans them.
    fn planned(version: &flui_layer::SceneVersion, size: u32, rects: &[DamageRect]) -> usize {
        let mut region = Region::new(rects[0]);
        for &rect in &rects[1..] {
            region.insert(rect);
        }
        let mut frame = FrameProtocol::new();
        frame.settle_owed();
        frame.apply_damage(DamageRegion::Region(region));
        frame.include_backdrop_dependencies(
            &Scene::from_version(version.clone()),
            (size, size),
            flui_layer::TrackTime::REST,
        );
        frame.owed_region().expect("a partial frame").rects().len()
    }

    /// Each row fails with the plan fixed to the other shape. A replayed chunk
    /// decides the rows over one large chunk, which the box replays once; a
    /// pass, the rows of neighbouring rects; the box's pixels and what lies
    /// between the rects, the distant ones; and what a chunk costs beyond its
    /// commands, the row of tiny chunks.
    #[test]
    fn a_region_is_redrawn_the_way_predicted_cheaper() {
        let spread = |side: u32| -> Vec<DamageRect> {
            let cell = side / 40;
            (0..8)
                .map(|i| {
                    let top = if i < 4 { cell } else { side - 3 * cell };
                    square(cell + side / 4 * (i % 4), top, cell)
                })
                .collect()
        };
        let far = vec![square(30, 30, 30), square(1140, 1140, 30)];
        // (case, version, surface side, rects, passes the frame redraws in)
        let cases = [
            (
                "eight spread rects over one large chunk",
                version(1200, 20_000, 0),
                1200,
                spread(1200),
                1,
            ),
            (
                "eight spread rects over a grid of small chunks",
                version(2160, 0, 60),
                2160,
                spread(2160),
                8,
            ),
            (
                "two far rects over a grid of small chunks",
                version(1200, 0, 60),
                1200,
                far.clone(),
                2,
            ),
            (
                "two far rects over one small chunk",
                version(1200, 2_000, 0),
                1200,
                far,
                2,
            ),
            (
                "two near rects over a grid of small chunks",
                version(1200, 0, 60),
                1200,
                vec![square(30, 30, 30), square(90, 30, 30)],
                1,
            ),
            (
                "two rects with many tiny chunks between them",
                version(1200, 0, 120),
                1200,
                vec![square(21, 21, 8), square(201, 201, 8)],
                2,
            ),
        ];
        for (case, version, side, rects, passes) in cases {
            assert_eq!(planned(&version, side, &rects), passes, "{case}");
        }
    }

    /// Two far rects are priced from the nine cells each reaches: a walk of
    /// everything between them would count the grid's 3 600 cells.
    #[test]
    fn rects_are_priced_without_what_lies_between_them() {
        let version = version(1200, 0, 60);
        let mut region = Region::new(square(30, 30, 30));
        region.insert(square(1140, 1140, 30));
        let cost = super::rects_cost(&version, &region);
        let cells = 18.0 * (2.0 + super::CHUNK_COST);
        let rects = 2.0 * super::PASS_COST + super::PIXEL_COST * region.area() as f64 + cells;
        let least = super::PASS_COST + super::PIXEL_COST * region.bounds().area() as f64 + cells;
        assert!(
            (cost.rects - rects).abs() < 1e-6,
            "{} for {rects}",
            cost.rects
        );
        assert!(
            (cost.least_box - least).abs() < 1e-6,
            "{} for {least}",
            cost.least_box
        );
    }

    /// The walk under a box that costs as much as the rects stops there: its
    /// cost is past the limit by one chunk's replay at most, not by the 3 600
    /// chunks under the box.
    #[test]
    fn a_pass_is_priced_no_further_than_its_limit() {
        let version = version(1200, 0, 60);
        let whole = square(0, 0, 1200);
        let limit = 30_000.0;
        let stopped = super::pass_cost(&version, whole, limit);
        let one_chunk = 2.0 + super::CHUNK_COST;
        assert!(
            (limit..limit + one_chunk).contains(&stopped),
            "stopped at {stopped}"
        );
        assert!(
            super::pass_cost(&version, whole, f64::INFINITY) > 150_000.0,
            "the whole grid costs far more"
        );
    }
}
