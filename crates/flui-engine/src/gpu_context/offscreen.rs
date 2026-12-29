//! An offscreen slot: a texture the executor or a headless capture reads
//! back. Its frames run the frame protocol a window slot's frames run
//! ([`FrameProtocol::run`]), and each draws the whole target
//! ([`FramePlan::Direct`]): the texture is read back whole, and no frame
//! draws over the image the one before it left.

use std::sync::Arc;

use crate::{
    device::{clear::ClearColor, domain::DeviceDomain, encoder::FrameEncoder},
    error::{Error, Result},
    executor::PresentOutcome,
    frame::{
        damage::FramePlan,
        outcome::RedrawOwed,
        protocol::{
            FontSource, FrameMeasure, FrameOutput, FrameProtocol, FrameSteps, FrameTarget,
            RasterCounters,
        },
    },
    painter::FramePainter,
};

/// An offscreen slot: its texture and what its frames owe.
pub(crate) struct OffscreenSlot {
    /// `None` after a device rebuild that could not make it at the slot's
    /// size: the slot renders nothing until a resize makes one.
    pub(crate) texture: Option<wgpu::Texture>,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) size: (u32, u32),
    pub(crate) shown: bool,
    /// The damage the slot owes, which says whether its next frame may
    /// replay kept recordings, and what its last frame's pass did. The
    /// protocol never allocates a retained target: every plan is direct.
    frame: FrameProtocol,
    /// Stamp of the last frame drawn into this offscreen texture (ADR-0472 §2);
    /// cleared on resize or device rebuild.
    pub(crate) last_frame: Option<flui_foundation::FrameStamp>,
}

impl OffscreenSlot {
    /// A shown slot drawing into `texture`, of `format` and `size`.
    pub(crate) fn new(
        texture: Option<wgpu::Texture>,
        format: wgpu::TextureFormat,
        size: (u32, u32),
    ) -> Self {
        Self {
            texture,
            format,
            size,
            shown: true,
            frame: FrameProtocol::new(),
            last_frame: None,
        }
    }

    /// The offscreen texture and the stamp of the frame that last drew it
    /// (ADR-0472 §2).
    pub(crate) fn snapshot_source(
        &self,
    ) -> Option<(
        &wgpu::Texture,
        wgpu::TextureFormat,
        (u32, u32),
        flui_foundation::FrameStamp,
    )> {
        let texture = self.texture.as_ref()?;
        let frame = self.last_frame?;
        Some((texture, self.format, self.size, frame))
    }

    /// The slot's target.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] while the device has no target of
    /// the slot's size (a rebuilt device with a smaller limit).
    pub(crate) fn target(&self) -> Result<&wgpu::Texture> {
        self.texture.as_ref().ok_or(Error::InvalidTargetSize {
            width: self.size.0,
            height: self.size.1,
        })
    }

    /// The format and size the painter draws the slot's next frame in.
    ///
    /// # Errors
    /// As [`Self::target`].
    pub(crate) fn target_format(&self) -> Result<(wgpu::TextureFormat, (u32, u32))> {
        self.target()?;
        Ok((self.format, self.size))
    }

    /// Marks bounds owed by newly registered external textures on this
    /// slot's damage tracker (ADR-0463 §3).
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

    /// What the image the slot drew last lacks that its next frame may draw.
    pub(crate) const fn owes_redraw(&self) -> Option<RedrawOwed> {
        self.frame.owes_redraw()
    }

    /// Marks a full repaint owed after a late browser WebGPU error-scope
    /// answer reports a fault for an already settled frame (ADR-0460 §1, §3).
    pub(crate) fn reset_after_late_fault(&mut self) {
        self.frame.reset_after_late_fault(None);
    }

    /// Sets the post-composition debug overlays for this offscreen slot
    /// (ADR-0459 §4).
    pub(crate) fn set_debug_overlays(&mut self, overlays: flui_foundation::DebugOverlays) {
        self.frame.set_debug_overlays(overlays);
    }

    /// The post-composition debug overlays enabled on this offscreen slot.
    pub(crate) const fn debug_overlays(&self) -> flui_foundation::DebugOverlays {
        self.frame.debug_overlays()
    }

    /// Draws `scene` over its background into the whole target with
    /// `painter`, which is sized to the slot, owing at least `damage`:
    /// `Full(DamageOff)` keeps this frame, and any frame up to one that
    /// commits, from replaying kept recordings. `measure` times the frame on
    /// the GPU under its epoch when it lends a ring, and its steps on its
    /// clock: an offscreen frame plans nothing, blits nothing and presents
    /// nothing, so those steps stay not run (ADR-0459 §2).
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`] while the slot has no target; the
    /// frame's content and submission errors; [`Error::Gpu`] when the device
    /// refused the frame's work (ADR-0460 §1).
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
        // The painter every slot shares may serve a scene lent to a window
        // with the fonts it carries.
        self.frame
            .select_font_source(painter, FontSource::Ordinary, false);
        let texture = self.texture.as_ref().ok_or(Error::InvalidTargetSize {
            width: self.size.0,
            height: self.size.1,
        })?;
        let view = texture.create_view(&wgpu::TextureViewDescriptor {
            mip_level_count: Some(1),
            ..Default::default()
        });
        let mut steps = OffscreenFrame {
            painter,
            offscreen,
            output: crate::surface::color::OutputEncoding::for_offscreen_format(self.format),
            scene,
            // The texture keeps alpha: a transparent background reads as
            // alpha 0 (ADR-0469 §2).
            clear: ClearColor::offscreen(scene.background()),
        };
        let (_, owed) = self.frame.run(
            FramePlan::Direct,
            domain,
            FrameTarget {
                output: Some(FrameOutput {
                    view: &view,
                    texture,
                }),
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

/// The side of [`FrameProtocol::run`] of a slot no window shows, an offscreen one's or a standing
/// image's ([`StandingSlot`](super::standing::StandingSlot)): the clear and the content, drawn
/// straight into the image.
pub(super) struct OffscreenFrame<'a> {
    pub(super) painter: &'a mut FramePainter,
    pub(super) offscreen: &'a mut crate::blit::SurfaceBlitter,
    pub(super) output: crate::surface::color::OutputEncoding,
    pub(super) scene: &'a flui_layer::Scene,
    /// What the frame clears its target to.
    pub(super) clear: ClearColor,
}

impl FrameSteps for OffscreenFrame<'_> {
    fn content(
        &mut self,
        _view: &wgpu::TextureView,
        texture: &wgpu::Texture,
        _retained: bool,
        partial: Option<&flui_layer::Region>,
        reads: crate::record::cache::CachePolicy,
        encoder: &mut FrameEncoder,
    ) -> Result<RasterCounters> {
        // The image has the holes: who shows it over the views, or reads it, sees where they are.
        (self.painter).show_native_views_of(self.scene, self.clear, |_| true);
        let recorded = crate::frame::protocol::record_frame_content(
            self.painter,
            self.scene,
            partial,
            reads,
            self.clear,
        )?;
        // A frame of the whole target clears it whole; the passes of a partial one cleared inside
        // their own rects. The texture is checked against the attachment contract first: an
        // external one comes from the application.
        self.painter.render_to_texture_with_load(
            texture,
            match partial {
                None => wgpu::LoadOp::Clear(self.clear.wgpu()),
                Some(_) => wgpu::LoadOp::Load,
            },
            encoder,
        )?;
        Ok(recorded)
    }

    /// The frame is drawn into the image it is shown by.
    fn blit(
        &mut self,
        _retained: &wgpu::Texture,
        _surface: &wgpu::Texture,
        _view: &wgpu::TextureView,
        _encoder: &mut FrameEncoder,
    ) -> Result<Arc<crate::device::domain::PreparedPermit>> {
        Err(Error::InvalidRenderTarget {
            reason: "a frame no window shows is drawn into the image it is shown by",
        })
    }

    fn submit(
        &mut self,
        encoder: FrameEncoder,
        permits: crate::device::domain::SubmissionPermits,
    ) -> Result<()> {
        self.painter
            .submit_frame_encoder(encoder, permits)
            .map(drop)
    }

    fn committed(&mut self) {
        self.painter.commit_frame();
    }

    fn unwound(&mut self) {
        self.painter.drop_recordings();
    }

    fn finish(&mut self) {
        self.painter.finish_frame();
    }

    /// The painter's ledger. An offscreen slot's direct plan keeps no retained image, so
    /// nothing is charged here: the slot's texture is held by the ledger as
    /// an offscreen target when the draw begins.
    fn ledger(&mut self) -> &mut crate::resources::memory::MemoryLedger {
        self.painter.memory_mut()
    }

    fn inspect_overlays(&mut self) -> Result<()> {
        crate::frame::protocol::inspect_scene_overlay_marks(self.painter, self.scene)
    }

    fn overlay(
        &mut self,
        overlays: flui_foundation::DebugOverlays,
        recorded_tint_phase: u8,
        damage: crate::blit::overlay::OverlayDamage<'_>,
        (output, size): (FrameOutput<'_>, (u32, u32)),
        encoder: &mut FrameEncoder,
    ) -> crate::blit::overlay::OverlayEncoded {
        crate::blit::overlay::encode_frame_overlays(
            (self.painter, self.offscreen, self.output),
            (overlays, recorded_tint_phase),
            damage,
            (output.view, output.texture.format(), size),
            encoder,
        )
    }

    fn painter(&mut self) -> &mut FramePainter {
        self.painter
    }
}
