//! A window slot's frame: planned against what the window shows, drawn into the
//! image its surface lends and presented.

use std::sync::Arc;

use flui_foundation::{FrameStamp, RasterStep, panic::FirstPanic};
use flui_layer::{DamageRegion, Scene, SceneBackground};
use flui_platform::SurfaceTarget;
use flui_platform::native_view::NativeViewsOfFrame;

use super::{FontReset, SlotDevice, SurfaceSettings, WindowSlot};
use crate::{
    blit::SurfaceBlitter,
    device::{
        clear::ClearColor,
        error_scopes::FrameScopeCollector,
        phases::{PhaseClock, trace_span},
        timestamps::GpuTimestamps,
    },
    error::{Error, Result},
    frame::{
        PresentOutcome,
        damage::FramePlan,
        protocol::{FrameMeasure, FrameOutput, FrameTarget},
    },
    painter::FramePainter,
    resources::glyph_atlas::FontSource,
    surface::{
        acquire::{Acquire, SwapchainTexture},
        layers::{DRAWN_WITHIN, LayeredChains, wait_for_gpu},
        present::{AcquireOutcome, AfterPresent, SwapchainFrame, acquire_surface_texture_with},
        swap_chain::{swap_chain_statistics, tell_host},
    },
};

/// What a window's frame draws, and what it borrows of the context to do so.
pub(crate) struct WindowDraw<'a, 'g> {
    pub(crate) gpu: SlotDevice<'g>,
    /// Retargeted to [`WindowSlot::target_format`].
    pub(crate) painter: &'a mut FramePainter,
    pub(crate) offscreen: &'a mut SurfaceBlitter,
    pub(crate) scene: &'a Scene,
    /// Times the frame on the GPU (ADR-0459).
    pub(crate) timestamps: Option<&'a mut GpuTimestamps>,
    pub(crate) error_scopes: Option<&'a mut FrameScopeCollector>,
    /// Times its steps. The acquisition is timed with the present, as the step
    /// that waits on the surface.
    pub(crate) clock: &'a mut PhaseClock,
}

/// What a frame under way holds until it is presented, or ends without.
#[derive(Default)]
struct Underway {
    /// The image it was given to draw into.
    image: Option<SwapchainTexture>,
    /// Whether the window was told of its native views and not yet whether they are seen.
    owes_views: bool,
}

impl Underway {
    /// Tells `target` whether the native views it was told of are seen, once.
    fn settle_views(&mut self, target: &dyn SurfaceTarget, presented: bool) {
        if std::mem::take(&mut self.owes_views) {
            target.native_views_settled(presented);
        }
    }
}

impl WindowSlot {
    /// Render the frame `frame` stamps as `draw` names it and present it,
    /// repainting at least `damage`.
    ///
    /// # Errors
    /// The frame's acquire, render or submission error.
    pub(crate) fn render(
        &mut self,
        mut draw: WindowDraw<'_, '_>,
        damage: DamageRegion,
        frame: FrameStamp,
    ) -> Result<PresentOutcome> {
        self.frame.begin_frame();
        self.frame.apply_damage(damage);
        self.frame
            .select_font_source(draw.painter, FontSource::Ordinary, false);
        self.present(&mut draw, Some(frame))
    }

    /// Render the scene `draw` lends outside the slot's frames, in full with the
    /// fonts it carries (`font_reset` drops the ones an earlier lent scene
    /// registered), and present it. The screen then shows a scene no frame
    /// described, so the slot's next frame renders in full.
    ///
    /// # Errors
    /// As [`Self::render`].
    pub(crate) fn render_immediate(
        &mut self,
        mut draw: WindowDraw<'_, '_>,
        font_reset: FontReset,
    ) -> Result<PresentOutcome> {
        struct UnmanagedGuard<'a>(&'a mut WindowSlot);
        impl Drop for UnmanagedGuard<'_> {
            fn drop(&mut self) {
                self.0.frame.end_unmanaged();
            }
        }

        self.frame
            .select_font_source(draw.painter, FontSource::Plugin, font_reset.should_reset());
        self.frame.begin_frame();
        self.frame.begin_unmanaged();
        let guard = UnmanagedGuard(self);
        guard.0.present(&mut draw, None)
    }

    /// Present what `draw` names, the frame `frame` stamps (`None` for a scene
    /// lent outside the frames, which no report carries), handing the frame to
    /// the surface target with the present so the window's presentation report
    /// names it.
    ///
    /// The image a frame that unwinds was given is dropped once the unwind is caught:
    /// wgpu tells the swap chain of an image it gets back only on a thread that is not
    /// panicking, and Direct3D 12 counts one it is not told of for good, so later frames
    /// would be drawn to another buffer than the one their present shows.
    fn present(
        &mut self,
        draw: &mut WindowDraw<'_, '_>,
        frame: Option<FrameStamp>,
    ) -> Result<PresentOutcome> {
        let mut underway = Underway::default();
        let mut caught = FirstPanic::new();
        let drawn = caught.contain(|| self.draw_and_present(&mut underway, draw, frame));
        let _settled = caught.contain(|| underway.settle_views(&*self.target, false));
        drop(underway);
        caught.resume();
        drawn.expect("BUG: a contained call that did not return holds its panic")
    }

    /// The frame of [`Self::present`].
    fn draw_and_present(
        &mut self,
        underway: &mut Underway,
        draw: &mut WindowDraw<'_, '_>,
        frame: Option<FrameStamp>,
    ) -> Result<PresentOutcome> {
        match self.plan(draw) {
            None => return Ok(PresentOutcome::NotShown),
            Some(FramePlan::Skip) => return Ok(PresentOutcome::NoDamage),
            Some(_) => {}
        }
        // Only for a frame that presents: a swap chain made anew shows nothing
        // until then. The frame is planned again below, over the new chain.
        self.fit_chain(&draw.gpu);
        let clear = self.clear_of(draw.scene.background());
        self.tell_of_native_views(underway, draw, clear, frame.is_some());
        let Some(after_present) = self.acquire(&mut underway.image, draw)? else {
            return Ok(PresentOutcome::NotShown);
        };
        self.draw_lent(&mut underway.image, draw, clear, frame)?;
        let is_seen = !self.layers.as_ref().is_some_and(LayeredChains::is_waiting);
        if is_seen {
            underway.settle_views(&*self.target, true);
        }
        if self.settle(after_present, &draw.gpu) {
            // The same frame's second pass: its counters add to the first one's,
            // and its steps go on the same clock, since the render call the
            // executor times holds both. The first pass alone is timed on the GPU.
            draw.timestamps = None;
            underway.settle_views(&*self.target, false);
            return self.present(draw, frame);
        }
        if let (Some(layers), Some(held)) = (self.layers.as_mut(), self.lease.surface())
            && !layers.presented(held, draw.gpu.device, &*self.target)
        {
            // Nobody saw this frame: it is owed again, in full.
            self.leave_layers(&draw.gpu)?;
            return Ok(PresentOutcome::NotShown);
        }
        underway.settle_views(&*self.target, true);
        Ok(PresentOutcome::Presented)
    }

    /// What a frame of `background` clears to on the surface as it is configured.
    fn clear_of(&mut self, background: SceneBackground) -> ClearColor {
        let alpha_mode = (self.surface_settings.as_ref())
            .map_or(wgpu::CompositeAlphaMode::Opaque, |surface_settings| {
                surface_settings.chain.config.alpha_mode
            });
        frame_clear(
            background,
            alpha_mode,
            &mut self.background_downgrade_warned,
        )
    }

    /// Has the painter leave a hole for each native view the frame shows, and tells the window of
    /// them before the frame's image is taken; nothing in a window that holds none. A scene lent
    /// outside the window's frames, not `of_window`, has none of its views.
    fn tell_of_native_views(
        &self,
        underway: &mut Underway,
        draw: &mut WindowDraw<'_, '_>,
        clear: ClearColor,
        of_window: bool,
    ) {
        let Some(layer) = self.native_views else {
            return;
        };
        let shows_alpha = !layer.is_covered
            && (layer.always_shows_alpha
                || (self.surface_settings.as_ref()).is_some_and(SurfaceSettings::shows_alpha));
        underway.owes_views = true;
        if !shows_alpha {
            self.target
                .native_views_of_frame(NativeViewsOfFrame::ON_AN_OPAQUE_SURFACE);
            return;
        }
        if of_window {
            draw.painter
                .show_native_views_of(draw.scene, clear, |drawn| {
                    layer.transforms.takes(&drawn.transform)
                });
        }
        let placed = draw.painter.native_views().placed();
        self.target
            .native_views_of_frame(NativeViewsOfFrame::placed(placed));
    }

    /// Whether a frame renders into the retained image: where the surface cannot
    /// take its draws, and where that image is to be kept.
    fn draws_retained(&self) -> bool {
        self.keep_image
            || self
                .surface_settings
                .as_ref()
                .is_some_and(SurfaceSettings::needs_intermediate)
    }

    /// How the frame `draw` names is drawn over what the window shows; `None` while
    /// the slot holds no configured surface, which a frame never draws without.
    fn plan(&mut self, draw: &mut WindowDraw<'_, '_>) -> Option<FramePlan> {
        self.lease.surface()?;
        let (_, size) = self.surface_settings.as_ref()?.target();
        let _phase = trace_span(RasterStep::Plan).entered();
        let started = web_time::Instant::now();
        let at = draw.painter.track_time();
        self.frame.complete_damage(draw.scene, size, at);
        let plan = self.frame.plan(self.draws_retained());
        draw.clock.since(RasterStep::Plan, started);
        Some(plan)
    }

    /// Put the image the frame draws into in `lent`, and answer what its surface is
    /// owed after the present; `None` for a window that shows no frame now.
    ///
    /// The frame owes the screen its damage from here on: an occluded window's frame
    /// is `NotShown`, never `NoDamage`, so the caller keeps the frame owed (ADR-0068 §1).
    fn acquire(
        &mut self,
        lent: &mut Option<SwapchainTexture>,
        draw: &mut WindowDraw<'_, '_>,
    ) -> Result<Option<AfterPresent>> {
        let (Some(held), Some(surface_settings)) =
            (self.lease.surface(), self.surface_settings.as_mut())
        else {
            return Ok(None);
        };
        // Closed last on every exit: a subscriber is user code, and one that unwinds
        // leaves no image out of `lent` and no dead surface on the lease.
        let _phase = trace_span(RasterStep::Present).entered();
        let started = web_time::Instant::now();
        let acquire_outcome = acquire_surface_texture_with(
            &mut Acquire {
                surface: held.surface(),
                chain: &mut surface_settings.chain,
                swap: &mut self.swap,
                frame: &mut self.frame,
                gpu: &draw.gpu,
                #[cfg(feature = "testing")]
                doubles: &mut self.doubles,
            },
            &mut surface_settings.owed_configures,
        );
        draw.clock.since(RasterStep::Present, started);
        match acquire_outcome {
            Ok(AcquireOutcome::Texture(output, after_present)) => {
                *lent = Some(output);
                Ok(Some(after_present))
            }
            Ok(AcquireOutcome::Occluded) => Ok(None),
            Err(error) => {
                // A surface is made on the thread the window system serves,
                // which the executor may not be on, so the owner makes the
                // replacement with its factory and sends it in a `Restore`
                // (ADR-0305 §2, §8).
                if matches!(error, Error::SurfaceReplacementNeeded) {
                    self.release();
                }
                Err(error)
            }
        }
    }

    /// Draw the frame into the image `lent` holds and present that image. What
    /// ends the frame before its present leaves the image there and the frame's
    /// damage owed.
    fn draw_lent(
        &mut self,
        lent: &mut Option<SwapchainTexture>,
        draw: &mut WindowDraw<'_, '_>,
        clear: ClearColor,
        frame: Option<FrameStamp>,
    ) -> Result<()> {
        // Acquiring may have configured the surface again, which owes a full
        // repaint: plan again.
        let plan = self.frame.plan(self.draws_retained());
        let (Some(output), Some(held), Some(surface_settings)) = (
            lent.as_ref(),
            self.lease.surface(),
            self.surface_settings.as_mut(),
        ) else {
            unreachable!("BUG: an image was acquired from a configured surface");
        };
        let (format, size) = surface_settings.target();
        let view = output
            .texture()
            .create_view(&wgpu::TextureViewDescriptor::default());

        #[cfg(all(test, feature = "testing"))]
        self.doubles.presented_clears.push(clear);
        let domain = Arc::clone(draw.painter.domain());
        let (damage, owed) = self.frame.run(
            plan,
            &domain,
            FrameTarget {
                output: Some(FrameOutput {
                    view: &view,
                    texture: output.texture(),
                }),
                size,
                format,
            },
            &mut SwapchainFrame {
                painter: &mut *draw.painter,
                offscreen: &mut *draw.offscreen,
                output: surface_settings.color.output(),
                stripes: self
                    .subpixels
                    .filter(|_| surface_settings.shows_channels_unmixed()),
                scene: draw.scene,
                clear,
            },
            FrameMeasure {
                timestamps: draw
                    .timestamps
                    .as_deref_mut()
                    .zip(frame.map(|frame| frame.epoch)),
                error_scopes: draw.error_scopes.as_deref_mut(),
                clock: &mut *draw.clock,
            },
        )?;
        let present_phase = trace_span(RasterStep::Present).entered();
        let started = web_time::Instant::now();
        tracing::trace!(
            target: "flui.gpu",
            event = "present_ready",
            "a frame is drawn, its present follows"
        );
        // A frame on a layer the window does not show yet is seen once it does: `presented`
        // tells the host then.
        if !self.layers.as_ref().is_some_and(LayeredChains::is_waiting) {
            self.target
                .before_shown(&|| wait_for_gpu(draw.gpu.device, Some(DRAWN_WITHIN)));
        }
        // The platform's frame-pacing signal, strictly before the present and only
        // for a frame that presents, with no code of others between them: a host
        // counts the present as made.
        let surface = held.surface();
        let chain = &mut surface_settings.chain;
        if chain.presents == 0 {
            tell_host(
                &*self.target,
                surface,
                self.latency,
                chain.config.present_mode,
                self.lease.host_waits(),
            );
        }
        self.target
            .pre_present_notify(frame, swap_chain_statistics(surface, chain.presents));
        chain.presents = chain.presents.saturating_add(1);
        surface_settings.settling.count_present();
        #[cfg(feature = "testing")]
        self.doubles.presented_damage.push(damage);
        let output = lent
            .take()
            .expect("BUG: a frame that drew holds the image it was given");
        // A present's failure names no present mode, whatever mode the surface
        // holds, so it is never a refusal of the mode (ADR-0462 §1): it takes
        // the path a `Fifo` present's failure takes.
        #[cfg(feature = "testing")]
        {
            self.doubles.last_presented = output.present(draw.gpu.queue, &damage);
        }
        #[cfg(not(feature = "testing"))]
        output.present(draw.gpu.queue, &damage);
        draw.clock.since(RasterStep::Present, started);
        drop(present_phase);
        #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
        crate::device::tracy::mark_presented_frame();
        tracing::trace!(
            target: "flui.gpu",
            event = "present_submitted",
            "surface frame submitted and presented"
        );
        owed.paid();
        if self.frame.is_retained_valid() {
            if let Some(stamp) = frame {
                self.frame.set_retained_frame(stamp);
            }
            self.keep_image = false;
        }
        Ok(())
    }

    /// Settle what the presented frame's acquisition left its surface owed. Whether
    /// that configured the surface: a configure owes a repaint nothing else asks
    /// for, so the caller presents the same scene again, at most once (the episode
    /// is answered).
    fn settle(&mut self, after_present: AfterPresent, gpu: &SlotDevice<'_>) -> bool {
        let (Some(held), Some(surface_settings)) =
            (self.lease.surface(), self.surface_settings.as_mut())
        else {
            unreachable!("BUG: a presented frame had a configured surface");
        };
        after_present.settle(
            &mut Acquire {
                surface: held.surface(),
                chain: &mut surface_settings.chain,
                swap: &mut self.swap,
                frame: &mut self.frame,
                gpu,
                #[cfg(feature = "testing")]
                doubles: &mut self.doubles,
            },
            &mut surface_settings.owed_configures,
        )
    }
}

/// What a frame of `background` clears to on a surface configured with
/// `alpha_mode`: only a `PreMultiplied` surface shows a transparent
/// background, and any other clears to its fallback colour so the window
/// shows that and not black. The first such frame of a held surface logs
/// `background_downgraded`, and `warned` keeps the rest quiet (ADR-0469 §3).
fn frame_clear(
    background: SceneBackground,
    alpha_mode: wgpu::CompositeAlphaMode,
    warned: &mut bool,
) -> ClearColor {
    let shows_backdrop = alpha_mode == wgpu::CompositeAlphaMode::PreMultiplied;
    if background.is_transparent() && !shows_backdrop && !std::mem::replace(warned, true) {
        tracing::warn!(
            target: "flui.gpu",
            event = "background_downgraded",
            ?alpha_mode,
            "the surface cannot show a transparent background; it clears to the fallback colour"
        );
    }
    ClearColor::of(background, shows_backdrop)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use flui_layer::SceneBackground;
    use flui_painting::styling::OpaqueColor;
    use wgpu::CompositeAlphaMode::{Opaque, PreMultiplied};

    use super::frame_clear;
    use crate::tests::support::EventCounter;

    #[test]
    fn downgraded_transparent_clears_to_fallback_once() {
        let transparent = SceneBackground::for_window(OpaqueColor::BLACK, true);
        let count = Arc::new(AtomicUsize::new(0));
        let mut warned = false;
        tracing::subscriber::with_default(
            EventCounter::new("background_downgraded", Arc::clone(&count)),
            || {
                for _ in 0..3 {
                    assert_eq!(
                        frame_clear(transparent, Opaque, &mut warned).rgba(),
                        [0.0, 0.0, 0.0, 1.0],
                        "an opaque surface clears to the fallback"
                    );
                }
                assert_eq!(
                    frame_clear(transparent, PreMultiplied, &mut warned).rgba(),
                    [0.0; 4],
                    "a premultiplied surface shows the backdrop"
                );
                let white = SceneBackground::default();
                assert_eq!(frame_clear(white, Opaque, &mut warned).rgba(), [1.0; 4]);
            },
        );
        assert_eq!(count.load(Ordering::Relaxed), 1, "the warning fires once");
    }
}
