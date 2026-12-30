//! What lies under the quads a run mixes itself ([`DrawRun::ReadingImage`]), copied before the pass
//! that draws them opens: no pass reads its own attachment.
//!
//! The runs of a segment take turns with one texture. The quads of a run do not meet, nor those of the runs that
//! share a copy ([`RecordedRun::shares_copy`]), so one copy
//! serves them all, however many layers, filters and shadows they show (ADR-0429 §4).

use std::ops::Range;

use super::{DrawRun, DrawSegment};
use crate::{
    device::{RenderTarget, domain::PreparedCost},
    error::{Error, Result},
    pixel_space::{RootRect, TexelRect},
    record::{
        command_ir::{ExternalImage, RecordedRun},
        ink::PixelBox,
    },
    replay::{GpuReplay, ReplayContext},
    resources::texture_pool::PooledTexture,
};

/// Whether what is under `run` is copied before it is drawn.
pub(super) const fn takes_a_copy(run: &RecordedRun) -> bool {
    matches!(run.kind, DrawRun::ReadingImage(_)) && !run.shares_copy
}

/// The quads that read the copy taken for the first of `runs`.
pub(super) fn quads_of_one_copy(runs: &[RecordedRun]) -> Range<usize> {
    let first = runs[0].kind.range();
    let sharing = runs[1..].iter().take_while(|run| run.shares_copy);
    sharing.fold(first, |quads, run| {
        let next = run.kind.range();
        debug_assert_eq!(
            quads.end, next.start,
            "BUG: quads that share a copy lie next to each other"
        );
        quads.start..next.end
    })
}

/// The quads of each copy `segment` takes.
fn quads_by_copy(segment: &DrawSegment) -> impl Iterator<Item = Range<usize>> {
    let runs = &segment.runs;
    (0..runs.len())
        .filter(|&at| takes_a_copy(&runs[at]))
        .map(|at| quads_of_one_copy(&runs[at..]))
}

impl GpuReplay {
    /// A texture for what is under the quads of any copy `segment` takes, as wide and as high
    /// as the largest of them asks; `None` where it takes none.
    pub(super) fn make_room_beneath(
        &self,
        segment: &DrawSegment,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<Option<PooledTexture>> {
        let (mut width, mut height) = (0, 0);
        for quads in quads_by_copy(segment) {
            let around = self.box_around(&segment.external_images[quads], ctx.viewport_size);
            if let Some(texels) = self.texels_of(around, ctx.viewport_size) {
                (width, height) = (width.max(texels.width()), height.max(texels.height()));
            }
        }
        if width == 0 {
            return Ok(None);
        }
        self.admit_filter_composite((width, height), ctx.resources)?;
        ctx.resources.reserve_prepared(PreparedCost::objects(1))?;
        let pool = ctx.resources.layer_texture_pool_mut();
        Ok(Some(pool.acquire(width, height, ctx.surface_format)))
    }

    /// Tells the instances of the quads that read what is under them, which the batch holds by now, where
    /// [`Self::copy_beneath`] puts it.
    pub(super) fn point_into_copies(&mut self, segment: &DrawSegment, size: (u32, u32)) {
        for quads in quads_by_copy(segment) {
            let around = self.box_around(&segment.external_images[quads.clone()], size);
            for instance in &mut self.texture_batch.instances[quads] {
                *instance = instance.with_copy_from([around.left, around.top]);
            }
        }
    }

    /// Copies what `target` holds under `quads`, those of one copy, into `copy`, from its first texel on.
    pub(super) fn copy_beneath(
        &self,
        quads: &[ExternalImage],
        copy: &PooledTexture,
        target: RenderTarget<'_>,
        ctx: &mut ReplayContext<'_>,
    ) -> Result<()> {
        let destination = (target.texture).ok_or(Error::CompositeBackdropUnavailable)?;
        let size = ctx.viewport_size;
        // While a window is resized its texture may be smaller than what is drawn into it.
        let held = (
            size.0.min(destination.width()),
            size.1.min(destination.height()),
        );
        let around = self.box_around(quads, size);
        let Some(whole) = self.texels_of(around, held) else {
            return Ok(());
        };
        let mut take = |texels: TexelRect| {
            let into = texels.addressed_from(whole);
            let place = |texture, part: TexelRect| wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: part.x(),
                    y: part.y(),
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            };
            ctx.encoder.copy_texture_to_texture(
                place(destination, texels),
                place(copy.texture(), into),
                wgpu::Extent3d {
                    width: texels.width(),
                    height: texels.height(),
                    depth_or_array_layers: 1,
                },
            );
        };
        // A copy waits for the one before it, so one takes the pixels between the quads along while
        // there are no more of them than of the quads' own.
        let read: f64 = quads.iter().map(|quad| quad.pixels().area()).sum();
        if 2.0 * read >= around.area() {
            take(whole);
        } else {
            let parts = quads.iter().map(ExternalImage::pixels);
            parts
                .filter_map(|part| self.texels_of(part, held))
                .for_each(take);
        }
        Ok(())
    }

    /// The root pixels around `quads` in an attachment of `size`: the first of them is in the first texel
    /// of a copy.
    fn box_around(&self, quads: &[ExternalImage], size: (u32, u32)) -> PixelBox {
        let quads = quads.iter().map(ExternalImage::pixels);
        let (x, y) = (self.attachment_origin.x, self.attachment_origin.y);
        let held = PixelBox::of_size(size).offset(x as f32, y as f32);
        quads.fold(PixelBox::EMPTY, PixelBox::union).cut_to(held)
    }

    /// The texels of an attachment of `size` that hold the whole root pixels of `part`; `None` for none.
    fn texels_of(&self, part: PixelBox, size: (u32, u32)) -> Option<TexelRect> {
        let part = part.rect()?;
        let part = RootRect::new(
            part.left() as i64,
            part.top() as i64,
            part.width() as u32,
            part.height() as u32,
        );
        part.in_attachment(self.attachment_origin, size)
    }
}
