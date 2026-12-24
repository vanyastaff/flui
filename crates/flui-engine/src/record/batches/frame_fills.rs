//! How the fills of a frame are drawn: as the tiles they were recorded as, or
//! from triangles at four samples, decided for all of them at once when the
//! frame is recorded (ADR-0515).
//!
//! The two routes cost differently. Tiles cost what their pixels add up: the
//! pieces of contour their tiles list. A four-sample pass costs its area, once,
//! and next to nothing for one more fill in it. So a frame of icons is cheaper
//! as tiles, one with thousands of letters drawn as paths is cheaper from
//! triangles, and a frame that draws some of its fills each way pays for both.
//! No fill can tell by itself which frame it is in.

use super::{DrawBatcher, for_each_segment};
use crate::record::command_ir::DrawItem;

/// The pixels of the target for each piece the tiles of a frame may list.
///
/// On an Intel UHD 770 a listed piece takes 10 to 15 ns, whatever its shape and
/// its scale, and a four-sample pass over 1920 by 1080 pixels with its resolve
/// takes 1.35 ms in Direct3D 12 and 1.0 ms in Vulkan: as long as 108 and 87
/// thousand pieces, a piece for each 19 and 24 pixels.
const PIXELS_A_PIECE: f64 = 20.0;

/// The pieces the tiles of any frame may list. They take 0.05 ms on the same
/// GPU, less than there is to win on a target too small to be let as many.
const PIECES_AT_LEAST: f64 = 4096.0;

/// How a frame draws the fills recorded as tiles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum FillRoute {
    /// As tiles, at one sample.
    #[default]
    Tiles,
    /// From triangles, at four samples.
    Triangles,
}

impl DrawBatcher {
    /// Leaves the fills of `items` as tiles or has them drawn from triangles,
    /// and answers which: as `follow` says, or by which costs less for a whole
    /// frame of `size` pixels.
    ///
    /// Runs once the frame is recorded and before its runs are joined, so that
    /// a fill drawn from triangles joins the other meshes. The recordings kept
    /// for later frames were taken before and hold the tiles, so each frame
    /// decides anew.
    pub(crate) fn settle_fills(
        &mut self,
        items: &mut [DrawItem],
        size: (u32, u32),
        follow: Option<FillRoute>,
    ) -> FillRoute {
        let route = follow.unwrap_or_else(|| self.cheaper_route(items, size));
        if route == FillRoute::Triangles {
            let Self {
                path_cache,
                tessellator,
                ..
            } = self;
            for_each_segment(items, &mut |segment| {
                segment.draw_tiles_as_meshes(|batch, unit_pixels| {
                    path_cache.mesh_of_tiles(batch.slot, batch.generation, unit_pixels, tessellator)
                });
            });
        }
        route
    }

    /// Triangles when the tiles of `items` list more pieces than a four-sample
    /// pass over a target of `size` pixels costs.
    fn cheaper_route(&self, items: &mut [DrawItem], size: (u32, u32)) -> FillRoute {
        let most = (f64::from(size.0) * f64::from(size.1) / PIXELS_A_PIECE).max(PIECES_AT_LEAST);
        let mut listed = 0.0;
        for_each_segment(items, &mut |segment| {
            for batch in segment.tile_batches() {
                if let Some(pieces) = self.path_cache.tile_pieces(batch.slot, batch.generation) {
                    listed += f64::from(pieces) * segment.copies_in_sight(batch);
                }
            }
        });
        if listed > most {
            FillRoute::Triangles
        } else {
            FillRoute::Tiles
        }
    }
}
