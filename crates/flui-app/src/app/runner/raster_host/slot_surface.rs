//! A slot's surface, display, visibility and size: the surface's restore,
//! the changes sent ahead of a frame and the deadlines they owe.

use std::sync::Arc;

use web_time::Instant;

use super::shared_host::resume_unless_unwinding;
#[cfg(not(target_arch = "wasm32"))]
use super::thread_link::Leaving;
use super::{BeforeFrame, PlacedExecutor, RasterHost, RestorePace};

use flui_engine::{
    Error as EngineError,
    executor::{RasterCommand, SendOutcome, SlotChange, SlotSize, SlotVisibility},
    surface::SurfaceState,
};
use flui_foundation::geometry::DeviceSize;
use flui_foundation::panic::FirstPanic;
use flui_foundation::{PresentationAddress, SurfaceGeneration};
use flui_platform::{DisplayColor, SubpixelOrder};

/// What a window wants of its surface with its next frame.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct SurfaceWants {
    /// The colour of the display the window is on; `None` where nothing tells.
    pub(super) display: Option<DisplayColor>,
    /// The stripes its text takes; `None` for grayscale text.
    pub(super) stripes: Option<SubpixelOrder>,
    /// The swap mode set on its handle; `None` for the application's.
    pub(super) swap_mode: Option<flui_foundation::SwapMode>,
    /// The frame latency set on its handle; `None` for the application's.
    pub(super) frame_latency: Option<flui_foundation::FrameLatency>,
}

impl RasterHost {
    /// Follow the display `address`'s window is on: a changed colour profile
    /// sets its surface up again before the next frame. Answers whether it
    /// changed, so the caller repaints in full.
    pub(crate) fn follow_display(
        &mut self,
        address: PresentationAddress,
        display: Option<DisplayColor>,
    ) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return false;
        };
        let Some(color) = display else {
            return false;
        };
        if slot.display == Some(color) {
            return false;
        }
        // Recorded whether or not it is taken: a send is refused only for a
        // slot that is gone or an executor that died, which asking again
        // cannot change.
        slot.display = Some(color);
        match placed.sender.send(RasterCommand::Configure {
            slot: slot.slot,
            change: SlotChange::DisplayColor(color),
        }) {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!(%error, "raster host: a display colour change was refused");
                false
            }
        }
    }

    /// Follow the stripes the text of `address`'s window takes (ADR-0528 §4). Answers whether
    /// they changed, so the caller repaints in full: every glyph of the window is drawn anew.
    pub(crate) fn follow_text_stripes(
        &mut self,
        address: PresentationAddress,
        stripes: Option<SubpixelOrder>,
    ) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return false;
        };
        if slot.text_stripes == stripes {
            return false;
        }
        // Recorded whether or not it is taken, as a display's colour is.
        slot.text_stripes = stripes;
        match placed.sender.send(RasterCommand::Configure {
            slot: slot.slot,
            change: SlotChange::Subpixels(stripes),
        }) {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!(%error, "raster host: a change of the text's stripes was refused");
                false
            }
        }
    }

    /// Forward `overlays` to `address`'s slot whenever they change, without
    /// forcing a full scene repaint (ADR-0459 §4).
    pub(crate) fn follow_debug_overlays(
        &mut self,
        address: PresentationAddress,
        overlays: flui_engine::DebugOverlays,
    ) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return;
        };
        if slot.debug_overlays == overlays {
            return;
        }
        slot.debug_overlays = overlays;
        if let Err(error) = placed.sender.send(RasterCommand::Configure {
            slot: slot.slot,
            change: SlotChange::DebugOverlays(overlays),
        }) {
            tracing::warn!(%error, "raster host: a debug overlay change was refused");
        }
    }

    /// Tell `address`'s slot whether to keep the time lines of its frames, when that changes
    /// (ADR-0603 §3). A change the executor refused is told again with the next frame.
    pub(crate) fn follow_time_line(&mut self, address: PresentationAddress, keep: bool) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return;
        };
        if slot.time_line == keep {
            return;
        }
        match placed.sender.send(RasterCommand::Configure {
            slot: slot.slot,
            change: SlotChange::TimeLine(keep),
        }) {
            Ok(_) => slot.time_line = keep,
            Err(error) => {
                tracing::warn!(%error, "raster host: a change of the frames' time line was refused");
            }
        }
    }

    /// Follow the swap mode set on `address`'s window handle (ADR-0462 §1): a
    /// change sends `SlotChange::SwapMode` before the next frame and answers
    /// whether the mode changed, so the frame repaints in full and presents
    /// with the new mode.
    pub(crate) fn follow_swap_mode(
        &mut self,
        address: PresentationAddress,
        swap_mode: Option<flui_foundation::SwapMode>,
    ) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return false;
        };
        let Some(mode) = swap_mode else {
            return false;
        };
        if slot.swap_mode == mode {
            return false;
        }
        slot.swap_mode = mode;
        match placed.sender.send(RasterCommand::Configure {
            slot: slot.slot,
            change: SlotChange::SwapMode(mode),
        }) {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!(%error, "raster host: a swap mode change was refused");
                false
            }
        }
    }

    /// Follow the swapchain latency set on `address`'s window handle
    /// (ADR-0347): a change sends `SlotChange::FrameLatency` before the next
    /// frame and answers whether the latency changed, so the frame repaints in
    /// full on the reconfigured swapchain.
    pub(crate) fn follow_frame_latency(
        &mut self,
        address: PresentationAddress,
        frame_latency: Option<flui_foundation::FrameLatency>,
    ) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return false;
        };
        let Some(latency) = frame_latency else {
            return false;
        };
        if slot.frame_latency == latency {
            return false;
        }
        slot.frame_latency = latency;
        match placed.sender.send(RasterCommand::Configure {
            slot: slot.slot,
            change: SlotChange::FrameLatency(latency),
        }) {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!(%error, "raster host: a frame latency change was refused");
                false
            }
        }
    }

    /// Tell the executor whether `address`'s window can be seen: a slot
    /// that cannot is not drawn, and draws in full when it shows again.
    ///
    /// A hide turns the executor at once, so the hidden configuration reaches
    /// the GPU context now and not at a frame that a window nobody sees never
    /// asks for: when it leaves no shown slot, the context releases its
    /// transient pools and keeps its warm caches for the uncover
    /// (`GpuContext::set_visibility`, ADR-0305).
    pub(crate) fn set_visibility(
        &mut self,
        address: PresentationAddress,
        visibility: SlotVisibility,
    ) {
        let mut caught = FirstPanic::new();
        self.set_visibility_held(address, visibility, &mut caught);
        resume_unless_unwinding(caught);
    }

    pub(super) fn set_visibility_held(
        &mut self,
        address: PresentationAddress,
        visibility: SlotVisibility,
        caught: &mut FirstPanic,
    ) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return;
        };
        if slot.visibility == visibility {
            return;
        }
        slot.visibility = visibility;
        let slot_id = slot.slot;
        // A window shown again tries for a surface it is owed at once, not
        // at the end of a backoff run up while it could not be seen.
        if visibility == SlotVisibility::Shown {
            slot.restore = RestorePace::default();
            placed.user_acted();
        }
        let command = RasterCommand::Configure {
            slot: slot_id,
            change: SlotChange::Visibility(visibility),
        };
        Self::follow_window(placed, address, caught);
        // A configuration is folded into the slot's inbox, never queued, so
        // no full queue refuses it; an executor that stopped, or a slot it
        // no longer holds, draws nothing whatever the window's visibility.
        if let Err(error) = placed.sender.send(command) {
            tracing::warn!(%error, "raster host: a visibility change was refused");
            return;
        }
        if !visibility.is_shown() {
            let _turned = caught.contain(|| placed.turn_executor());
        }
    }

    /// Bring `address`'s slot to `size`, and a surface if the executor
    /// dropped its own, and answer the configuration generation its next
    /// frame is stamped with: `None` while the slot has no size the executor
    /// accepted or no surface.
    ///
    /// The generation is the executor's, read after the size is sent: a
    /// device rebuild or a lost surface moves it without the owner asking,
    /// so a cached one would stamp every later frame stale.
    pub(super) fn configure(
        placed: &mut PlacedExecutor,
        address: PresentationAddress,
        size: (u32, u32),
    ) -> Option<SurfaceGeneration> {
        let slot = placed.slots.get(&address)?;
        let record = placed.sender.slot_status(slot.slot)?;
        // A size past `i32` is one no device configures: unconfigured.
        let (Ok(width), Ok(height)) = (i32::try_from(size.0), i32::try_from(size.1)) else {
            return None;
        };
        let size = DeviceSize::new(width, height);
        let slot = placed
            .slots
            .get_mut(&address)
            .expect("BUG: the slot was found above");
        let resized = slot
            .wanted
            .replace(size)
            .is_some_and(|before| before != size);
        if resized {
            placed.user_acted();
        }
        let slot = placed.slots.get(&address)?;
        // Nothing is drawn at a size the device refused, and asking again
        // is refused the same way: the window waits for another size, or
        // for a rebuilt device, which the record shows pending again.
        if record.surface.size == SlotSize::Refused(size) {
            return None;
        }
        // A surface released by the platform waits for it; one on its way is
        // not asked for again; another attempt waits out its pace.
        if record.surface.state == SurfaceState::Attached {
            placed
                .slots
                .get_mut(&address)
                .expect("BUG: the slot was found above")
                .restore = RestorePace::default();
        } else if slot.needs_surface(record.surface.state) {
            if !Self::restore_surface(placed, address, crate::app::runner::run_now()) {
                return None;
            }
        } else if record.surface.state != SurfaceState::Restoring {
            // Released, and the platform has not given it back.
            return None;
        }
        let slot = placed.slots.get(&address)?;
        if record.surface.size.latest() != Some(size) {
            match placed.sender.send(RasterCommand::Configure {
                slot: slot.slot,
                change: SlotChange::Size(size),
            }) {
                Ok(SendOutcome::Configured(_)) => {}
                Ok(
                    SendOutcome::Unconfigured | SendOutcome::Accepted | SendOutcome::Replaced(_),
                ) => {
                    return None;
                }
                Err(error) => {
                    tracing::warn!(%error, "raster host: a window's size was refused");
                    return None;
                }
            }
        }
        let generation = placed.sender.slot_status(slot.slot)?.required_generation;
        (generation != SurfaceGeneration::ZERO).then_some(generation)
    }

    /// Make `address`'s window a new surface and send it to its slot, when
    /// the window's pace allows an attempt at `now`: answers whether one is
    /// on its way. A window whose native surface is not there yet (an
    /// Android `Resume` before its `InitWindow`) is taken as released by the
    /// platform until it reports one again.
    fn restore_surface(
        placed: &mut PlacedExecutor,
        address: PresentationAddress,
        now: Instant,
    ) -> bool {
        // A dead executor restores nothing, whoever asks (the restore pace, a
        // surface the platform gives back, a lent frame): a surface made for
        // it would only be refused and dropped again.
        if placed.sender.health() == flui_engine::executor::ExecutorHealth::Died {
            return false;
        }
        // Neither does a given-up device: the next one makes its surfaces with
        // its own factory.
        if placed.is_given_up() {
            return false;
        }
        let Some(slot) = placed.slots.get_mut(&address) else {
            return false;
        };
        if !slot.restore.due(now) {
            return false;
        }
        slot.restore.attempted(now);
        let surface = match placed.surfaces.create(Arc::clone(&slot.surface_target)) {
            Ok(surface) => surface,
            Err(EngineError::SurfaceTargetUnavailable { .. }) => {
                slot.available = false;
                slot.restore = RestorePace::default();
                tracing::trace!("raster host: the window has no native surface yet");
                return false;
            }
            Err(error) => {
                tracing::warn!(%error, "raster host: a window's surface could not be made again");
                return false;
            }
        };
        match placed.sender.send(RasterCommand::Restore {
            slot: slot.slot,
            surface,
        }) {
            Ok(_) => true,
            Err(error) => {
                tracing::warn!(%error, "raster host: a window's new surface was refused");
                false
            }
        }
    }

    /// The platform gave `address`'s window a surface (`available`) or is
    /// taking it away. An inline executor's release is applied before this
    /// returns, and a raster thread's is waited for by the
    /// [`SharedRasterHost`](super::SharedRasterHost) once its borrow ends, since the
    /// native window behind the surface may go as soon as the platform's
    /// callback does; a surface given back is made and sent at once, and a
    /// device the executor gave up on is asked to rebuild, the window's
    /// return being the moment to try again. Answers whether the window has a
    /// surface on its way, so its next frame repaints in full.
    #[cfg_attr(
        all(target_arch = "wasm32", not(all(test, feature = "testing"))),
        expect(dead_code, reason = "no page takes a canvas's surface away")
    )]
    pub(crate) fn set_surface(&mut self, address: PresentationAddress, available: bool) -> bool {
        let mut caught = FirstPanic::new();
        let restored = self.set_surface_held(address, available, &mut caught);
        // Reached from a platform callback, which may run during an unwind.
        resume_unless_unwinding(caught);
        restored
    }

    pub(super) fn set_surface_held(
        &mut self,
        address: PresentationAddress,
        available: bool,
        caught: &mut FirstPanic,
    ) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        let Some(slot) = placed.slots.get_mut(&address) else {
            return false;
        };
        slot.available = available;
        slot.restore = RestorePace::default();
        let id = slot.slot;
        let restoring = if available {
            // A release this turn deferred is over: waited for now, it would take the
            // new surface.
            #[cfg(not(target_arch = "wasm32"))]
            self.leaving
                .retain(|wait| wait.slot != id || wait.leaving != Leaving::Surface);
            // A given-up device is tried for at once (ADR-0602): the surface waits
            // for the device, whose factory makes it.
            placed.user_acted();
            Self::restore_surface(placed, address, crate::app::runner::run_now())
        } else {
            // The native window behind the surface goes when the platform's
            // callback returns. An executor that stopped draws nothing more,
            // and a slot it no longer holds has no surface to release.
            let sent =
                Self::send_with_room(placed, address, RasterCommand::Release { slot: id }, caught);
            // A raster thread may be inside a present to this surface: the
            // shared host waits for it with its borrow released, as for a
            // closing window's slot (ADR-0305 §9). Owed before the log's
            // subscriber runs, which may panic.
            #[cfg(not(target_arch = "wasm32"))]
            self.leaving
                .extend(self.link.borrow().wait_for(address, Leaving::Surface));
            if let Err(error) = sent {
                let _logged = caught.contain(|| {
                    tracing::warn!(%error, "raster host: a window's surface release was refused");
                });
            }
            false
        };
        let _turned = caught.contain(|| Self::turn_for(placed, address));
        // A raster thread attaches it a moment later, before the frames sent after it.
        restoring
            && placed.sender.slot_status(id).is_some_and(|record| {
                matches!(
                    record.surface.state,
                    SurfaceState::Attached | SurfaceState::Restoring
                )
            })
    }

    /// Draw `scene`, lent for this call alone, into `address`'s window at
    /// `size`, outside its frames: the development reload plugin's scene.
    /// Answers whether it was shown. The window's next frame draws in full.
    #[cfg_attr(
        all(target_arch = "wasm32", not(all(test, feature = "testing"))),
        expect(dead_code, reason = "the web runner drives no development reload hook")
    )]
    pub(crate) fn render_immediate(
        &mut self,
        address: PresentationAddress,
        size: (u32, u32),
        scene: &flui_layer::Scene,
        font_reset: flui_engine::executor::FontReset,
    ) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        if Self::configure(placed, address, size).is_none() {
            return false;
        }
        // The size the configuration sent is applied before the scene is.
        let _settled = Self::turn_for(placed, address);
        let Some(slot) = placed.slots.get_mut(&address) else {
            return false;
        };
        // The screen shows a scene no publication described.
        slot.base.forget();
        let id = slot.slot;
        // A panic of the render is the slot's, held for the window's report.
        let mut caught = FirstPanic::new();
        // A lent scene is drawn within this call, which only an inline
        // executor can do; `desktop_placement` puts an application whose hook
        // draws scenes on one.
        let Some(executor) = placed.executor.inline_mut() else {
            tracing::warn!("raster host: a lent scene met a raster thread, which cannot draw it");
            return false;
        };
        let rendered = caught.contain(|| executor.render_immediate(id, scene, font_reset));
        slot.panic.absorb(caught);
        match rendered {
            Some(Ok(shown)) => shown == flui_engine::executor::PresentOutcome::Presented,
            Some(Err(error)) => {
                tracing::error!(%error, "raster host: the plugin's scene failed to render");
                false
            }
            None => false,
        }
    }

    /// Make `address`'s window the surface it is owed once its pace is due at
    /// `now`, with no frame of its own: the deadline
    /// [`window_deadline`](Self::window_deadline) reports is served by the
    /// wake it schedules, and the attempt moves it on, so a window the
    /// backend keeps refusing does not hand the loop the same past instant
    /// again. Answers whether the window holds a surface again.
    fn restore_due(&mut self, address: PresentationAddress, now: Instant) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        let Some(slot) = placed.slots.get(&address) else {
            return false;
        };
        let id = slot.slot;
        let owed = placed
            .sender
            .slot_status(id)
            .is_some_and(|record| slot.surface_on_pace(&record.surface));
        if !owed || !Self::restore_surface(placed, address, now) {
            return false;
        }
        let _settled = Self::turn_for(placed, address);
        placed
            .sender
            .slot_status(id)
            .is_some_and(|record| record.surface.state == SurfaceState::Attached)
    }

    /// What `address`'s window does before its frame at `now`, with no
    /// frame of its own: a retry of a given-up device the application
    /// asked for (`retry`), a surface it is owed whose pace is due, the
    /// colour of the display it is on, the stripes its text takes, and a turn of the executor, which
    /// asks for a lost device that is due and installs one whose request
    /// answered. Answers what came of it ([`BeforeFrame`]).
    pub(super) fn before_frame(
        &mut self,
        address: PresentationAddress,
        now: Instant,
        wanted: SurfaceWants,
        retry: bool,
    ) -> BeforeFrame {
        #[cfg(not(target_arch = "wasm32"))]
        let retry_failed = self.turn_device_return(address, now, retry);
        // The web replaces its whole context (ADR-0305 §8): no try is made here.
        #[cfg(target_arch = "wasm32")]
        let retry_failed = retry;
        let restored = self.restore_due(address, now);
        let changed = self.follow_display(address, wanted.display)
            | self.follow_text_stripes(address, wanted.stripes)
            | self.follow_swap_mode(address, wanted.swap_mode)
            | self.follow_frame_latency(address, wanted.frame_latency);
        self.service(address);
        #[cfg(not(target_arch = "wasm32"))]
        self.follow_device(now);
        let painter_reset = self.follow_painter(address);
        if painter_reset {
            self.redraw_popups(address);
        }
        BeforeFrame {
            repaint: changed | restored | painter_reset,
            retry_failed,
        }
    }

    /// Whether the executor let its painter go since `address`'s window last
    /// asked (a device rebuilt, or a render of any window that panicked,
    /// ADR-0305 §7): the recordings the window's last scene was drawn from
    /// went with it, so its frame repaints in full rather than republish a
    /// version it holds for a retry (ADR-0304 §7). Read after the turn, which
    /// may rebuild the device.
    fn follow_painter(&mut self, address: PresentationAddress) -> bool {
        let Some(placed) = self.placed.as_mut() else {
            return false;
        };
        let now = placed.sender.device().painter_epoch;
        placed
            .slots
            .get_mut(&address)
            .is_some_and(|slot| std::mem::replace(&mut slot.painters, now) != now)
    }

    /// The loop's next wake for raster work: the earliest
    /// [`window_deadline`](Self::window_deadline) of the windows, at which
    /// `frame_due` has each one asked for its frame. A window whose frames are
    /// off is left out by it: only its own frame serves its surface, so its
    /// deadline would wake the loop for a past instant no wake moves; the
    /// device's next rebuild is still counted through every other window.
    pub(crate) fn wake_deadline(
        &self,
        frame_due: impl Fn(PresentationAddress, Instant) -> Option<Instant>,
    ) -> Option<Instant> {
        let placed = self.placed.as_ref()?;
        placed
            .slots
            .keys()
            .copied()
            .filter_map(|address| frame_due(address, self.window_deadline(address)?))
            .min()
    }

    /// When `address`'s own window may try for the surface it is owed: the
    /// deadline only that window's frame serves.
    fn surface_retry_at_for(&self, address: PresentationAddress) -> Option<Instant> {
        let placed = self
            .placed
            .as_ref()
            .filter(|placed| !placed.is_given_up())?;
        let slot = placed.slots.get(&address)?;
        let record = placed.sender.slot_status(slot.slot)?;
        slot.surface_on_pace(&record.surface)
            .then_some(slot.restore.next)
            .flatten()
    }

    /// The deadline `address`'s own frame serves, which its frame's dirty
    /// gate counts and the loop wakes for while its frames run
    /// ([`wake_deadline`](Self::wake_deadline)): the device's next turn,
    /// which any window's turn runs, and the next attempt at the surface
    /// this window is owed. Another window's surface deadline is that
    /// window's: counted here, it would render this window on every wake
    /// while the other's frames are off, and never move.
    pub(crate) fn window_deadline(&self, address: PresentationAddress) -> Option<Instant> {
        super::super::host::merge_wake_deadlines(
            self.rebuild_deadline(address),
            self.return_deadline(address, crate::app::runner::run_now()),
        )
    }

    /// What makes `address`'s frame due at `now` for the gate of a wake: as
    /// [`window_deadline`](Self::window_deadline), with the return of a given-up
    /// device counted only once it is due. Its waits are minutes long, and a
    /// frame drawn meanwhile is dropped (ADR-0602 §2).
    pub(crate) fn frame_deadline(
        &self,
        address: PresentationAddress,
        now: Instant,
    ) -> Option<Instant> {
        super::super::host::merge_wake_deadlines(
            self.rebuild_deadline(address),
            self.return_deadline(address, now).filter(|at| *at <= now),
        )
    }

    /// The return of a given-up device, which any window's frame moves on, and
    /// the answer to the request of `address`'s application, which its own takes.
    fn return_deadline(&self, address: PresentationAddress, now: Instant) -> Option<Instant> {
        self.placed
            .as_ref()
            .filter(|_| !self.executor_died())
            .and_then(|placed| placed.return_deadline(address, now))
    }

    /// The rebuild of a lost device and the surfaces the window is owed.
    fn rebuild_deadline(&self, address: PresentationAddress) -> Option<Instant> {
        // A dead executor rebuilds nothing and restores nothing: a deadline it
        // left in its record would wake the loop at a past instant for good.
        if self.executor_died() {
            return None;
        }
        super::super::host::merge_wake_deadlines(
            self.device_retry_at(),
            super::super::host::merge_wake_deadlines(
                self.surface_retry_at_for(address),
                self.popup_retry_at(address),
            ),
        )
    }

    /// Whether the device refused `surface`, the size `address`'s window is
    /// at, and nothing has asked it again since.
    pub(super) fn size_refused(
        placed: &PlacedExecutor,
        address: PresentationAddress,
        surface: (u32, u32),
    ) -> bool {
        let (Ok(width), Ok(height)) = (i32::try_from(surface.0), i32::try_from(surface.1)) else {
            return false;
        };
        placed
            .slots
            .get(&address)
            .and_then(|slot| placed.sender.slot_status(slot.slot))
            .is_some_and(|record| {
                record.surface.size == SlotSize::Refused(DeviceSize::new(width, height))
            })
    }
}
