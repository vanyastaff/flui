//! A window surface's acquire-and-present protocol: the escalation from a
//! reconfigure to a surface reported lost, the reconfigure a suboptimal frame
//! is owed after its present, the swap chain's presentation statistics, and
//! the swapchain frame's side of the frame protocol.

use std::sync::Arc;

use crate::error::{Error, Result};
use crate::surface::color::OutputEncoding;

/// `DXGI_ERROR_FRAME_STATISTICS_DISJOINT`: the statistics broke off (a mode
/// change, a move to another output), so what came before does not compare.
#[cfg(windows)]
const DXGI_ERROR_FRAME_STATISTICS_DISJOINT: u32 = 0x887A_000B;

/// What the swap chain behind `surface` says about the frames it presented
/// before the one about to be: DXGI's frame statistics on DX12, and nothing
/// on the other backends.
pub(crate) fn swap_chain_statistics(
    surface: &wgpu::Surface<'static>,
) -> flui_platform::SwapChainStatistics {
    #[cfg(windows)]
    {
        dxgi_frame_statistics(surface)
    }
    #[cfg(not(windows))]
    {
        let _ = surface;
        flui_platform::SwapChainStatistics::None
    }
}

/// The counters of the DXGI swap chain behind `surface`, when wgpu presents
/// it through DX12: how many presents it made before the one about to be,
/// which numbers that present, and what its frame statistics name: a shown
/// present, a break in the statistics, or nothing (nothing shown yet: DXGI
/// then answers an error, not statistics). Nothing on another backend.
///
/// A production `unsafe` the crate's `ARCHITECTURE.md` lists: wgpu reaches its swap chain only
/// through the hal escape (`Surface::as_hal`), and DXGI's statistics are COM
/// calls on it.
#[cfg(windows)]
#[expect(
    unsafe_code,
    reason = "DXGI frame statistics are read from wgpu's swap chain, reachable only through the hal"
)]
#[expect(
    clippy::default_trait_access,
    reason = "`DXGI_FRAME_STATISTICS` is wgpu-hal's `windows` type, which this crate does not name"
)]
pub(crate) fn dxgi_frame_statistics(
    surface: &wgpu::Surface<'static>,
) -> flui_platform::SwapChainStatistics {
    use flui_platform::{DxgiFrameStatistics, DxgiShown, DxgiStatistics, SwapChainStatistics};

    // SAFETY: `as_hal` requires that the resource it hands out is not
    // destroyed unless its guard is the last reference to it and the GPU no
    // longer uses it, and that wgpu-hal's own rules hold. Nothing here
    // destroys anything: the guard is only read for a counted reference to
    // the swap chain (`swap_chain()` clones the COM pointer, an AddRef), and
    // is dropped before any call on that reference; the swap chain stays
    // wgpu's, alive while wgpu keeps it. The read runs on the thread that
    // presents through this surface, between its presents, so no wgpu call on
    // the surface overlaps it.
    let Some(hal) = (unsafe { surface.as_hal::<wgpu::hal::api::Dx12>() }) else {
        return SwapChainStatistics::None;
    };
    // Released at the end of this function: holding it past the present would
    // keep a swap chain wgpu replaced alive against its window.
    let Some(swap_chain) = hal.swap_chain() else {
        return SwapChainStatistics::None;
    };
    drop(hal);
    let mut statistics = Default::default();
    // SAFETY: reads of the swap chain's counters through a reference this
    // function holds, on the thread that presents through it; `statistics`
    // is an initialized `DXGI_FRAME_STATISTICS` the call fills and outlives.
    let (read, made) = unsafe {
        (
            swap_chain.GetFrameStatistics(&raw mut statistics),
            swap_chain.GetLastPresentCount(),
        )
    };
    // Without the count of presents made, no shown present can be told
    // apart: the statistics alone would name a present no frame is kept for.
    let Ok(made) = made else {
        return SwapChainStatistics::None;
    };
    let shown = match read {
        Ok(()) => DxgiShown::Present(DxgiFrameStatistics::new(
            statistics.PresentCount,
            statistics.SyncRefreshCount,
            statistics.SyncQPCTime,
        )),
        #[expect(
            clippy::cast_sign_loss,
            reason = "an HRESULT's bits, compared with the documented value"
        )]
        Err(error) if error.code().0 as u32 == DXGI_ERROR_FRAME_STATISTICS_DISJOINT => {
            DxgiShown::Disjoint
        }
        Err(_) => DxgiShown::Nothing,
    };
    SwapChainStatistics::Dxgi(DxgiStatistics::new(made, shown))
}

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
pub(crate) enum Acquired<'e, F> {
    /// A texture to draw into, and what its surface is owed once the frame
    /// has presented it.
    Texture(F, AfterPresent<'e>),
    /// No texture, and nothing is wrong: the window is occluded.
    Occluded,
}

/// What a surface is owed once the frame that acquired its texture has
/// presented it: nothing, or the one configure of its suboptimal episode.
///
/// It borrows the episode the acquisition read, so the configure it makes
/// answers that episode and no other, and a frame that fails before its
/// present drops it with the episode as it was.
#[derive(Debug)]
#[must_use = "a frame that presents settles what its acquisition left owed"]
pub(crate) struct AfterPresent<'e> {
    /// The episode a configure answers: the texture was suboptimal and its
    /// episode has had no configure. `None` when the surface is owed nothing.
    unanswered: Option<&'e mut SuboptimalEpisode>,
}

impl AfterPresent<'_> {
    /// The frame presented its texture: configure the surface where that is
    /// owed and mark its episode answered. Runs after the present, where the
    /// configure cannot wait on a later frame that may never come.
    ///
    /// Returns whether it configured. A configure owes a full repaint that no
    /// caller knows about (the frame reported itself presented), so the
    /// caller repaints the same scene at once and does not leave the
    /// configured surface waiting for unrelated damage.
    pub(crate) fn settle<B>(self, backend: &mut B) -> bool
    where
        B: SurfaceAcquireBackend,
    {
        let Some(episode) = self.unanswered else {
            return false;
        };
        backend.reconfigure();
        episode.answered = true;
        true
    }
}

/// Whether a surface's suboptimal episode has had its configure.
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
/// The episode outlives the acquisition that began it and belongs to one
/// surface as its holder configured it from the surface's capabilities, so
/// the holder keeps it with that configuration and a new one starts
/// unanswered. A suboptimal frame that fails before it presents leaves the
/// episode unanswered, and the next suboptimal frame is owed the configure
/// again.
#[derive(Debug, Default)]
pub(crate) struct SuboptimalEpisode {
    answered: bool,
}

/// A configured surface the acquire path escalates over: a window slot's
/// (`surface::slot::Acquire`) and, in this module's tests, a scripted double,
/// which is how the escalation is pinned without a GPU surface.
///
/// No method fails: wgpu answers an acquisition with an outcome and a
/// configure with nothing. The seam drops no surface and makes none, since a
/// surface belongs to its slot and is made on the thread the window system
/// serves, which the frame may not run on (ADR-0305 §2).
pub(crate) trait SurfaceAcquireBackend {
    type Frame;

    /// Ask the surface for its next texture.
    fn acquire(&mut self) -> SurfaceAcquireOutcome<Self::Frame>;

    /// Configure the surface again from the configuration it holds.
    fn reconfigure(&mut self);
}

/// Acquire the next surface texture, escalating where the surface refuses:
/// `Outdated`, `Lost` and `Validation` reconfigure and ask once more.
///
/// The answer after a reconfigure is final for this frame, so a surface no
/// configuration satisfies costs one reconfigure a frame and never a loop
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
pub(crate) fn acquire_surface_texture_with<'e, B>(
    backend: &mut B,
    episode: &'e mut SuboptimalEpisode,
) -> Result<Acquired<'e, B::Frame>>
where
    B: SurfaceAcquireBackend,
{
    let mut may_reconfigure = true;
    loop {
        match backend.acquire() {
            SurfaceAcquireOutcome::Success(frame) => {
                episode.answered = false;
                return Ok(Acquired::Texture(frame, AfterPresent { unanswered: None }));
            }
            SurfaceAcquireOutcome::Suboptimal(frame) => {
                let unanswered = if episode.answered {
                    None
                } else {
                    tracing::debug!("Surface suboptimal; reconfiguring after this frame presents");
                    Some(episode)
                };
                return Ok(Acquired::Texture(frame, AfterPresent { unanswered }));
            }
            SurfaceAcquireOutcome::Timeout => return Err(Error::Timeout),
            SurfaceAcquireOutcome::Occluded => {
                tracing::trace!("Surface occluded; skipping frame");
                return Ok(Acquired::Occluded);
            }
            SurfaceAcquireOutcome::Outdated | SurfaceAcquireOutcome::Lost if may_reconfigure => {
                backend.reconfigure();
                may_reconfigure = false;
            }
            SurfaceAcquireOutcome::Validation if may_reconfigure => {
                tracing::warn!("Surface texture validation error; reconfiguring and retrying once");
                backend.reconfigure();
                may_reconfigure = false;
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
        }
    }
}

/// The DX12 presentation system every window instance is made with: through
/// DirectComposition
/// (`CreateSwapChainForComposition` + an auto-created `IDCompositionVisual`)
/// instead of the default `CreateSwapChainForHwnd` redirection-bitmap path.
///
/// The HWND redirection bitmap + flip-model swapchain have no synchronization
/// between the swapchain flip and the window-rect change during a live resize,
/// so DWM stretches the in-flight back buffer to the new rect — the root cause
/// of resize "wobble" (confirmed: not fixable via present_mode / frame_latency /
/// DwmFlush / WM_SIZE timing — see winit#786, wgpu#2869, and the hardcoded
/// `DXGI_SCALING_STRETCH` in wgpu-hal dx12). Compositing through a DComp visual
/// lets DWM own the transform, which removes the stretch and gives smooth resize.
///
/// Opt out with `FLUI_DX12_NO_DCOMP=1` (RenderDoc cannot capture a composition
/// swapchain, so GPU-debugging the present path needs the plain HWND path).
pub(crate) fn dx12_options() -> wgpu::Dx12BackendOptions {
    if std::env::var_os("FLUI_DX12_NO_DCOMP").is_some() {
        tracing::debug!("DX12 DComp presentation disabled via FLUI_DX12_NO_DCOMP");
        wgpu::Dx12BackendOptions::default()
    } else {
        wgpu::Dx12BackendOptions {
            presentation_system: wgpu::Dx12SwapchainKind::DxgiFromVisual,
            ..Default::default()
        }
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
    pub(crate) scene: &'a flui_layer::Scene,
    /// What every clear of the frame writes: the full clear, a partial
    /// frame's damage clear and the present blit's (ADR-0469 §2).
    pub(crate) clear: crate::frame::clear::ClearColor,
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
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> Result<crate::frame::protocol::RasterCounters> {
        // The images of the frame are sampled for the headroom the blit maps
        // to: one value of the slot's configuration (ADR-0477 §2).
        self.painter.sample_images_for(self.output.headroom());
        let recorded = crate::frame::protocol::record_frame_content(
            self.painter,
            self.scene,
            partial,
            reads,
            self.clear,
        )?;
        let painter = &mut *self.painter;

        // The render target is always sampleable in this frame:
        //   - Direct path (supports_copy_src=true, intermediate_active=false):
        //     `render_texture` = `output.texture` which has COPY_SRC.
        //   - Retained path (intermediate_active=true): `render_texture` = the
        //     retained target, which has COPY_SRC|COPY_DST.
        // Both cases satisfy the dst-read contract required by advanced blend
        // and backdrop-filter.  The `view_only` fallback in `flush_opacity_layer`
        // is only reached from benches/tests that construct a bare TextureView
        // without a backing texture — see the reshaped fallback comments there.
        let frame_target = crate::frame::RenderTarget::sampleable(render_view, render_texture);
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
        encoder: &mut crate::frame::encoder::FrameEncoder,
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
        encoder: crate::frame::encoder::FrameEncoder,
        permits: crate::device::domain::SubmissionPermits,
    ) -> Result<()> {
        self.painter
            .submit_frame_encoder(encoder, permits)
            .map(|_| ())
    }

    fn committed(&mut self) {
        self.painter.commit_scene_images();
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
        target: crate::frame::protocol::FrameTarget<'_>,
        encoder: &mut crate::frame::encoder::FrameEncoder,
    ) -> crate::blit::overlay::OverlayEncoded {
        crate::frame::protocol::encode_frame_overlays(
            (self.painter, self.offscreen, self.output),
            (overlays, recorded_tint_phase),
            damage,
            target,
            encoder,
        )
    }

    fn painter(&mut self) -> &mut crate::painter::FramePainter {
        self.painter
    }
}

#[cfg(all(test, feature = "testing"))]
mod surface_acquisition_tests {
    use super::{Acquired, SuboptimalEpisode, SurfaceAcquireOutcome, acquire_surface_texture_with};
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
                    frame(suboptimal(2), CONFIGURED_AFTER),
                    frame(texture(3), &["acquire"]),
                ],
            },
            Case {
                name: "a success after an unanswered suboptimal frame is owed no configure",
                outcomes: vec![Suboptimal(1), Success(2), Suboptimal(3)],
                frames: vec![
                    failed(1, &["acquire"]),
                    frame(texture(2), &["acquire"]),
                    frame(suboptimal(3), CONFIGURED_AFTER),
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
            let mut episode = SuboptimalEpisode::default();
            for (index, frame) in case.frames.into_iter().enumerate() {
                surface.calls.clear();
                let answer = match acquire_surface_texture_with(&mut surface, &mut episode) {
                    // A frame that fails before its present drops what its
                    // acquisition left owed, as `WindowSlot::present` does
                    // when its draw fails.
                    Ok(Acquired::Texture(texture, _)) if frame.fails_before_present => {
                        Answer::Unpresented(texture)
                    }
                    Ok(Acquired::Texture(texture, after_present)) => Answer::Presented {
                        texture,
                        configured: after_present.settle(&mut surface),
                    },
                    Ok(Acquired::Occluded) => Answer::Occluded,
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

    /// The surface's answer about its own texture is the same answer about
    /// the texture a slot draws into: a texture keeps the answer it came
    /// with, and an answer without one stays what it was.
    ///
    /// Red-check: swap two arms of `SurfaceAcquireOutcome::map` and the row
    /// of the first no longer matches.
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
    /// Red-check: swap two arms of the `From` impl and a row no longer
    /// matches.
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
