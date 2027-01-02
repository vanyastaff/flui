//! The frame sink: the seam a UI runtime's frame transaction submits through.
//!
//! A [`FrameSink`] answers the two questions a frame asks of whatever puts it
//! on screen: the surface size layout must use, and what happened to the
//! composited scene it was handed. The answer to the second is a
//! [`SubmitVerdict`], which the UI runtime classifies into retry, device-loss and
//! not-shown handling (ADR-0068). The host implements the trait; this crate
//! names no backend, surface or GPU type.

use std::num::NonZeroUsize;

use flui_foundation::{FrameEpoch, PresentationAddress};
use flui_layer::{ScenePublication, TrackTime};

/// What one submitted frame did, as the UI runtime's frame transaction needs to
/// classify it: the behavioral buckets the UI runtime's submit arms distinguish,
/// produced uniformly by every [`FrameSink`].
///
/// The enum is deliberately exhaustive: adding a variant must make the
/// compiler name the UI runtime's one match site (ADR-0068), and that match lives
/// in another crate, where `#[non_exhaustive]` would force a wildcard arm and
/// silently swallow the new variant.
///
/// ```
/// use flui_runtime::sink::SubmitVerdict;
///
/// // Matched from outside this crate with no wildcard arm: this stops
/// // compiling (E0004) if the enum is ever marked `#[non_exhaustive]`.
/// fn arms_a_retry(verdict: SubmitVerdict) -> bool {
///     match verdict {
///         SubmitVerdict::Presented => false,
///         SubmitVerdict::NoPresent => false,
///         SubmitVerdict::NotShown => false,
///         SubmitVerdict::Retry => true,
///         SubmitVerdict::SurfaceStale => true,
///         SubmitVerdict::DeviceLost => true,
///         SubmitVerdict::Failed => true,
///         SubmitVerdict::Refused => false,
///         SubmitVerdict::Skipped => false,
///         SubmitVerdict::Queued => false,
///         SubmitVerdict::QueuedReplacing(_) => false,
///     }
/// }
///
/// assert!(arms_a_retry(SubmitVerdict::SurfaceStale));
/// assert!(!arms_a_retry(SubmitVerdict::Presented));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a host paces or retries from each verdict, and a `_` arm would lose a frame or a retry"
)]
pub enum SubmitVerdict {
    /// The frame rendered and reached `present()`.
    Presented,
    /// The frame rendered successfully but had nothing to present: the
    /// backend reported no damage, so no present paces the next frame and the
    /// caller's no-present fallback pacing applies. The work was genuinely
    /// finished; nothing is left to retry.
    NoPresent,
    /// The frame rendered successfully and then could not be shown: the
    /// backend owed content it had nowhere to put on screen (an occluded
    /// surface, or one its owner had released). No present paces the next frame either, but
    /// unlike [`Self::NoPresent`] the work was CONSUMED and never reached
    /// the screen — so the caller commits nothing (its tree and input regions
    /// wait for a frame that is shown) and retries it by publishing the same
    /// version again (ADR-0304 §7), after the dropped-frame
    /// backoff once a withdrawal outlasts its budget (ADR-0335). The engine's
    /// raster executor draws the same
    /// distinction at the slot boundary with its `PresentOutcome`.
    NotShown,
    /// Rendering was temporarily deferred. Retry on the ordinary paced frame
    /// wake, retaining input epochs; no surface restamp or device rebuild is owed.
    Retry,
    /// The surface this frame was produced against is gone, outdated, or
    /// misconfigured (surface lost, validation failure, or a stale
    /// [`flui_foundation::SurfaceGeneration`] stamp). A retry against the
    /// reconfigured/restamped surface can succeed, so the caller arms one
    /// and retains the frame's input epochs.
    SurfaceStale,
    /// The GPU device was lost. Recovery is the runner's job; the caller
    /// retries the frame after the dropped-frame backoff and retains its input
    /// epochs (ADR-0267).
    DeviceLost,
    /// The frame failed in a way no retry can fix this frame (a generic
    /// render error, or a frame the raster side could not take). Its tree is
    /// still not shown, so the caller paints it again after the dropped-frame
    /// backoff (ADR-0334), unless a frame it queued from that tree or a later
    /// one is pending.
    Failed,
    /// The window cannot show a frame until it changes: its surface or its
    /// size is one the device refuses, or the renderer panicked on this scene
    /// and would panic on its retry too. Nothing is retried and nothing
    /// commits; the window's next change (a size the device takes, a new
    /// surface, a rebuilt device, a rebuild of the tree) asks for the next
    /// frame (ADR-0334 §4).
    Refused,
    /// The host dropped the frame undrawn, by its own choice: an application that turns the
    /// interface from a loop of its own did not draw what it was handed (ADR-0554 §4). The
    /// caller commits nothing and offers the same version again at once, as after
    /// [`Self::NotShown`], but the drop counts toward no withheld streak and no backoff, since
    /// nothing failed. A settlement with this verdict takes its own frame alone: frames queued
    /// before it may still be drawn and wait for their own settlements.
    Skipped,
    /// The sink took the frame and settles it later: the raster side answers with a
    /// [`FrameSettlement`] naming the frame's address and epoch, which the host hands to
    /// `UiRuntime::settle_frame`. Until then the runtime keeps what the frame commits, captured
    /// when it was submitted (ADR-0305 §4). A settlement never carries this verdict.
    Queued,
    /// The sink took the frame in place of the frame stamped with this epoch, which it had
    /// queued and not started: that frame never renders and no settlement names it, so its
    /// record folds now, its input into this frame and its layer reads to a later scene
    /// (ADR-0305 §4). A sink that replaces a queued frame answers this, never
    /// [`SubmitVerdict::Queued`], so the frames a presentation keeps pending stay within what the
    /// sink holds. Otherwise like `Queued`, and a settlement never carries it either.
    QueuedReplacing(FrameEpoch),
}

/// The verdict of a frame a sink answered [`SubmitVerdict::Queued`] or
/// [`SubmitVerdict::QueuedReplacing`], named by the frame's stamp
/// (ADR-0305 §4). The host drains it from the raster side and hands it to
/// `UiRuntime::settle_frame` on the owner thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrameSettlement {
    /// The presentation whose frame settles.
    pub address: PresentationAddress,
    /// The epoch the frame was submitted with.
    pub epoch: FrameEpoch,
    /// What became of the frame: any verdict but [`SubmitVerdict::Queued`] and
    /// [`SubmitVerdict::QueuedReplacing`].
    pub verdict: SubmitVerdict,
    /// Raster counters recorded while rendering the frame, when the backend
    /// produces them.
    pub counters: Option<flui_foundation::RasterCounters>,
    /// What the GPU refused of the frame's work, when it refused any: the
    /// runtime reports it as
    /// [`FrameFailureKind::GpuFault`](crate::frame_failure::FrameFailureKind::GpuFault)
    /// beside what the verdict asks for (ADR-0460 §2).
    pub fault: Option<flui_foundation::GpuFault>,
}

impl FrameSettlement {
    /// The settlement of `address`'s frame stamped `epoch`.
    #[must_use]
    pub const fn new(
        address: PresentationAddress,
        epoch: FrameEpoch,
        verdict: SubmitVerdict,
    ) -> Self {
        Self {
            address,
            epoch,
            verdict,
            counters: None,
            fault: None,
        }
    }

    /// Attaches the raster counters settled with the frame.
    #[must_use]
    pub const fn counters(mut self, counters: Option<flui_foundation::RasterCounters>) -> Self {
        self.counters = counters;
        self
    }

    /// Attaches what the GPU refused of the frame's work.
    #[must_use]
    pub const fn fault(mut self, fault: Option<flui_foundation::GpuFault>) -> Self {
        self.fault = fault;
        self
    }
}

/// What `UiRuntime::settle_frame` did with a [`FrameSettlement`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a settlement either names a pending frame or does not; there is no third answer"
)]
#[must_use = "a stale settlement is a host that drained another frame's answer"]
pub enum SettleOutcome {
    /// The settlement named a pending frame, which committed what its verdict owes.
    Applied,
    /// No pending frame has the settlement's address and epoch (another runtime's, an earlier
    /// life's, one already settled): it was traced and ignored.
    Stale,
}

/// What a sink did with the motion tracks of the scene its window shows, in a frame of the
/// window's ([`FrameSink::draw_tracks`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "either the sink moves the tracks or the window's frames do; there is no third way"
)]
pub enum TracksDrawn {
    /// Nothing: the sink draws them by its own clock, on the cadence each scene states, or
    /// shows none.
    OnCadence,
    /// The window's frames move them.
    InFrame {
        /// What became of the scene the window showed.
        redraw: TracksRedraw,
        /// Whether a track is still on its way, so the window wants a frame at the next
        /// refresh.
        moving: bool,
    },
}

/// What a frame of the window's that moves the tracks did with the scene the window showed
/// ([`TracksDrawn::InFrame`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_enums,
    reason = "the scene is drawn again or not, and a draw is presented or not; there is no fourth way"
)]
pub enum TracksRedraw {
    /// It was not drawn again: the frame's own scene shows the frame's time, every track rests,
    /// or the draw failed, which leaves the tracks where they were.
    NotDrawn,
    /// Its tracks stand at the frame's time, and nothing the window shows moved: the window
    /// presented nothing, so no display paces the next frame.
    Unchanged,
    /// Its tracks stand at the frame's time, and the window presented them there.
    Presented,
}

/// The seam a UI runtime's frame transaction submits through: the surface size
/// layout must use, and the submit itself.
///
/// Implemented by the host: `flui-app`'s raster executor host, and `flui-testing`'s headless
/// sink. Every implementation feeds the
/// same UI runtime-side classification arms via [`SubmitVerdict`], so the
/// retry/telemetry semantics cannot drift between them.
///
/// The trait is object-safe: the UI runtime is generic over its sink today, and
/// will drive it as `&mut dyn FrameSink` through the proposed `Runtime::pump`
/// (ADR-0083).
///
/// # Damage
///
/// A [`ScenePublication`] carries the whole retained scene version and the
/// damage since the version the runtime last heard was shown (ADR-0304 §7).
/// The runtime hears it when `submit` answers [`SubmitVerdict::Presented`] or
/// [`SubmitVerdict::NoPresent`]; any other verdict leaves the damage owed, so
/// the next publication covers this frame's changes too. A sink that keeps an
/// image applies the damage only to an image of the publication's `base` or a
/// later version of the same lineage on a surface of the same size, and draws
/// in full otherwise: `flui_layer::DamageBaseline` holds that rule.
pub trait FrameSink {
    /// Physical surface size in pixels, as layout's root constraints input.
    fn surface_size(&mut self) -> (u32, u32);

    /// How many frames of one presentation this sink may hold unsettled: those it answered
    /// [`SubmitVerdict::Queued`] or [`SubmitVerdict::QueuedReplacing`] and has not settled yet.
    /// While a presentation has this many pending, the runtime produces no frame for it and keeps
    /// its demand until a settlement frees a place (ADR-0305 §5). A sink that settles every frame
    /// in `submit` holds none, so the default of one gates nothing; a threaded raster side holds
    /// two, one rendering and one waiting in its inbox, except one for a compositor-paced
    /// surface, whose next frame waits for the callback the present arms.
    fn in_flight_limit(&mut self) -> NonZeroUsize {
        NonZeroUsize::MIN
    }

    /// Configures the post-composition debug overlays for this presentation's
    /// slot ahead of [`Self::submit`] (ADR-0459 §4). A sink without a raster
    /// slot keeps the default.
    fn set_debug_overlays(&mut self, overlays: flui_foundation::DebugOverlays) {
        let _ = overlays;
    }

    /// Submit one composited scene for rasterization and classify what
    /// happened.
    ///
    /// `epoch` is the frame's place in its UI runtime's sequence, which the
    /// runtime mints for each frame any of its presentations submits, so the
    /// epochs a sink is handed only grow, whichever presentation produced
    /// them: the host stamps the frame with it, so what the frame becomes is
    /// matched to it by stamp, not by being the latest (ADR-0305 §4).
    fn submit(&mut self, epoch: FrameEpoch, publication: ScenePublication) -> SubmitVerdict;

    /// Move the motion tracks of the scene the window shows to `at`, the time of the frame that
    /// is running (ADR-0439 §3). The runtime calls it once in each frame, after the frame's own
    /// scene, if it had one, was submitted. A sink whose raster side has a clock of its own
    /// draws them itself and keeps the default.
    fn draw_tracks(&mut self, at: TrackTime) -> TracksDrawn {
        let _ = at;
        TracksDrawn::OnCadence
    }

    /// Move into `into` the GPU times of the frames this sink was handed, read back since the
    /// last call, each under the epoch its frame was submitted with (ADR-0388). The runtime asks
    /// after each frame it sends and records each time on the clock of the presentation whose
    /// frame it just sent, so a sink serves one presentation: a time for a frame of another
    /// presentation finds no snapshot there. A time usually arrives a frame or two after its
    /// frame. A sink whose device cannot time frames, or that renders no GPU frames, keeps the
    /// default, which moves nothing.
    fn take_gpu_times(&mut self, into: &mut Vec<flui_foundation::GpuFrameTime>) {
        let _ = into;
    }

    /// Whether the sink keeps, from the next [`Self::submit`] on, when each step of a frame's
    /// raster ran and when each of its GPU passes did, for [`Self::take_frame_timings`]. The
    /// runtime says so before each frame it sends: `true` while a perf span of the window holds a
    /// time line (ADR-0603 §3). A sink that times neither keeps the default.
    fn keep_frame_timings(&mut self, keep: bool) {
        let _ = keep;
    }

    /// Move into `into` the timings of the frames this sink was handed, kept since the last
    /// call, each under the epoch its frame was submitted with. The runtime asks after each
    /// frame it sends while [`Self::keep_frame_timings`] was told `true`, so the timings of a
    /// window's last frame wait for its next one. A frame's steps come with or after its
    /// verdict, its passes a frame or two later, and a frame redrawn at a tick of its motion
    /// tracks has a second set under the same epoch.
    fn take_frame_timings(&mut self, into: &mut Vec<flui_foundation::FrameTiming>) {
        let _ = into;
    }

    /// Take the raster counters of the frame this sink just answered inline in
    /// [`Self::submit`], when the sink renders synchronously on a raster
    /// backend that records them. Queued frames carry their counters on their
    /// [`FrameSettlement`] instead.
    fn take_raster_counters(&mut self) -> Option<flui_foundation::RasterCounters> {
        None
    }

    /// Take what the GPU refused of the frame this sink just answered inline
    /// in [`Self::submit`], when it refused any. Queued frames carry it on
    /// their [`FrameSettlement`] instead. A sink that reaches no GPU keeps the
    /// default.
    fn take_gpu_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        None
    }
}
