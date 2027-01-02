//! A window surface's acquire-and-present protocol: the escalation from a
//! reconfigure to a surface reported lost, the reconfigures a surface is owed
//! for the images it lent, and the swapchain frame's side of the frame
//! protocol.

use std::sync::Arc;

use crate::error::{Error, Result};
use crate::surface::color::OutputEncoding;

/// The surface's answer to one request for its next texture, apart from wgpu's
/// concrete frame type so the escalation is tested without a GPU surface.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SurfaceAcquireOutcome<T> {
    Success(T),
    Suboptimal(T),
    Timeout,
    Occluded,
    Outdated,
    Lost,
    Validation,
}

impl<T> SurfaceAcquireOutcome<T> {
    /// The same answer about another form of the texture.
    pub(crate) fn map<U>(self, texture: impl FnOnce(T) -> U) -> SurfaceAcquireOutcome<U> {
        match self {
            Self::Success(frame) => SurfaceAcquireOutcome::Success(texture(frame)),
            Self::Suboptimal(frame) => SurfaceAcquireOutcome::Suboptimal(texture(frame)),
            Self::Timeout => SurfaceAcquireOutcome::Timeout,
            Self::Occluded => SurfaceAcquireOutcome::Occluded,
            Self::Outdated => SurfaceAcquireOutcome::Outdated,
            Self::Lost => SurfaceAcquireOutcome::Lost,
            Self::Validation => SurfaceAcquireOutcome::Validation,
        }
    }

    /// Whether the answer holds a texture.
    const fn lends_an_image(&self) -> bool {
        matches!(self, Self::Success(_) | Self::Suboptimal(_))
    }
}

impl From<wgpu::CurrentSurfaceTexture> for SurfaceAcquireOutcome<wgpu::SurfaceTexture> {
    fn from(outcome: wgpu::CurrentSurfaceTexture) -> Self {
        match outcome {
            wgpu::CurrentSurfaceTexture::Success(frame) => Self::Success(frame),
            wgpu::CurrentSurfaceTexture::Suboptimal(frame) => Self::Suboptimal(frame),
            wgpu::CurrentSurfaceTexture::Timeout => Self::Timeout,
            wgpu::CurrentSurfaceTexture::Occluded => Self::Occluded,
            wgpu::CurrentSurfaceTexture::Outdated => Self::Outdated,
            wgpu::CurrentSurfaceTexture::Lost => Self::Lost,
            wgpu::CurrentSurfaceTexture::Validation => Self::Validation,
        }
    }
}

/// What a request for the surface's next texture came to, once the acquire
/// path reconfigured where that could help ([`acquire_surface_texture_with`]).
#[derive(Debug)]
pub(crate) enum AcquireOutcome<F> {
    /// A texture to draw into, and what its surface is owed once the frame
    /// has presented it.
    Texture(F, AfterPresent),
    /// No texture, and nothing is wrong: the window is occluded.
    Occluded,
}

/// What a surface is owed once the frame that acquired its texture has
/// presented it: nothing, or the one configure of its suboptimal episode.
///
/// The present it follows gives back the image of its own frame, and the configure
/// it makes answers that frame's episode. A frame that fails before its present
/// drops it, which leaves what the surface's images owe it as it was.
///
/// The record it settles is the one its acquisition read, and no configure comes between
/// the two.
#[derive(Debug)]
#[must_use = "a frame that presents settles what its acquisition left owed"]
pub(crate) struct AfterPresent {
    /// Whether the texture was suboptimal in an episode that has had no configure.
    owes_configure: bool,
}

impl AfterPresent {
    /// The frame presented its texture: configure the surface where that is
    /// owed and mark its episode answered. Runs after the present, where the
    /// configure cannot wait on a later frame that may never come.
    ///
    /// Returns whether it configured. A configure owes a full repaint that no
    /// caller knows about (the frame reported itself presented), so the
    /// caller repaints the same scene at once and does not leave the
    /// configured surface waiting for unrelated damage.
    pub(crate) fn settle<B>(self, backend: &mut B, owed: &mut OwedConfigures) -> bool
    where
        B: SurfaceAcquireBackend,
    {
        owed.has_an_image_out = false;
        if self.owes_configure {
            backend.reconfigure();
            owed.has_answered_suboptimal = true;
            // Once the state is settled, and with no image in hand: a subscriber is user code.
            tracing::debug!("Surface suboptimal; reconfigured after its frame presented");
        }
        self.owes_configure
    }
}

/// The configures a surface is owed for the images it lent to frames.
///
/// # A frame that did not present
///
/// A frame can end between the image it is given and its present: the engine
/// refuses its scene, or code it calls unwinds. wgpu 31.0.1 gives the image of
/// such a frame back to no Vulkan swap chain
/// (<https://github.com/gfx-rs/wgpu/issues/5723>), so a chain is used up by as
/// many of them as it has images. A configure makes a new swap chain with all
/// its images, and is owed before the next acquisition. Keeping the image for
/// the next frame would spare the configure and lose the surface's answer to
/// that acquisition: that it is outdated, or that its window is covered.
///
/// No other backend loses the image, and none is configured for it: on
/// Direct3D 12 a configure would take the picture off the window until the
/// next present (ADR-0500 §2), and in a browser it would clear the canvas.
///
/// # A suboptimal episode
///
/// A frame acquired `Suboptimal` leaves the surface presentable but
/// mismatched (a rotation or scale change with the same extent), and only a
/// `Surface::configure` matches it again. The surface is configured right
/// after that frame is presented, not before the next acquire: the frame may
/// be the last one with damage, and a clean frame never reaches the acquire,
/// so a configure left for it could wait indefinitely. One configure answers
/// an episode: if the surface stays suboptimal after it, frames present as
/// they are until a `Success` ends the episode, so a surface the
/// configuration cannot satisfy never costs a configure per frame.
///
/// An episode outlives the acquisition that began it and belongs to one
/// surface as its holder configured it from the surface's capabilities, so
/// the holder keeps this with that configuration and a new one starts
/// owing nothing. A suboptimal frame that fails before it presents leaves the
/// episode unanswered, and the next suboptimal frame is owed the configure
/// again.
#[derive(Debug)]
pub(crate) struct OwedConfigures {
    /// Whether the swap chain never gets back an image dropped without a present.
    loses_dropped_images: bool,
    /// Whether a frame was given an image that the swap chain loses unless it is
    /// presented, and that no present returned.
    has_an_image_out: bool,
    has_answered_suboptimal: bool,
}

impl OwedConfigures {
    /// Nothing is owed yet of a surface configured on a device of `backend`.
    pub(crate) fn on(backend: wgpu::Backend) -> Self {
        Self {
            loses_dropped_images: backend == wgpu::Backend::Vulkan,
            has_an_image_out: false,
            has_answered_suboptimal: false,
        }
    }

    /// The surface was configured apart from any acquisition: its swap chain is
    /// a new one, which lent no image.
    pub(crate) const fn configured(&mut self) {
        self.has_an_image_out = false;
    }
}

/// A configured surface the acquire path escalates over: a window slot's
/// (`surface::acquire::Acquire`) and, in this module's tests, a scripted double,
/// which is how the escalation is pinned without a GPU surface.
///
/// No method fails: wgpu answers an acquisition with an outcome and a
/// configure with nothing. The seam drops no surface and makes none: a surface
/// belongs to its slot, and one on a window is made on the thread the window
/// system serves, which the frame may not run on (ADR-0305 §2).
pub(crate) trait SurfaceAcquireBackend {
    type Frame;

    /// Ask the surface for its next texture.
    fn acquire(&mut self) -> SurfaceAcquireOutcome<Self::Frame>;

    /// Configure the surface again from the configuration it holds.
    fn reconfigure(&mut self);
}

/// Acquire the next surface texture, escalating where the surface refuses:
/// `Outdated`, `Lost` and `Validation` reconfigure and ask once more. A surface
/// whose swap chain lost an image is reconfigured before it is asked
/// ([`OwedConfigures`]).
///
/// The answer after a reconfigure is final for this frame, so a surface no
/// configuration satisfies costs one reconfigure an acquisition and never a loop
/// inside one.
///
/// # Errors
/// [`Error::Timeout`] when the surface does not answer in time, which the
/// next frame asks again. After the reconfigure: [`Error::SurfaceLost`] for a
/// surface still outdated, [`Error::SurfaceValidation`] for an acquisition
/// wgpu's validation refuses again, and [`Error::SurfaceReplacementNeeded`]
/// for a surface still lost: the surface itself is gone and no configuration
/// of it returns a texture, so its holder drops it and its owner makes
/// another (ADR-0305 §2, §8).
pub(crate) fn acquire_surface_texture_with<B>(
    backend: &mut B,
    owed: &mut OwedConfigures,
) -> Result<AcquireOutcome<B::Frame>>
where
    B: SurfaceAcquireBackend,
{
    let mut may_reconfigure = !owed.has_an_image_out;
    if owed.has_an_image_out {
        tracing::debug!("The frame before did not present its texture; reconfiguring");
        backend.reconfigure();
        owed.configured();
    }
    loop {
        let answer = backend.acquire();
        // No event is raised while the image is here: a subscriber that panics would drop it
        // in an unwind, which Direct3D 12 does not get it back from either.
        owed.has_an_image_out = owed.loses_dropped_images && answer.lends_an_image();
        let (frame, owes_configure) = match answer {
            SurfaceAcquireOutcome::Success(frame) => {
                owed.has_answered_suboptimal = false;
                (frame, false)
            }
            SurfaceAcquireOutcome::Suboptimal(frame) => (frame, !owed.has_answered_suboptimal),
            SurfaceAcquireOutcome::Timeout => return Err(Error::Timeout),
            SurfaceAcquireOutcome::Occluded => {
                tracing::trace!("Surface occluded; skipping frame");
                return Ok(AcquireOutcome::Occluded);
            }
            SurfaceAcquireOutcome::Outdated | SurfaceAcquireOutcome::Lost if may_reconfigure => {
                backend.reconfigure();
                may_reconfigure = false;
                continue;
            }
            SurfaceAcquireOutcome::Validation if may_reconfigure => {
                tracing::warn!("Surface texture validation error; reconfiguring and retrying once");
                backend.reconfigure();
                may_reconfigure = false;
                continue;
            }
            SurfaceAcquireOutcome::Lost => {
                tracing::warn!(
                    target: "flui.gpu",
                    event = "surface_lost_after_reconfigure",
                    "surface still lost after a reconfigure"
                );
                return Err(Error::SurfaceReplacementNeeded);
            }
            SurfaceAcquireOutcome::Outdated => return Err(Error::SurfaceLost),
            SurfaceAcquireOutcome::Validation => {
                tracing::error!("Surface texture validation error after reconfigure");
                return Err(Error::SurfaceValidation);
            }
        };
        return Ok(AcquireOutcome::Texture(
            frame,
            AfterPresent { owes_configure },
        ));
    }
}

/// A window slot's side of [`FrameProtocol::run`]: the swapchain
/// frame's clear, content and blit, over the context's painter and offscreen
/// blit, borrowed apart from the slot's frame protocol.
///
/// [`FrameProtocol::run`]: crate::frame::protocol::FrameProtocol::run
pub(crate) struct SwapchainFrame<'a> {
    pub(crate) painter: &'a mut crate::painter::FramePainter,
    pub(crate) offscreen: &'a mut crate::blit::SurfaceBlitter,
    /// How the retained target reaches the swapchain.
    pub(crate) output: OutputEncoding,
    /// The order of the display's stripes, for a frame that reaches it unmixed (ADR-0528 §4).
    pub(crate) stripes: Option<flui_platform::SubpixelOrder>,
    pub(crate) scene: &'a flui_layer::Scene,
    /// What every clear of the frame writes: the full clear, a partial
    /// frame's damage clear and the present blit's (ADR-0469 §2).
    pub(crate) clear: crate::device::clear::ClearColor,
}

impl crate::frame::protocol::FrameSteps for SwapchainFrame<'_> {
    /// Walks the scene's version, once per pass of a partial frame,
    /// and flushes all painter batches to the GPU, reporting what the walk
    /// and recording did.
    fn content(
        &mut self,
        render_view: &wgpu::TextureView,
        render_texture: &wgpu::Texture,
        _intermediate_active: bool,
        partial: Option<&flui_layer::Region>,
        reads: crate::record::cache::CachePolicy,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> Result<crate::frame::protocol::RasterCounters> {
        // The images of the frame are sampled for the headroom the blit maps
        // to: one value of the slot's configuration (ADR-0477 §2).
        self.painter.sample_images_for(self.output.headroom());
        self.painter.draw_text_for(self.stripes);
        let recorded = crate::frame::protocol::record_frame_content(
            self.painter,
            self.scene,
            partial,
            reads,
            self.clear,
        )?;
        let painter = &mut *self.painter;

        // The render target is always sampleable in this frame:
        //   - Direct path (`HeldChain::can_be_copied_from`, intermediate_active=false):
        //     `render_texture` = `output.texture` which has COPY_SRC.
        //   - Retained path (intermediate_active=true): `render_texture` = the
        //     retained target, which has COPY_SRC|COPY_DST.
        // Both cases satisfy what a blend that reads what is under it asks, and a backdrop filter:
        // a copy of the target. A bare `TextureView`, which only benches and tests draw to, has none.
        let frame_target = crate::device::RenderTarget::sampleable(render_view, render_texture);
        let initial_load = if partial.is_none() {
            wgpu::LoadOp::Clear(self.clear.wgpu())
        } else {
            wgpu::LoadOp::Load
        };
        painter.render_with_load(frame_target, initial_load, encoder)?;
        Ok(recorded)
    }

    fn blit(
        &mut self,
        retained: &wgpu::Texture,
        surface: &wgpu::Texture,
        view: &wgpu::TextureView,
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> Result<Arc<crate::device::domain::PreparedPermit>> {
        self.offscreen.encode_presentation(
            retained,
            surface,
            view,
            (self.output, self.clear),
            encoder,
        )
    }

    fn submit(
        &mut self,
        encoder: crate::device::encoder::FrameEncoder,
        permits: crate::device::domain::SubmissionPermits,
    ) -> Result<()> {
        self.painter
            .submit_frame_encoder(encoder, permits)
            .map(|_| ())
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
        (output, size): (crate::frame::protocol::FrameOutput<'_>, (u32, u32)),
        encoder: &mut crate::device::encoder::FrameEncoder,
    ) -> crate::blit::overlay::OverlayEncoded {
        crate::blit::overlay::encode_frame_overlays(
            (self.painter, self.offscreen, self.output),
            (overlays, recorded_tint_phase),
            damage,
            (output.view, output.texture.format(), size),
            encoder,
        )
    }

    fn painter(&mut self) -> &mut crate::painter::FramePainter {
        self.painter
    }
}

#[cfg(all(test, feature = "testing"))]
mod surface_acquisition_tests {
    use super::{
        AcquireOutcome, OwedConfigures, SurfaceAcquireOutcome, acquire_surface_texture_with,
    };
    use crate::error::Error;
    use crate::testing::ScriptedSurface;

    use SurfaceAcquireOutcome::{
        Lost, Occluded, Outdated, Suboptimal, Success, Timeout, Validation,
    };

    /// What a frame's acquisition answered, with each error it may report
    /// named, since [`Error`] does not compare.
    #[derive(Debug, PartialEq, Eq)]
    enum Answer {
        /// A texture the frame presented, and whether settling it configured
        /// the surface.
        Presented {
            texture: u8,
            configured: bool,
        },
        /// A texture the frame failed to present, so nothing settled it.
        Unpresented(u8),
        Occluded,
        Timeout,
        SurfaceLost,
        SurfaceValidation,
        SurfaceReplacementNeeded,
    }

    /// One frame of a case.
    struct Frame {
        /// Whether the frame fails between its acquisition and its present.
        fails_before_present: bool,
        /// What its acquisition answered.
        answer: Answer,
        /// The calls the frame made on the surface, its settling after the
        /// present included.
        calls: &'static [&'static str],
    }

    /// A frame that presents whatever texture it acquired.
    const fn frame(answer: Answer, calls: &'static [&'static str]) -> Frame {
        Frame {
            fails_before_present: false,
            answer,
            calls,
        }
    }

    /// A frame that acquired `texture` and failed before presenting it.
    const fn failed(texture: u8, calls: &'static [&'static str]) -> Frame {
        Frame {
            fails_before_present: true,
            answer: Answer::Unpresented(texture),
            calls,
        }
    }

    /// A presented texture whose surface was owed nothing.
    const fn texture(texture: u8) -> Answer {
        Answer::Presented {
            texture,
            configured: false,
        }
    }

    /// A presented texture whose surface was configured after the present.
    const fn suboptimal(texture: u8) -> Answer {
        Answer::Presented {
            texture,
            configured: true,
        }
    }

    struct Case {
        name: &'static str,
        outcomes: Vec<SurfaceAcquireOutcome<u8>>,
        frames: Vec<Frame>,
    }

    const ASKED_TWICE: &[&str] = &["acquire", "reconfigure", "acquire"];
    /// The frame before did not present its texture: the configure goes before the question.
    const CONFIGURED_BEFORE: &[&str] = &["reconfigure", "acquire"];
    /// A suboptimal texture presented: the configure follows the present.
    const CONFIGURED_AFTER: &[&str] = &["acquire", "reconfigure"];

    fn cases() -> Vec<Case> {
        vec![
            Case {
                name: "a timeout asks nothing more of the surface",
                outcomes: vec![Timeout, Success(1)],
                frames: vec![
                    frame(Answer::Timeout, &["acquire"]),
                    frame(texture(1), &["acquire"]),
                ],
            },
            Case {
                name: "an occluded window is reported and nothing is configured",
                outcomes: vec![Occluded, Success(1)],
                frames: vec![
                    frame(Answer::Occluded, &["acquire"]),
                    frame(texture(1), &["acquire"]),
                ],
            },
            Case {
                name: "outdated once reconfigures and acquires",
                outcomes: vec![Outdated, Success(1)],
                frames: vec![frame(texture(1), ASKED_TWICE)],
            },
            Case {
                name: "outdated twice reconfigures once",
                outcomes: vec![Outdated, Outdated],
                frames: vec![frame(Answer::SurfaceLost, ASKED_TWICE)],
            },
            Case {
                name: "validation once reconfigures and acquires",
                outcomes: vec![Validation, Success(1)],
                frames: vec![frame(texture(1), ASKED_TWICE)],
            },
            Case {
                name: "validation twice reconfigures once",
                outcomes: vec![Validation, Validation],
                frames: vec![frame(Answer::SurfaceValidation, ASKED_TWICE)],
            },
            Case {
                name: "lost once reconfigures and acquires",
                outcomes: vec![Lost, Success(1)],
                frames: vec![frame(texture(1), ASKED_TWICE)],
            },
            Case {
                name: "lost after a reconfigure asks for a replacement",
                outcomes: vec![Lost, Lost],
                frames: vec![frame(Answer::SurfaceReplacementNeeded, ASKED_TWICE)],
            },
            Case {
                name: "outdated then lost asks for a replacement",
                outcomes: vec![Outdated, Lost],
                frames: vec![frame(Answer::SurfaceReplacementNeeded, ASKED_TWICE)],
            },
            Case {
                name: "lost then outdated is reported outdated",
                outcomes: vec![Lost, Outdated],
                frames: vec![frame(Answer::SurfaceLost, ASKED_TWICE)],
            },
            Case {
                name: "a timeout after the reconfigure asks nothing more",
                outcomes: vec![Outdated, Timeout],
                frames: vec![frame(Answer::Timeout, ASKED_TWICE)],
            },
            Case {
                name: "an occluded window after the reconfigure is reported",
                outcomes: vec![Outdated, Occluded],
                frames: vec![frame(Answer::Occluded, ASKED_TWICE)],
            },
            Case {
                name: "every frame may reconfigure once",
                outcomes: vec![Outdated, Outdated, Outdated, Success(1)],
                frames: vec![
                    frame(Answer::SurfaceLost, ASKED_TWICE),
                    frame(texture(1), ASKED_TWICE),
                ],
            },
            Case {
                name: "one configure answers a suboptimal episode, and a success ends it",
                outcomes: vec![
                    Suboptimal(1),
                    Suboptimal(2),
                    Suboptimal(3),
                    Success(4),
                    Suboptimal(5),
                    Success(6),
                ],
                frames: vec![
                    frame(suboptimal(1), CONFIGURED_AFTER),
                    frame(texture(2), &["acquire"]),
                    frame(texture(3), &["acquire"]),
                    frame(texture(4), &["acquire"]),
                    frame(suboptimal(5), CONFIGURED_AFTER),
                    frame(texture(6), &["acquire"]),
                ],
            },
            Case {
                name: "a suboptimal frame that fails before its present leaves the configure owed",
                outcomes: vec![Suboptimal(1), Suboptimal(2), Suboptimal(3)],
                frames: vec![
                    failed(1, &["acquire"]),
                    frame(suboptimal(2), &["reconfigure", "acquire", "reconfigure"]),
                    frame(texture(3), &["acquire"]),
                ],
            },
            Case {
                name: "a success after an unanswered suboptimal frame is owed no configure of its episode",
                outcomes: vec![Suboptimal(1), Success(2), Suboptimal(3)],
                frames: vec![
                    failed(1, &["acquire"]),
                    frame(texture(2), CONFIGURED_BEFORE),
                    frame(suboptimal(3), CONFIGURED_AFTER),
                ],
            },
            Case {
                name: "each frame that fails before its present costs the next acquisition one configure",
                outcomes: vec![Success(1), Success(2), Success(3), Success(4)],
                frames: vec![
                    failed(1, &["acquire"]),
                    failed(2, CONFIGURED_BEFORE),
                    frame(texture(3), CONFIGURED_BEFORE),
                    frame(texture(4), &["acquire"]),
                ],
            },
            Case {
                name: "a surface is asked again after a frame that failed, and its answer is the frame's",
                outcomes: vec![Success(1), Occluded, Outdated, Success(2)],
                frames: vec![
                    failed(1, &["acquire"]),
                    frame(Answer::Occluded, CONFIGURED_BEFORE),
                    frame(texture(2), ASKED_TWICE),
                ],
            },
            Case {
                name: "the configure before an acquisition is the one the frame may make",
                outcomes: vec![Success(1), Outdated, Success(2)],
                frames: vec![
                    failed(1, &["acquire"]),
                    frame(Answer::SurfaceLost, CONFIGURED_BEFORE),
                    frame(texture(2), &["acquire"]),
                ],
            },
            Case {
                name: "a suboptimal texture after the reconfigure is still owed its configure",
                outcomes: vec![Outdated, Suboptimal(1), Suboptimal(2)],
                frames: vec![
                    frame(
                        suboptimal(1),
                        &["acquire", "reconfigure", "acquire", "reconfigure"],
                    ),
                    frame(texture(2), &["acquire"]),
                ],
            },
        ]
    }

    /// The escalation over every answer a surface gives: what each frame's
    /// acquisition answers, and what the frame asks of the surface from its
    /// acquisition to the settling after its present.
    #[test]
    fn acquisition_reconfigures_once_and_reports_what_stays_wrong() {
        for case in cases() {
            let mut surface = ScriptedSurface::new(case.outcomes);
            let mut owed = OwedConfigures::on(wgpu::Backend::Vulkan);
            for (index, frame) in case.frames.into_iter().enumerate() {
                surface.calls.clear();
                let answer = match acquire_surface_texture_with(&mut surface, &mut owed) {
                    // A frame that fails before its present drops what its
                    // acquisition left owed, as `WindowSlot::draw_and_present` does
                    // when its draw fails.
                    Ok(AcquireOutcome::Texture(texture, _)) if frame.fails_before_present => {
                        Answer::Unpresented(texture)
                    }
                    Ok(AcquireOutcome::Texture(texture, after_present)) => Answer::Presented {
                        texture,
                        configured: after_present.settle(&mut surface, &mut owed),
                    },
                    Ok(AcquireOutcome::Occluded) => Answer::Occluded,
                    Err(Error::Timeout) => Answer::Timeout,
                    Err(Error::SurfaceLost) => Answer::SurfaceLost,
                    Err(Error::SurfaceValidation) => Answer::SurfaceValidation,
                    Err(Error::SurfaceReplacementNeeded) => Answer::SurfaceReplacementNeeded,
                    Err(other) => panic!(
                        "{}: frame {index} reported an error no acquisition does: {other}",
                        case.name
                    ),
                };
                assert_eq!(answer, frame.answer, "{}: frame {index}", case.name);
                assert_eq!(surface.calls, frame.calls, "{}: frame {index}", case.name);
            }
            assert!(
                surface.is_spent(),
                "{}: the case scripted an acquisition nothing asked for",
                case.name
            );
        }
    }

    /// Only Vulkan's swap chain loses an image dropped without a present, so on every other
    /// backend a frame that failed costs the next acquisition nothing, and leaves a suboptimal
    /// episode as open as it was.
    ///
    /// Red-check: note the lent image whatever the backend in
    /// `acquire_surface_texture_with` and the second frame of the first row
    /// configures.
    /// ```diff
    /// src/surface/present.rs
    /// -        owed.has_an_image_out = owed.loses_dropped_images && answer.lends_an_image();
    /// +        owed.has_an_image_out = answer.lends_an_image();
    /// ```
    #[test]
    fn a_failed_frame_configures_no_swap_chain_that_gets_its_image_back() {
        for backend in [
            wgpu::Backend::Dx12,
            wgpu::Backend::Metal,
            wgpu::Backend::Gl,
            wgpu::Backend::BrowserWebGpu,
        ] {
            let mut surface = ScriptedSurface::new(vec![Success(1), Suboptimal(2), Suboptimal(3)]);
            let mut owed = OwedConfigures::on(backend);
            for _failed in 0..2 {
                let answer = acquire_surface_texture_with(&mut surface, &mut owed);
                assert!(
                    matches!(answer, Ok(AcquireOutcome::Texture(..))),
                    "{backend:?}: {answer:?}"
                );
            }
            assert_eq!(surface.calls, ["acquire", "acquire"], "{backend:?}");

            surface.calls.clear();
            let Ok(AcquireOutcome::Texture(3, after_present)) =
                acquire_surface_texture_with(&mut surface, &mut owed)
            else {
                panic!("{backend:?}: the third image is lent");
            };
            assert!(after_present.settle(&mut surface, &mut owed), "{backend:?}");
            assert_eq!(surface.calls, CONFIGURED_AFTER, "{backend:?}");
        }
    }

    /// An acquisition raises no event while it has an image in hand, so a subscriber that panics
    /// drops none in its unwind; the event of a suboptimal image comes once the surface is
    /// configured for it, and the episode is answered then whatever the subscriber does.
    ///
    /// Red-check: raise an event in the suboptimal arm of
    /// `acquire_surface_texture_with` and the acquisition unwinds.
    /// ```diff
    /// src/surface/present.rs
    /// -            SurfaceAcquireOutcome::Suboptimal(frame) => (frame, !owed.has_answered_suboptimal),
    /// +            SurfaceAcquireOutcome::Suboptimal(frame) => {
    /// +                tracing::debug!("suboptimal");
    /// +                (frame, !owed.has_answered_suboptimal)
    /// +            }
    /// ```
    ///
    /// Red-check: raise one in `AfterPresent::settle` before its configure and
    /// the surface is not configured.
    /// ```diff
    /// src/surface/present.rs
    /// +            tracing::debug!("suboptimal");
    ///              backend.reconfigure();
    ///              owed.has_answered_suboptimal = true;
    /// ```
    #[cfg(feature = "testing")]
    #[test]
    fn no_event_is_raised_with_an_image_in_hand() {
        use flui_foundation::panic::{FirstPanic, discard_payload};

        use crate::tests::support::PanicAtEvent;

        /// Held by every message.
        const ANY: &str = "";

        for backend in [wgpu::Backend::Vulkan, wgpu::Backend::Dx12] {
            let mut surface = ScriptedSurface::new(vec![Suboptimal(1), Suboptimal(2)]);
            let mut owed = OwedConfigures::on(backend);
            let mut caught = FirstPanic::new();
            tracing::subscriber::with_default(PanicAtEvent::new(ANY), || {
                let answer = acquire_surface_texture_with(&mut surface, &mut owed);
                let Ok(AcquireOutcome::Texture(1, after_present)) = answer else {
                    panic!("{backend:?}: the image is lent");
                };
                let settled = caught.contain(|| after_present.settle(&mut surface, &mut owed));
                assert_eq!(settled, None, "{backend:?}: the configure is told of");
            });
            discard_payload(caught.into_payload().expect("the subscriber's panic"));
            assert_eq!(surface.calls, CONFIGURED_AFTER, "{backend:?}");

            let answer = acquire_surface_texture_with(&mut surface, &mut owed);
            let Ok(AcquireOutcome::Texture(2, after_present)) = answer else {
                panic!("{backend:?}: the next image is lent");
            };
            assert!(
                !after_present.settle(&mut surface, &mut owed),
                "{backend:?}: answered"
            );
        }
    }

    /// The surface's answer about its own texture is the same answer about
    /// the texture a slot draws into: a texture keeps the answer it came
    /// with, and an answer without one stays what it was.
    ///
    /// Red-check: swap two arms of `SurfaceAcquireOutcome::map` and the row of
    /// the first no longer matches.
    /// ```diff
    /// src/surface/present.rs
    /// -            Self::Timeout => SurfaceAcquireOutcome::Timeout,
    /// -            Self::Occluded => SurfaceAcquireOutcome::Occluded,
    /// +            Self::Timeout => SurfaceAcquireOutcome::Occluded,
    /// +            Self::Occluded => SurfaceAcquireOutcome::Timeout,
    /// ```
    #[test]
    fn mapping_an_answer_changes_its_texture_alone() {
        let doubled =
            |answer: SurfaceAcquireOutcome<u8>| answer.map(|texture| u16::from(texture) * 2);
        for (answer, mapped) in [
            (Success(7), Success(14)),
            (Suboptimal(7), Suboptimal(14)),
            (Timeout, Timeout),
            (Occluded, Occluded),
            (Outdated, Outdated),
            (Lost, Lost),
            (Validation, Validation),
        ] {
            assert_eq!(doubled(answer), mapped);
        }
    }

    /// An answer of wgpu that carries no texture keeps its name in the
    /// seam's.
    ///
    /// Red-check: swap two arms of the `From` impl and a row no longer matches.
    /// ```diff
    /// src/surface/present.rs
    /// -            wgpu::CurrentSurfaceTexture::Timeout => Self::Timeout,
    /// -            wgpu::CurrentSurfaceTexture::Occluded => Self::Occluded,
    /// +            wgpu::CurrentSurfaceTexture::Timeout => Self::Occluded,
    /// +            wgpu::CurrentSurfaceTexture::Occluded => Self::Timeout,
    /// ```
    #[test]
    fn an_answer_of_wgpu_without_a_texture_keeps_its_name() {
        let named: [(wgpu::CurrentSurfaceTexture, SurfaceAcquireOutcome<()>); 5] = [
            (wgpu::CurrentSurfaceTexture::Timeout, Timeout),
            (wgpu::CurrentSurfaceTexture::Occluded, Occluded),
            (wgpu::CurrentSurfaceTexture::Outdated, Outdated),
            (wgpu::CurrentSurfaceTexture::Lost, Lost),
            (wgpu::CurrentSurfaceTexture::Validation, Validation),
        ];
        for (answer, expected) in named {
            let seam = SurfaceAcquireOutcome::<wgpu::SurfaceTexture>::from(answer);
            assert_eq!(seam.map(|_texture| ()), expected);
        }
    }
}
