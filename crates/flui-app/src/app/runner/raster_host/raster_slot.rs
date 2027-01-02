//! A window's frame driver's view of its slot: the sink of one frame, the
//! thread's settlements and the device's health reported to its UI runtime.

use std::num::NonZeroUsize;

use web_time::Instant;

#[cfg(not(target_arch = "wasm32"))]
use super::super::frame_pacing::WakeAction;
use super::BeforeFrame;

use super::shared_host::SharedRasterHost;
use super::slot_surface::SurfaceWants;

use flui_engine::{RasterPlacement, device::DeviceHealth, executor::SlotVisibility};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{FrameEpoch, PresentationAddress};
use flui_layer::{ScenePublication, TrackTime};
use flui_platform::DisplayColor;
use flui_runtime::pump::SampledClock;
use flui_runtime::sink::{FrameSink, SubmitVerdict, TracksDrawn, TracksRedraw};

/// One frame's sink: the window's size measured once at frame start, and the
/// host it submits through.
pub(crate) struct SlotFrame {
    host: SharedRasterHost,
    address: PresentationAddress,
    surface: (u32, u32),
}

impl SlotFrame {
    /// The sink for one frame of `address`, measured at `surface`.
    pub(crate) fn new(
        host: SharedRasterHost,
        address: PresentationAddress,
        surface: (u32, u32),
    ) -> Self {
        Self {
            host,
            address,
            surface,
        }
    }
}

impl FrameSink for SlotFrame {
    fn surface_size(&mut self) -> (u32, u32) {
        self.surface
    }

    fn in_flight_limit(&mut self) -> NonZeroUsize {
        // The slot's limit, fixed at its attach (ADR-0305 §5). A frame
        // dispatched while the host is turning reads the least: its submit
        // is answered `Retry`, so the host holds nothing of it.
        let address = self.address;
        self.host
            .try_read(|host| host.in_flight_limit(address))
            .unwrap_or(NonZeroUsize::MIN)
    }

    fn submit(&mut self, epoch: FrameEpoch, publication: ScenePublication) -> SubmitVerdict {
        // A frame dispatched while the host is turning (a platform callback
        // re-entering from the GPU work) keeps its work for the next wake.
        self.host
            .try_with(|host| host.submit(self.address, self.surface, epoch, publication))
            .unwrap_or(SubmitVerdict::Retry)
    }

    fn draw_tracks(&mut self, at: TrackTime) -> TracksDrawn {
        if self.host.placement == RasterPlacement::Threaded {
            return TracksDrawn::OnCadence;
        }
        // A frame dispatched while the host is turning leaves its tracks to the next one.
        self.host
            .try_with(|host| host.draw_tracks(self.address, at))
            .unwrap_or(TracksDrawn::InFrame {
                redraw: TracksRedraw::NotDrawn,
                moving: true,
            })
    }

    fn set_debug_overlays(&mut self, overlays: flui_foundation::DebugOverlays) {
        let address = self.address;
        let _synced = self
            .host
            .try_with(|host| host.follow_debug_overlays(address, overlays));
    }

    fn take_gpu_times(&mut self, into: &mut Vec<flui_foundation::GpuFrameTime>) {
        // A host that is turning keeps them: the executor holds the times
        // until a later frame of the window takes them.
        let address = self.address;
        let _taken = self
            .host
            .try_read(|host| host.drain_gpu_times(address, into));
    }

    fn keep_frame_timings(&mut self, keep: bool) {
        // A host that is turning is told with the next frame.
        let address = self.address;
        let _told = self
            .host
            .try_with(|host| host.follow_time_line(address, keep));
    }

    fn take_frame_timings(&mut self, into: &mut Vec<flui_foundation::FrameTiming>) -> u64 {
        // A host that is turning keeps them for a later frame of the window.
        let address = self.address;
        self.host
            .try_read(|host| host.drain_timings(address, into))
            .unwrap_or(0)
    }

    fn take_raster_counters(&mut self) -> Option<flui_foundation::RasterCounters> {
        let address = self.address;
        self.host
            .try_with(|host| host.take_last_counters(address))
            .flatten()
    }

    fn take_gpu_fault(&mut self) -> Option<flui_foundation::GpuFault> {
        let address = self.address;
        self.host
            .try_with(|host| host.take_last_fault(address))
            .flatten()
    }
}

/// What a window's frames a raster thread finished became, as
/// [`RasterSlot::settle`] answers it.
#[cfg_attr(
    all(
        any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
        not(all(test, feature = "testing"))
    ),
    expect(dead_code, reason = "only the desktop loop turns a raster thread")
)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThreadSettled {
    /// No frame of the window settled.
    Nothing,
    /// One presented: the first reveals the window, and the pacing fallback
    /// stands down.
    Presented,
    /// Frames settled and none presented (refused, retried, failed, not
    /// shown): the wake counts toward the first reveal's fallback as a wake
    /// whose own frame presented nothing does.
    NotPresented,
}

impl ThreadSettled {
    /// Fold in one more of the window's frames, `shown` when it presented.
    fn and(self, shown: bool) -> Self {
        if shown || self == Self::Presented {
            Self::Presented
        } else {
            Self::NotPresented
        }
    }
}

/// One window's slot as its frame driver holds it: the host, the window's
/// address on it, the size the platform last announced, and the device's
/// health as the window last reported it to its UI runtime, and whether it
/// reported the executor dead.
pub(crate) struct RasterSlot {
    pub(crate) host: SharedRasterHost,
    pub(crate) address: PresentationAddress,
    pub(crate) size: (u32, u32),
    pub(crate) device: DeviceHealth,
    /// Whether the window told its UI runtime that the executor died
    /// (ADR-0305 §9): terminal, so no device health is reported after it
    /// and no rebuild the application asks for reaches the executor.
    pub(crate) renderer_dead: bool,
}

impl RasterSlot {
    /// The sink of one frame, measured now.
    pub(crate) fn frame(&self) -> SlotFrame {
        SlotFrame::new(self.host.clone(), self.address, self.size)
    }

    /// Whether the window's frames are paced by the refresh deadline: its
    /// surface is paced by the display and its last frame presented in a mode
    /// whose present does not wait (ADR-0462 §2).
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn paces_by_refresh(&self) -> bool {
        self.host.paces_by_refresh(self.address)
    }

    /// Report the panics of the window's frames since the last report
    /// ([`RasterHost::take_frame_panics`](super::RasterHost::take_frame_panics))
    /// to `ui_runtime`, which hands it to the application's frame-failure
    /// handler, then resume a panic of the work that met the host busy (a
    /// closed window's detach), which no window's handler owns. Run at the
    /// end of a wake, with no borrow of the host held: the handler is not
    /// ours.
    pub(crate) fn report_frame_panic(&self, ui_runtime: &crate::app::ui_runtime::UiRuntime) {
        let address = self.address;
        let mut caught = FirstPanic::new();
        let panics = self
            .host
            .try_with(|host| host.take_frame_panics(address))
            .unwrap_or_default();
        for payload in panics.into_iter().flatten() {
            let _reported = caught.contain(|| {
                ui_runtime.report_contained_panic(address, payload.payload(), payload.location());
            });
            drop(payload);
        }
        caught.absorb(self.host.take_deferred_panic());
        caught.resume();
    }

    /// Hand `ui_runtime` what a raster thread settled of the window's frames
    /// (`UiRuntime::settle_frame`), with no borrow of the host held. Run
    /// first in every wake of the window, whatever the wake goes on to do,
    /// so a frame the thread finished frees its place before the wake's gate
    /// reads it. Answers what the window's frames became, for its pacing and
    /// its first reveal, and the first panic of the code the settlements
    /// ran, which the window's wake resumes once the rest of it ran: it is
    /// this window's, and no other window's wake reports it. An inline
    /// executor leaves nothing to settle here.
    #[cfg_attr(
        all(
            any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
            not(all(test, feature = "testing"))
        ),
        expect(dead_code, reason = "only the desktop loop turns a raster thread")
    )]
    pub(crate) fn settle(
        &mut self,
        ui_runtime: &mut crate::app::ui_runtime::UiRuntime,
    ) -> (ThreadSettled, FirstPanic) {
        let (late_settled, mut caught) = self.settle_late_faults(ui_runtime);
        if self.host.placement == RasterPlacement::Inline {
            let address = self.address;
            let _drained = self.host.try_with(|host| host.drain_snapshots(address));
            let settled = if late_settled {
                ThreadSettled::NotPresented
            } else {
                ThreadSettled::Nothing
            };
            return (settled, caught);
        }
        let address = self.address;
        let _settled = self
            .host
            .try_with(|host| host.settle_popups(address, crate::app::runner::run_now()));
        let mut drained = self
            .host
            .settled
            .try_borrow_mut()
            .map_or_else(|_| Vec::new(), |mut scratch| std::mem::take(&mut *scratch));
        drained.clear();
        let _drained = self
            .host
            .try_with(|host| host.drain_settled(address, &mut drained));
        // Every settlement reaches the runtime whatever an earlier one ran
        // into: a frame left unsettled holds its place for good.
        let mut settled = if late_settled {
            ThreadSettled::NotPresented
        } else {
            ThreadSettled::Nothing
        };
        for settlement in drained.drain(..) {
            let shown = settlement.verdict == SubmitVerdict::Presented;
            let answer = caught.contain(|| ui_runtime.settle_frame(settlement));
            // A settlement the runtime held no frame for is another life's.
            // One whose settling panicked is still this window's frame, and
            // a presented one is on the window's screen: it reveals the
            // window while its panic resumes at the end of the wake.
            if matches!(answer, Some(flui_runtime::sink::SettleOutcome::Stale)) {
                continue;
            }
            settled = settled.and(shown);
        }
        self.give_back(drained);
        // A report of a scene come to rest is drained in every wake, as the settlements are.
        caught.absorb(self.settle_picture(ui_runtime));
        // After the settlements, which commit what a dead executor never
        // will: the runtime learns of the death once.
        let _dead = caught.contain(|| self.settle_death(ui_runtime));
        (settled, caught)
    }

    /// Drain late GPU fault answers of the window's already-settled frames
    /// (browser WebGPU error scopes, ADR-0460 §1, §2) and pass each to
    /// [`UiRuntime::correct_settled_frame`](flui_runtime::ui_runtime::UiRuntime::correct_settled_frame),
    /// with no borrow of the host held. Answers whether any late fault
    /// corrected a frame, and the first panic of the callbacks or wakes it ran.
    pub(crate) fn settle_late_faults(
        &mut self,
        ui_runtime: &mut crate::app::ui_runtime::UiRuntime,
    ) -> (bool, FirstPanic) {
        let mut caught = FirstPanic::new();
        let address = self.address;
        let mut faults = Vec::new();
        let _drained = self
            .host
            .try_with(|host| host.drain_late_faults(address, &mut faults));
        if faults.is_empty() {
            return (false, caught);
        }
        let mut any = false;
        for late in faults {
            let verdict = match late.status {
                flui_engine::executor::FrameStatus::Retry => SubmitVerdict::Retry,
                flui_engine::executor::FrameStatus::SurfaceStale => SubmitVerdict::SurfaceStale,
                flui_engine::executor::FrameStatus::NotShown => SubmitVerdict::NotShown,
                flui_engine::executor::FrameStatus::DeviceLost => SubmitVerdict::DeviceLost,
                flui_engine::executor::FrameStatus::Failed
                | flui_engine::executor::FrameStatus::Presented
                | flui_engine::executor::FrameStatus::NoPresent => SubmitVerdict::Failed,
            };
            let answer = caught.contain(|| {
                ui_runtime.correct_settled_frame(address, late.epoch, verdict, late.fault)
            });
            if !matches!(answer, Some(flui_runtime::sink::SettleOutcome::Stale)) {
                any = true;
            }
        }
        caught.contain(|| self.report_frame_panic(ui_runtime));
        caught.contain(|| {
            if self.settle_device(ui_runtime) {
                ui_runtime.mark_primary_needs_full_repaint();
            }
        });
        (any, caught)
    }

    /// Hand `ui_runtime` what the executor reports of the picture the window shows, beside its
    /// frames' settlements, with no borrow of the host held: the render objects it tells are not
    /// ours. A scene whose ticks came to rest is settled (`UiRuntime::settle_tracks`, ADR-0439
    /// §6). One whose tick could not be drawn is owed a frame, which moves its tracks on or is
    /// tried again as any frame that was not shown (§3). A picture that lacks glyphs the next
    /// draw has is owed that draw (`UiRuntime::redraw_primary_scene`, ADR-0511 §2). A host that
    /// is turning keeps the report for the next wake. Run after each frame of an inline executor
    /// and in each wake a raster thread's report brings. Answers the first panic of the code it
    /// ran.
    pub(crate) fn settle_picture(
        &self,
        ui_runtime: &mut crate::app::ui_runtime::UiRuntime,
    ) -> FirstPanic {
        let mut caught = FirstPanic::new();
        let address = self.address;
        let settled = self
            .host
            .try_read(|host| host.take_track_settled(address))
            .flatten();
        if let Some(settled) = settled {
            // The report names the frame it came with; its address is the slot's.
            let _told =
                caught.contain(|| ui_runtime.settle_tracks(settled.frame.address, settled.at));
        }
        let cut = (self.host.try_read(|host| host.take_tracks_cut(address))).unwrap_or(false);
        if cut {
            caught.contain(|| ui_runtime.mark_primary_needs_full_repaint());
        }
        let owed = (self.host.try_read(|host| host.take_redraw_owed(address))).unwrap_or(false);
        if owed {
            caught.contain(|| ui_runtime.redraw_primary_scene());
        }
        caught
    }

    /// Keep `scratch`'s room for the next wake's settlements.
    #[cfg_attr(
        all(
            any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
            not(all(test, feature = "testing"))
        ),
        expect(dead_code, reason = "only the desktop loop turns a raster thread")
    )]
    fn give_back(&self, scratch: Vec<flui_runtime::sink::FrameSettlement>) {
        if let Ok(mut kept) = self.host.settled.try_borrow_mut() {
            *kept = scratch;
        }
    }

    /// Whether a raster thread holds frames of the window it has not
    /// settled: the window's pacing then waits for their settlement, which
    /// wakes it, instead of arming its fallback.
    #[cfg_attr(
        all(
            any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
            not(all(test, feature = "testing"))
        ),
        expect(dead_code, reason = "only the desktop loop turns a raster thread")
    )]
    pub(crate) fn has_pending(&self) -> bool {
        let address = self.address;
        self.host
            .try_read(|host| host.has_pending(address))
            .unwrap_or(false)
    }

    /// Tell the window's host that no frame of it is on its way to a present,
    /// when none waits on a raster thread
    /// (`SurfaceTarget::frames_settled_notify`): a frame that had no work, or
    /// that the renderer settled without a present, holds nothing back. A
    /// host already turning is told after the next wake instead.
    #[cfg_attr(
        any(
            target_arch = "wasm32",
            all(not(test), any(target_os = "android", target_os = "ios"))
        ),
        expect(dead_code, reason = "only the desktop loop turns a raster thread")
    )]
    pub(crate) fn notify_if_settled(&self) {
        let address = self.address;
        let target = self
            .host
            .try_read(|host| host.settled_target(address))
            .flatten();
        if let Some(target) = target {
            target.frames_settled_notify(flui_platform::SettledFrames::All);
        }
    }

    /// The deadline this window's own frame serves, for its wake's dirty
    /// gate at `now`: [`RasterHost::frame_deadline`](super::RasterHost::frame_deadline),
    /// and now when the device was given up, or is given up no longer, in
    /// another window's frame: this one's runtime learns of it in its own.
    pub(crate) fn frame_deadline(&self) -> Option<Instant> {
        let address = self.address;
        let gives_up = |health: DeviceHealth| matches!(health, DeviceHealth::GivenUp { .. });
        self.host
            .try_read(|host| {
                let now = crate::app::runner::run_now();
                let unheard = !self.renderer_dead
                    && !host.executor_died()
                    && gives_up(host.device_health()) != gives_up(self.device);
                super::super::host::merge_wake_deadlines(
                    unheard.then_some(now),
                    host.frame_deadline(address, now),
                )
            })
            .flatten()
    }

    /// Show or hide the window's slot for a wake that comes to `action`, before
    /// the wake runs; one that does nothing leaves the slot as it is.
    ///
    /// A window whose frames are off cannot be seen, and hides, unless its own
    /// frame serves the one it owes its surface (ADR-0389). One whose frames
    /// only do not come may be seen, and keeps what it shows (ADR-0507 §1).
    #[cfg(not(target_arch = "wasm32"))]
    pub(in crate::app::runner) fn show_for(
        &mut self,
        ui_runtime: &mut crate::app::ui_runtime::UiRuntime,
        action: WakeAction,
    ) {
        if action != WakeAction::Skip {
            let shown = action == WakeAction::Render || ui_runtime.scheduler().frames_enabled();
            self.show(ui_runtime, shown);
        }
    }

    /// Show the window's slot, or hide it when the window cannot be seen: a slot
    /// that is hidden is not drawn, and draws in full when it shows again. A host
    /// already turning defers the change until that turn ends.
    ///
    /// Tracks on their way in a window that hides are owed a frame
    /// ([`settle_picture`](Self::settle_picture)), which waits in `ui_runtime` until the window is
    /// seen: nothing else would ask for one then.
    /// Its runtime hears here of a device another window's frames lost or regained, which its own
    /// frame would tell it: until then it owes its surface none (ADR-0389).
    pub(crate) fn show(&mut self, ui_runtime: &mut crate::app::ui_runtime::UiRuntime, shown: bool) {
        if shown {
            self.host
                .set_visibility(self.address, SlotVisibility::Shown);
        } else {
            self.host
                .set_visibility(self.address, SlotVisibility::Hidden);
            let mut first = self.settle_picture(ui_runtime);
            first.contain(|| {
                if self.settle_device(ui_runtime) {
                    ui_runtime.mark_primary_needs_full_repaint();
                }
            });
            first.resume();
        }
    }

    /// Show the window and draw `scene`, lent for this call alone, into it
    /// at the size the platform last announced
    /// ([`RasterHost::render_immediate`](super::RasterHost::render_immediate)): the development reload plugin's scene.
    /// Answers whether it was shown; `false` while the host is turning.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn render_immediate(
        &self,
        scene: &flui_layer::Scene,
        font_reset: flui_engine::executor::FontReset,
    ) -> bool {
        // A window back from the background draws the plugin's scene first.
        self.host
            .set_visibility(self.address, SlotVisibility::Shown);
        let (address, size) = (self.address, self.size);
        self.host
            .try_with(|host| host.render_immediate(address, size, scene, font_reset))
            .unwrap_or(false)
    }

    /// Whether the application asked, through `ui_runtime`, for a rebuild of
    /// the device the executor gave up on: the runtime no longer reports the
    /// abandonment this window last told it of
    /// (`UiRuntime::retry_render_device`). A dead executor takes no rebuild.
    pub(super) fn device_retry_asked(
        &self,
        ui_runtime: &crate::app::ui_runtime::UiRuntime,
    ) -> bool {
        !self.renderer_dead
            && matches!(self.device, DeviceHealth::GivenUp { .. })
            && !ui_runtime
                .primary_device_recovery()
                .is_some_and(flui_runtime::frame_failure::DeviceRecovery::is_abandoned)
    }

    /// Run the window's frame at `now` through its slot and answer whether it
    /// presented.
    ///
    /// Before the frame: the return of a given-up device moves on, on its clock, at an act
    /// of the user or when the application asked (ADR-0602; a try the application
    /// asked for that brings no device tells it
    /// the device is given up again), a surface the window is owed whose pace is due
    /// ([`RasterHost::restore_due`](super::RasterHost::restore_due)), the colour of the display the window is
    /// on (`display`; a changed profile sets the surface up again, ADR-0256
    /// §6), the stripes its text takes (ADR-0528 §4), and a turn of the executor, which asks for a lost device that is
    /// due, or installs one whose request answered, even when the frame has
    /// nothing new to draw. A device or a surface
    /// that came back, a display that changed, or a painter the executor let go (a device rebuilt, a render that panicked), repaints the window in
    /// full. After it: the frame's GPU
    /// panic goes to the application's frame-failure handler, and a device
    /// the frame lost is reported with the frames it drops; its next turn is
    /// due at the executor's deadline, which [`RasterHost::window_deadline`](super::RasterHost::window_deadline) reads.
    pub(crate) fn pump(
        &mut self,
        ui_runtime: &mut crate::app::ui_runtime::UiRuntime,
        now: Instant,
        display: Option<DisplayColor>,
    ) -> bool {
        let (_, mut first) = self.settle_late_faults(ui_runtime);
        let address = self.address;
        let wanted = SurfaceWants {
            display,
            stripes: ui_runtime.window_text_stripes(address.presentation_id),
            swap_mode: ui_runtime.window_swap_mode(address.presentation_id),
            frame_latency: ui_runtime.window_frame_latency(address.presentation_id),
        };
        let retry = self.device_retry_asked(ui_runtime);
        // A host already turning is asked again on the next wake: the
        // device stays given up and the runtime's request stands.
        let before = self.host.try_with(|host| {
            if ui_runtime.take_primary_user_act() {
                host.user_acted();
            }
            host.before_frame(address, now, wanted, retry)
        });
        if let (
            Some(BeforeFrame {
                retry_failed: true, ..
            }),
            DeviceHealth::GivenUp { attempts },
        ) = (before, self.device)
        {
            // The request is answered: the device is given up again, and
            // its frames are held for the next try.
            ui_runtime.note_primary_device_recovery(Some(
                flui_runtime::frame_failure::DeviceRecovery::Abandoned { attempts },
            ));
        }
        let repaint = before.is_some_and(|before| before.repaint);
        if repaint | self.settle_device(ui_runtime) {
            ui_runtime.mark_primary_needs_full_repaint();
        }
        let presented = first
            .contain(|| {
                let mut sink = self.frame();
                ui_runtime
                    .pump(&mut SampledClock(now), &mut sink)
                    .presented()
            })
            .unwrap_or(false);

        // After the window's own frame, whose scene they show; before the reports, which a panic
        // in one joins.
        first.contain(|| {
            let _drawn = self.host.try_with(|host| host.draw_popups(address, now));
        });
        // Before the report, so a hook's panic is resumed with the frame's: an inline turn of
        // the frame drew the tick the report came with.
        first.absorb(self.settle_picture(ui_runtime));
        first.contain(|| {
            let _drained = self.host.try_with(|host| host.drain_snapshots(address));
        });
        first.contain(|| self.report_frame_panic(ui_runtime));
        first.contain(|| {
            let _ = self.settle_device(ui_runtime);
        });
        first.resume();
        presented
    }

    /// Tell `ui_runtime` where the device's rebuild stands after a frame, so
    /// the frames it drops carry it (ADR-0267). Answers whether the device
    /// came back, which repaints the window in full.
    pub(crate) fn settle_device(&mut self, ui_runtime: &crate::app::ui_runtime::UiRuntime) -> bool {
        use flui_runtime::frame_failure::DeviceRecovery;

        // A host still turning up the stack leaves the device unseen, for the
        // next settle to see. The executor's failure is the whole executor's:
        // the first window to settle logs it.
        let Some((health, failure, executor_failure)) = self.host.try_read(|host| {
            let placed = host.placed.as_ref();
            (
                host.device_health(),
                placed.and_then(|placed| placed.sender.take_device_failure()),
                placed.and_then(|placed| placed.sender.take_executor_failure()),
            )
        }) else {
            return false;
        };
        // The death is told before any log line, whose subscriber is not ours.
        let dead = self.settle_death(ui_runtime);
        if let Some(error) = failure {
            tracing::warn!(%error, "GPU device rebuild failed");
        }
        if let Some(error) = executor_failure {
            tracing::error!(%error, "raster executor failed");
        }
        if dead {
            return false;
        }
        if health == self.device {
            return false;
        }
        let was_lost = self.device.is_lost();
        self.device = health;
        match health {
            DeviceHealth::Healthy => {
                ui_runtime.note_primary_device_recovery(None);
                if was_lost {
                    tracing::warn!("GPU device lost — recovered successfully");
                }
                was_lost
            }
            DeviceHealth::Rebuilding { attempts: 0 } => false,
            DeviceHealth::Rebuilding { attempts } => {
                ui_runtime.note_primary_device_recovery(Some(DeviceRecovery::Failed { attempts }));
                false
            }
            DeviceHealth::GivenUp { attempts } => {
                ui_runtime
                    .note_primary_device_recovery(Some(DeviceRecovery::Abandoned { attempts }));
                false
            }
            // A health state added later reports nothing until this match names it.
            _ => false,
        }
    }

    /// Tell `ui_runtime` once that the executor died
    /// ([`DeviceRecovery::Dead`](flui_runtime::frame_failure::DeviceRecovery::Dead),
    /// ADR-0305 §9), and answer whether it is dead: each window learns it
    /// from the executor's health, which stays.
    fn settle_death(&mut self, ui_runtime: &crate::app::ui_runtime::UiRuntime) -> bool {
        if self.renderer_dead {
            return true;
        }
        let died = self
            .host
            .try_read(|host| {
                host.placed.as_ref().is_some_and(|placed| {
                    placed.sender.health() == flui_engine::executor::ExecutorHealth::Died
                })
            })
            .unwrap_or(false);
        if died {
            self.renderer_dead = true;
            ui_runtime.note_primary_device_recovery(Some(
                flui_runtime::frame_failure::DeviceRecovery::Dead,
            ));
        }
        died
    }
}

impl Drop for RasterSlot {
    fn drop(&mut self) {
        self.host.detach(self.address);
    }
}
