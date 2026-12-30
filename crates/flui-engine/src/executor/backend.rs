//! The executor's GPU-free seam (ADR-0305 §11).

use std::time::Duration;

use flui_foundation::{
    DebugOverlays, FrameStamp, FrameTiming, PresentGrant, SwapMode,
    geometry::{DeviceRect, DeviceSize},
    memory::MemoryPressureLevel,
    panic::CaughtPanic,
};
use flui_layer::{DamageRegion, Scene, TextureUpdates};
use flui_platform::{DisplayColor, SettledFrames, SubpixelOrder};

use super::{
    GpuFrameTime, ScopeEvent, SlotFrameWaker, SlotId,
    command::{SlotConfig, SlotTarget},
    snapshot::{SnapshotAnswer, SnapshotOutcome, SnapshotRefusal, SnapshotTicket, SnapshotWaker},
};
use crate::{
    FrameLatency, PendingSurface,
    device::{DeviceReport, DeviceRequestId, DeviceWaker, GpuDevice},
    error::{DeviceRequestRefusal, Error, Result},
    executor::{FontReset, PresentOutcome, RedrawOwed},
};

/// What the raster executor drives: the slots of one GPU context, or a
/// testing stand-in that needs no GPU.
///
/// Every method names the slot it acts on. The executor calls them one at a
/// time on its one mutator, so an implementation shares its caches between
/// slots without a lock. It is not `Send`: only a threaded placement asks
/// for that.
pub trait RasterBackend {
    /// Give `slot` its target, configured as `config` asks.
    ///
    /// # Errors
    /// The target cannot be made (an over-limit size, a format the backend
    /// does not render, a surface the adapter cannot present to); the slot is
    /// refused.
    fn attach(&mut self, slot: SlotId, target: SlotTarget, config: SlotConfig) -> Result<()>;

    /// Give `slot` a target of `size`, a size of positive sides.
    ///
    /// # Errors
    /// The target cannot be made at `size`; the slot keeps its target. The
    /// executor keeps the size pending and retries it on its next turn,
    /// except a size past the device's limit
    /// ([`Error::InvalidTargetSize`]), which it holds until the owner sends
    /// another.
    fn resize(&mut self, slot: SlotId, size: DeviceSize) -> Result<()>;

    /// Drop the surface of window slot `slot`; its frames render nothing
    /// until a [`restore`](Self::restore). Nothing for an offscreen slot.
    fn release(&mut self, slot: SlotId);

    /// Give window slot `slot` a new surface, configured at its size.
    ///
    /// # Errors
    /// [`Error::InvalidTargetSize`]
    /// when the slot's size is over the device's limit: the surface is kept,
    /// unconfigured, until a resize fits. Any other error: the surface cannot
    /// be used (the adapter cannot present to it, it cannot be configured),
    /// and the slot stays released.
    fn restore(&mut self, slot: SlotId, surface: PendingSurface) -> Result<()>;

    /// Window slot `slot`'s display now reports `color`.
    ///
    /// # Errors
    /// The surface offers no configuration for it; it keeps its old one.
    fn set_display_color(&mut self, slot: SlotId, color: DisplayColor) -> Result<()>;

    /// The stripes of window slot `slot`'s pixels stand in `order` from now on, for its text to
    /// take; `None` for grayscale text (ADR-0528 §4). A change owes the slot a full frame.
    fn set_subpixels(&mut self, slot: SlotId, order: Option<SubpixelOrder>);

    /// Window slot `slot`'s swapchain holds `latency` frames from now on.
    fn set_frame_latency(&mut self, slot: SlotId, latency: FrameLatency);

    /// Window slot `slot`'s frames reach the screen as `mode` asks from now
    /// on, resolved against what its surface offers (ADR-0462 §1).
    fn set_swap_mode(&mut self, slot: SlotId, mode: SwapMode);

    /// Draw `overlays` after composition on `slot` from now on, owing the slot
    /// a frame when the flags change (ADR-0459 §4).
    ///
    /// # Errors
    /// [`Error::Unsupported`] when the backend draws no pixels;
    /// [`Error::InvalidRenderTarget`] when `slot` is not attached.
    fn set_debug_overlays(&mut self, slot: SlotId, overlays: DebugOverlays) -> Result<()>;

    /// What window slot `slot`'s frames present with now: the mode asked for
    /// and the mode its surface is configured with (ADR-0462 §3). `None` for
    /// an offscreen slot and a window slot holding no configured surface; a
    /// backend without surfaces answers `None` for every slot.
    fn present_grant(&self, slot: SlotId) -> Option<PresentGrant> {
        let _ = slot;
        None
    }

    /// What the image `slot` presented last lacks that a draw of the same scene may have
    /// (ADR-0511 §2, ADR-0540 §2). The executor reads it after each draw that presented.
    /// `None` for a backend that leaves nothing out, which the default answers.
    fn owes_redraw(&self, slot: SlotId) -> Option<RedrawOwed> {
        let _ = slot;
        None
    }

    /// The first panic a draw of one of `slot`'s frames left a display list or an effect layer
    /// out for and answered all the same (ADR-0540 §5), taken once. The executor asks after
    /// each draw of a frame, whatever it answered, and holds it for the owner. `None` for a
    /// backend that leaves nothing out, which the default answers.
    fn take_left_out_panic(&mut self, slot: SlotId) -> Option<CaughtPanic> {
        let _ = slot;
        None
    }

    /// Window slot `slot`'s visibility changed; a hidden slot releases its
    /// retained targets until shown again.
    fn set_visibility(&mut self, slot: SlotId, visibility: super::SlotVisibility) {
        let _ = (slot, visibility);
    }

    /// Apply `updates` to `slot`'s external textures before its next frame:
    /// keep each frame as its texture's newest image, uploaded when the
    /// slot next draws, and release each retired texture. The textures are
    /// the slot's own, since a presentation mints its texture ids alone, and
    /// outlive a device rebuild; a detach drops them.
    ///
    /// # Errors
    /// The first frame refused (an empty image, one past the device's
    /// texture limit); the texture keeps its previous image, and every
    /// other frame and retirement is still applied.
    fn apply_textures(&mut self, slot: SlotId, updates: TextureUpdates) -> Result<()>;

    /// Render `scene`, the frame `frame` stamps, into `slot`, repainting at
    /// least `damage`, with each track of the scene at its value at `at` (ADR-0439 §3);
    /// [`TrackTime::REST`](flui_layer::TrackTime::REST) draws every track at rest. `damage` is
    /// what the scene changed; what its tracks moved since the slot's last draw is the
    /// backend's to repaint too, since it holds that image
    /// ([`SceneVersion::track_damage`](flui_layer::SceneVersion::track_damage), ADR-0530 §3).
    /// A window slot hands `frame` to its surface target with the present
    /// ([`SurfaceTarget::pre_present_notify`](flui_platform::SurfaceTarget::pre_present_notify)),
    /// so the window's report of the frame shown names it.
    ///
    /// # Errors
    /// The frame's render, submission or present error, which the executor
    /// classifies into the frame's verdict. A frame whose work the device
    /// refused answers [`Error::Gpu`], once the backend has reset what the
    /// frame drew with (ADR-0460 §2).
    fn render(
        &mut self,
        slot: SlotId,
        frame: FrameStamp,
        scene: &Scene,
        damage: DamageRegion,
        at: flui_layer::TrackTime,
    ) -> Result<PresentOutcome>;

    /// Render `scene`, which the caller lends for this call alone, into
    /// window slot `slot` in full, with the fonts it carries: the development
    /// reload plugin's scene, drawn outside the slot's frames. `font_reset`
    /// selects whether to drop fonts an earlier lent scene registered.
    ///
    /// # Errors
    /// As [`render`](Self::render).
    fn render_immediate(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        font_reset: FontReset,
    ) -> Result<PresentOutcome>;

    /// Take `slot` down; a slot the backend does not hold is ignored.
    fn detach(&mut self, slot: SlotId);

    /// The newest image of each external texture `slot` keeps, shared rather
    /// than copied: what the owner gives the slot it attaches for the same
    /// presentation on the backend that replaces this one (the web, whose
    /// owner replaces a lost context, ADR-0305 §8). Empty for a slot the
    /// backend does not hold.
    fn kept_textures(&self, slot: SlotId) -> TextureUpdates;

    /// Bounds the engine's cache and transient GPU memory at `budget` bytes;
    /// `None` derives the bound from the shown windows and the kind of the device
    /// (ADR-0461 §3).
    fn set_memory_budget(&mut self, budget: Option<u64>) {
        let _ = budget;
    }

    /// Give back memory the next frames can rebuild.
    fn reclaim(&mut self, level: MemoryPressureLevel);

    /// Give back the transient pools (idle layer targets, vertex and uniform
    /// buffers, scratch, a 3D scene's attachments) and keep what a 2D frame
    /// would have to rebuild: recordings, glyphs, pipelines, image textures.
    /// The next frame refills the pools and re-records nothing. The executor
    /// asks it once no slot has drawn for a while, so a window that stays shown
    /// and draws nothing does not hold the pools until a memory-pressure notice.
    /// Each shown window keeps its single retained image (ADR-0464 §1).
    fn reclaim_transient(&mut self);

    /// Whether the device is lost: every frame fails
    /// [`Error::DeviceLost`] until a requested device is installed
    /// ([`install_requested_device`](Self::install_requested_device)).
    fn is_device_lost(&self) -> bool;

    /// Treat the device as lost from now on, so
    /// [`is_device_lost`](Self::is_device_lost) answers `true` until a
    /// replacement is installed. The executor calls it when a frame settles
    /// [`FrameStatus::DeviceLost`](super::FrameStatus::DeviceLost): an error
    /// that names a lost device and that no device callback reported, or the
    /// third frame in a row whose work the device refused (ADR-0460 §2).
    fn lose_device(&mut self);

    /// The GPU fault a frame raised before it unwound, taken once: the
    /// executor asks after a render that panicked, and the fault, not the
    /// panic, decides the frame's status (ADR-0460 §1). `None` for a frame
    /// that raised none, and for a backend that keeps no record of the
    /// device's errors, which the default answers.
    fn take_unwound_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        None
    }

    /// The device the backend draws on now, which the executor publishes
    /// for the host ([`DeviceReportReader`](super::DeviceReportReader)) each
    /// time the device's health moves. `None` while the device is lost, and
    /// for a backend that draws on no GPU device of its own.
    fn device_report(&self) -> Option<DeviceReport> {
        None
    }

    /// Start asking for a new device on the instance every surface was made
    /// on, off the executor's thread, under `request_id` (ADR-0305 §8). The
    /// executor calls it only while [`is_device_lost`](Self::is_device_lost)
    /// answers `true`, paced by the context's backoff, and only while it
    /// waits for no other request: a request under an earlier ID is
    /// dropped. Once the answer can be installed, the backend calls
    /// `waker`, from whichever thread answered.
    ///
    /// # Errors
    /// No request could start (no adapter presents to the slots' surfaces,
    /// the operating system refused the worker): the attempt failed.
    fn request_device(&mut self, request_id: DeviceRequestId, waker: DeviceWaker) -> Result<()>;

    /// Install the device the request under `request_id` answered, keeping every
    /// slot's target, and configure each slot on it again; `None` while the
    /// request is still asking. An answer under another ID is dropped.
    ///
    /// Answers the slots the new device cannot serve, each with why: a window
    /// whose surface was dropped or failed to configure, for which the owner
    /// sends another in a
    /// [`RasterCommand::Restore`](super::RasterCommand::Restore), or a slot over
    /// the new device's size limit, which waits for a size that fits.
    ///
    /// # Errors
    /// The request answered no device, or no request under `request_id` is held:
    /// the device stays lost.
    fn install_requested_device(
        &mut self,
        request_id: DeviceRequestId,
    ) -> Option<Result<Vec<(SlotId, Error)>>>;

    /// Adopt `device`, which the owner's probe answered in an instance of
    /// its own, in place of a device whose rebuilds were given up, and
    /// configure each slot on it as
    /// [`install_requested_device`](Self::install_requested_device) does
    /// (ADR-0305 §8). Every window slot's surface was made on the
    /// instance this replaces and is dropped: the owner sends each window
    /// another, made with the probe's factory, in a
    /// [`RasterCommand::Restore`](super::RasterCommand::Restore).
    ///
    /// Answers the slots the new device cannot serve otherwise, each with why.
    fn adopt_device(&mut self, device: GpuDevice) -> Vec<(SlotId, Error)>;

    /// Why no [`request_device`](Self::request_device) can be answered
    /// where the executor runs; `None` where one can. A refusing one (the web, whose device
    /// request is a future the owner spawns, or a device the application lent) is given up at the
    /// first due attempt instead of walking the backoff.
    fn device_request_refusal(&self) -> Option<DeviceRequestRefusal>;

    /// A frame the owner sent `slot` settles without a present, since nothing in it had
    /// changed ([`SettledFrames::Unchanged`]), or it was occluded, hidden, stale or refused
    /// ([`SettledFrames::Undrawn`]): the backend tells a window slot's surface target
    /// ([`SurfaceTarget::frames_settled_notify`](flui_platform::SurfaceTarget::frames_settled_notify))
    /// before the settlement wakes the window. A tick of the slot's tracks is
    /// not such a frame: the owner's frame may still be on its way.
    fn frame_not_presented(&mut self, slot: SlotId, settled: SettledFrames);

    /// Whether a tick of `slot`'s tracks may be drawn now, one every `interval`: a
    /// window slot's surface target answers
    /// ([`SurfaceTarget::tick_has_room`](flui_platform::SurfaceTarget::tick_has_room)),
    /// and any other slot has room. An executor on a thread of its own asks before
    /// each tick but the one the tracks settle at (ADR-0439 §3).
    fn tick_has_room(&mut self, slot: SlotId, interval: Duration) -> bool;

    /// The tick of `slot`'s tracks that had room ends without a present, which the
    /// backend tells a window slot's surface target
    /// ([`SurfaceTarget::tick_settled_notify`](flui_platform::SurfaceTarget::tick_settled_notify)).
    fn tick_not_presented(&mut self, slot: SlotId);

    /// The oldest GPU time of `slot`'s frames that was read back and not
    /// taken yet; `None` once none is left, or for a backend that times
    /// nothing (ADR-0388). The executor takes them after each frame of the
    /// slot and hands them to the owner.
    fn take_gpu_time(&mut self, slot: SlotId) -> Option<GpuFrameTime>;

    /// Keep the time line of `slot`'s frames from the next one on, or stop: when each step ran on the CPU
    /// and each pass on the GPU ([`Self::take_timing`]). A frame nobody asked it of keeps none. A backend
    /// that draws no pixels keeps the default, which does nothing.
    fn time_frames(&mut self, slot: SlotId, asked: bool) {
        let _ = (slot, asked);
    }

    /// A part of the time lines of `slot`'s frames that nobody took yet, the steps of its last frame before
    /// the passes of earlier ones; `None` once none is
    /// left, or while [`Self::time_frames`] is off.
    fn take_timing(&mut self, slot: SlotId) -> Option<FrameTiming> {
        let _ = slot;
        None
    }

    /// Counters from the last rendered frame of `slot`, if the backend records them.
    fn take_last_counters(
        &mut self,
        slot: SlotId,
    ) -> Option<crate::frame::protocol::RasterCounters> {
        let _ = slot;
        None
    }

    /// A turn of the executor begins, which may draw several slots: what any
    /// of them uses from now on is one draw newer than what the turns before
    /// used, so a cache entry ages by the turns that drew, not by the number
    /// of windows (ADR-0461).
    fn begin_turn(&mut self) {}

    /// The turn begun by [`Self::begin_turn`] ended, after every slot of it
    /// drew: the memory ledger's one pass runs now, so no window's frame
    /// evicts what a window drawn later in the same turn uses (ADR-0461).
    fn end_turn(&mut self) {}

    /// Register `draws`' fragment program so its pipelines are compiled ahead
    /// of the frames and retained across memory trims and device rebuilds
    /// (ADR-0456 §1).
    ///
    /// # Errors
    /// [`Error::InvalidFragmentShader`] when shader validation or device
    /// binding limits reject the program, or
    /// [`Error::RegisteredProgramLimit`] when
    /// [`MAX_REGISTERED_PROGRAMS`](crate::MAX_REGISTERED_PROGRAMS) other
    /// programs are already registered.
    fn register_fragment_program(&mut self, draws: crate::ProgramDraws) -> Result<()> {
        let _ = draws;
        Ok(())
    }

    /// Drop `program`'s registration and the pipelines it kept (ADR-0456 §1).
    fn unregister_fragment_program(&mut self, program: &flui_painting::paint::FragmentProgram) {
        let _ = program;
    }

    /// Install `waker` on `slot`: an asynchronous GPU error scope that
    /// resolves with a fault after its frame settled calls it so the executor
    /// turns and applies the fault (browser WebGPU, ADR-0460 §1).
    fn set_slot_waker(&mut self, slot: SlotId, waker: SlotFrameWaker) {
        let _ = (slot, waker);
    }

    /// Whether `slot` has asynchronous GPU error scopes still awaiting
    /// resolution or ready to drain (ADR-0460 §1): while true, an optimistic
    /// [`PresentOutcome::Presented`] does not clear the slot's fault streak
    /// until [`Self::poll_scope_event`] yields [`ScopeEvent::CleanPresented`].
    fn has_pending_frame_errors(&self, slot: SlotId) -> bool {
        let _ = slot;
        false
    }

    /// The oldest resolved asynchronous error-scope event of `slot`'s frames
    /// not taken yet (ADR-0460 §1); `None` once none is ready, or for a
    /// backend whose errors arrive synchronously.
    fn poll_scope_event(&mut self, slot: SlotId) -> Option<ScopeEvent> {
        let _ = slot;
        None
    }

    /// Reset `slot`'s retained state and the shared painter after a late
    /// error-scope answer reported `fault` for an already settled frame
    /// (ADR-0460 §1, §2).
    fn apply_late_fault(&mut self, slot: SlotId, fault: flui_foundation::GpuFault) {
        let _ = (slot, fault);
    }

    /// Force the next rendered frame of `slot` to draw in full into its
    /// retained image and mark it valid (ADR-0472 §2).
    fn keep_next_image(&mut self, slot: SlotId) {
        let _ = slot;
    }

    /// Start a standalone copy of `slot`'s retained working image for `ticket`
    /// without drawing a frame (ADR-0472 §2, §3).
    ///
    /// Returns `Some(answer)` when the request is answered immediately (for
    /// example `NoImage`, `TooLarge`, `DeviceLost`, or a scripted backend), or
    /// `None` when a non-blocking `map_async` is in flight and will ring
    /// `wake` upon completion.
    fn start_snapshot(
        &mut self,
        slot: SlotId,
        ticket: SnapshotTicket,
        region: Option<DeviceRect>,
        now: web_time::Instant,
        wake: SnapshotWaker,
    ) -> Option<SnapshotAnswer> {
        let _ = (slot, ticket, region, now, wake);
        Some(SnapshotAnswer::Refused(SnapshotRefusal::NoImage))
    }

    /// Poll pending snapshot buffer maps without blocking, unpacking completed
    /// rows into `into` and timing out maps past `SNAPSHOT_MAP_DEADLINE` at
    /// `now` (ADR-0472 §3). Returns `true` while at least one map remains
    /// pending.
    fn poll_snapshots(
        &mut self,
        now: web_time::Instant,
        into: &mut Vec<(SlotId, SnapshotOutcome)>,
    ) -> bool {
        let _ = (now, into);
        false
    }

    /// Whether any snapshot buffer map is currently pending on this backend
    /// (ADR-0472 §3).
    fn has_pending_snapshots(&self) -> bool {
        false
    }
}

/// A boxed backend is one, so a host that picks its backend at run time (a
/// GPU context, or a testing stand-in) keeps one executor type.
impl<B: RasterBackend + ?Sized> RasterBackend for Box<B> {
    fn attach(&mut self, slot: SlotId, target: SlotTarget, config: SlotConfig) -> Result<()> {
        (**self).attach(slot, target, config)
    }

    fn resize(&mut self, slot: SlotId, size: DeviceSize) -> Result<()> {
        (**self).resize(slot, size)
    }

    fn release(&mut self, slot: SlotId) {
        (**self).release(slot);
    }

    fn restore(&mut self, slot: SlotId, surface: PendingSurface) -> Result<()> {
        (**self).restore(slot, surface)
    }

    fn set_display_color(&mut self, slot: SlotId, color: DisplayColor) -> Result<()> {
        (**self).set_display_color(slot, color)
    }

    fn set_subpixels(&mut self, slot: SlotId, order: Option<SubpixelOrder>) {
        (**self).set_subpixels(slot, order);
    }

    fn set_frame_latency(&mut self, slot: SlotId, latency: FrameLatency) {
        (**self).set_frame_latency(slot, latency);
    }

    fn set_swap_mode(&mut self, slot: SlotId, mode: SwapMode) {
        (**self).set_swap_mode(slot, mode);
    }

    fn set_debug_overlays(&mut self, slot: SlotId, overlays: DebugOverlays) -> Result<()> {
        (**self).set_debug_overlays(slot, overlays)
    }

    fn present_grant(&self, slot: SlotId) -> Option<PresentGrant> {
        (**self).present_grant(slot)
    }

    fn owes_redraw(&self, slot: SlotId) -> Option<RedrawOwed> {
        (**self).owes_redraw(slot)
    }

    fn take_left_out_panic(&mut self, slot: SlotId) -> Option<CaughtPanic> {
        (**self).take_left_out_panic(slot)
    }

    fn set_visibility(&mut self, slot: SlotId, visibility: super::SlotVisibility) {
        (**self).set_visibility(slot, visibility);
    }

    fn apply_textures(&mut self, slot: SlotId, updates: TextureUpdates) -> Result<()> {
        (**self).apply_textures(slot, updates)
    }

    fn render(
        &mut self,
        slot: SlotId,
        frame: FrameStamp,
        scene: &Scene,
        damage: DamageRegion,
        at: flui_layer::TrackTime,
    ) -> Result<PresentOutcome> {
        (**self).render(slot, frame, scene, damage, at)
    }

    fn render_immediate(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        font_reset: FontReset,
    ) -> Result<PresentOutcome> {
        (**self).render_immediate(slot, scene, font_reset)
    }

    fn detach(&mut self, slot: SlotId) {
        (**self).detach(slot);
    }

    fn kept_textures(&self, slot: SlotId) -> TextureUpdates {
        (**self).kept_textures(slot)
    }

    fn set_memory_budget(&mut self, budget: Option<u64>) {
        (**self).set_memory_budget(budget);
    }

    fn reclaim(&mut self, level: MemoryPressureLevel) {
        (**self).reclaim(level);
    }

    fn reclaim_transient(&mut self) {
        (**self).reclaim_transient();
    }

    fn is_device_lost(&self) -> bool {
        (**self).is_device_lost()
    }

    fn lose_device(&mut self) {
        (**self).lose_device();
    }

    fn take_unwound_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        (**self).take_unwound_fault()
    }

    fn device_report(&self) -> Option<DeviceReport> {
        (**self).device_report()
    }

    fn request_device(&mut self, request_id: DeviceRequestId, waker: DeviceWaker) -> Result<()> {
        (**self).request_device(request_id, waker)
    }

    fn install_requested_device(
        &mut self,
        request_id: DeviceRequestId,
    ) -> Option<Result<Vec<(SlotId, Error)>>> {
        (**self).install_requested_device(request_id)
    }

    fn adopt_device(&mut self, device: GpuDevice) -> Vec<(SlotId, Error)> {
        (**self).adopt_device(device)
    }

    fn device_request_refusal(&self) -> Option<DeviceRequestRefusal> {
        (**self).device_request_refusal()
    }
    fn frame_not_presented(&mut self, slot: SlotId, settled: SettledFrames) {
        (**self).frame_not_presented(slot, settled);
    }

    fn tick_has_room(&mut self, slot: SlotId, interval: Duration) -> bool {
        (**self).tick_has_room(slot, interval)
    }

    fn tick_not_presented(&mut self, slot: SlotId) {
        (**self).tick_not_presented(slot);
    }

    fn take_gpu_time(&mut self, slot: SlotId) -> Option<GpuFrameTime> {
        (**self).take_gpu_time(slot)
    }

    fn time_frames(&mut self, slot: SlotId, asked: bool) {
        (**self).time_frames(slot, asked);
    }

    fn take_timing(&mut self, slot: SlotId) -> Option<FrameTiming> {
        (**self).take_timing(slot)
    }

    fn take_last_counters(
        &mut self,
        slot: SlotId,
    ) -> Option<crate::frame::protocol::RasterCounters> {
        (**self).take_last_counters(slot)
    }

    fn begin_turn(&mut self) {
        (**self).begin_turn();
    }

    fn end_turn(&mut self) {
        (**self).end_turn();
    }

    fn register_fragment_program(&mut self, draws: crate::ProgramDraws) -> Result<()> {
        (**self).register_fragment_program(draws)
    }

    fn unregister_fragment_program(&mut self, program: &flui_painting::paint::FragmentProgram) {
        (**self).unregister_fragment_program(program);
    }

    fn set_slot_waker(&mut self, slot: SlotId, waker: SlotFrameWaker) {
        (**self).set_slot_waker(slot, waker);
    }

    fn has_pending_frame_errors(&self, slot: SlotId) -> bool {
        (**self).has_pending_frame_errors(slot)
    }

    fn poll_scope_event(&mut self, slot: SlotId) -> Option<ScopeEvent> {
        (**self).poll_scope_event(slot)
    }

    fn apply_late_fault(&mut self, slot: SlotId, fault: flui_foundation::GpuFault) {
        (**self).apply_late_fault(slot, fault);
    }

    fn keep_next_image(&mut self, slot: SlotId) {
        (**self).keep_next_image(slot);
    }

    fn start_snapshot(
        &mut self,
        slot: SlotId,
        ticket: SnapshotTicket,
        region: Option<DeviceRect>,
        now: web_time::Instant,
        wake: SnapshotWaker,
    ) -> Option<SnapshotAnswer> {
        (**self).start_snapshot(slot, ticket, region, now, wake)
    }

    fn poll_snapshots(
        &mut self,
        now: web_time::Instant,
        into: &mut Vec<(SlotId, SnapshotOutcome)>,
    ) -> bool {
        (**self).poll_snapshots(now, into)
    }

    fn has_pending_snapshots(&self) -> bool {
        (**self).has_pending_snapshots()
    }
}
