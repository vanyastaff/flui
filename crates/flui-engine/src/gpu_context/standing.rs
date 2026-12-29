//! A standing slot: an image the engine keeps from frame to frame and lends
//! to an application that shows it itself (ADR-0554 §5). It is drawn by a
//! window's retained plan, so a small change redraws its damage alone and a
//! frame of nothing new draws nothing; the retained image is itself the one
//! lent, with no copy of it made for the showing.

use std::sync::Arc;

use crate::{
    device::{clear::ClearColor, domain::DeviceDomain},
    error::Result,
    executor::PresentOutcome,
    frame::{
        damage::FramePlan,
        outcome::RedrawOwed,
        protocol::{FontSource, FrameMeasure, FrameProtocol, FrameTarget, RasterCounters},
    },
    gpu_context::offscreen::OffscreenFrame,
    painter::FramePainter,
    resources::memory::MemoryLedger,
};

/// Who looks at a standing image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StandingUse {
    /// The application, which lays it over what it draws itself: clear where the scene draws
    /// nothing, whatever its background.
    Lent,
    /// A test, as the image of a window: over the scene's background, and its fills always drawn
    /// as tiles. The route a window's fills take is chosen as a frame is drawn whole and followed
    /// by the partial ones after it (ADR-0515 §2), so an image kept and one drawn whole might have
    /// other edges with nothing stale between them. A path drawn from triangles all the same
    /// (one that shares its edges, or that the tiles refuse) keeps the mesh of its first scale over
    /// a sixteenth of an octave, and its edges may part by that.
    #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
    TestWindow,
}

/// A standing slot: what its image is, the image and what its frames owe.
pub(crate) struct StandingSlot {
    format: wgpu::TextureFormat,
    size: (u32, u32),
    used_as: StandingUse,
    pub(crate) shown: bool,
    frame: FrameProtocol,
}

impl StandingSlot {
    /// A shown slot of `size` in `format` for `used_as`, whose image its first frame makes.
    pub(crate) fn new(format: wgpu::TextureFormat, size: (u32, u32), used_as: StandingUse) -> Self {
        Self {
            format,
            size,
            used_as,
            shown: true,
            frame: match used_as {
                StandingUse::Lent => FrameProtocol::shown_itself(),
                #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
                StandingUse::TestWindow => FrameProtocol::shown_itself()
                    .with_fills(crate::record::batches::FillRoute::Tiles),
            },
        }
    }

    /// The image to show: the one the last frame that committed was drawn
    /// into, of the size it was drawn at. `None` before the first.
    pub(crate) fn image(&self) -> Option<&wgpu::TextureView> {
        self.frame.shown_image()
    }

    /// The format and size the slot's next frame is drawn in.
    pub(crate) const fn target_format(&self) -> (wgpu::TextureFormat, (u32, u32)) {
        (self.format, self.size)
    }

    /// Has the next frame drawn at `size`, whole. The image stays until then.
    pub(crate) fn resize(&mut self, size: (u32, u32)) {
        if self.size != size {
            self.size = size;
            self.frame.surface_changed();
        }
    }

    /// Lets the image go with the device it is on: the next frame is drawn
    /// whole into one of the next device.
    pub(crate) fn leave_device(&mut self) {
        self.frame.release_target();
        self.frame.forget_memory();
        self.frame.surface_changed();
    }

    /// The image's size and bytes per pixel, for its share of the memory
    /// budget; `None` while the slot is hidden.
    pub(crate) fn budget_share(&self) -> Option<(u32, u32, u32)> {
        let (width, height) = self.size;
        self.shown.then(|| {
            (
                width,
                height,
                self.format.block_copy_size(None).unwrap_or(4),
            )
        })
    }

    /// Hands the charges of the images that went to `ledger`.
    pub(crate) fn settle_memory(&mut self, ledger: &mut MemoryLedger) {
        self.frame.settle_memory(ledger);
    }

    /// Drops the image and hands its charge to `ledger`: a slot being
    /// detached.
    pub(crate) fn release_images(&mut self, ledger: &mut MemoryLedger) {
        self.frame.release_target();
        self.frame.settle_memory(ledger);
    }

    /// Marks bounds owed by newly registered external textures on the slot's
    /// damage tracker (ADR-0463 §3).
    pub(crate) fn mark_owed_pixel_rects(
        &mut self,
        rects: &[flui_foundation::geometry::Rect<i32>],
        surface: (u32, u32),
    ) {
        self.frame.mark_owed_pixel_rects(rects, surface);
    }

    /// What the pass of the slot's last frame did; `None` when it committed
    /// none.
    pub(crate) fn counters(&self) -> Option<RasterCounters> {
        self.frame.counters()
    }

    /// What the image lacks that the next frame may draw.
    pub(crate) const fn owes_redraw(&self) -> Option<RedrawOwed> {
        self.frame.owes_redraw()
    }

    /// Owes a whole frame, in another image, after a browser reported a fault
    /// of a frame already settled (ADR-0460 §1, §3).
    pub(crate) fn reset_after_late_fault(&mut self, ledger: Option<&mut MemoryLedger>) {
        self.frame.reset_after_late_fault(ledger);
    }

    /// Draws what `scene` changed of the image since the last frame, owing at
    /// least `damage`, with `painter`, which is sized to the slot. Where the scene
    /// draws nothing, the image is what the slot's [`StandingUse`] says.
    ///
    /// # Errors
    /// The frame's content and submission errors; [`Error::Gpu`] when the
    /// device refused the frame's work (ADR-0460 §1). The image is still
    /// lent, and the next frame draws it whole.
    ///
    /// [`Error::Gpu`]: crate::error::Error::Gpu
    pub(crate) fn render(
        &mut self,
        domain: &Arc<DeviceDomain>,
        (painter, offscreen): (&mut FramePainter, &mut crate::blit::SurfaceBlitter),
        scene: &flui_layer::Scene,
        damage: flui_layer::DamageRegion,
        measure: FrameMeasure<'_>,
    ) -> Result<PresentOutcome> {
        self.frame.begin_frame();
        self.frame.apply_damage(damage);
        self.frame
            .select_font_source(painter, FontSource::Ordinary, false);
        let at = painter.track_time();
        self.frame.complete_damage(scene, self.size, at);
        // Drawn into the retained image always: there is no other.
        let plan = self.frame.plan(true);
        if plan == FramePlan::Skip {
            return Ok(PresentOutcome::NoDamage);
        }
        let mut steps = OffscreenFrame {
            painter,
            offscreen,
            output: crate::surface::color::OutputEncoding::for_offscreen_format(self.format),
            scene,
            clear: match self.used_as {
                StandingUse::Lent => ClearColor::NOTHING,
                #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
                StandingUse::TestWindow => ClearColor::offscreen(scene.background()),
            },
        };
        let (_, owed) = self.frame.run(
            plan,
            domain,
            FrameTarget {
                output: None,
                size: self.size,
                format: self.format,
            },
            &mut steps,
            measure,
        )?;
        owed.paid();
        Ok(PresentOutcome::Presented)
    }
}
