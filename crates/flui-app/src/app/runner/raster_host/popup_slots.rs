//! The slots of a window's popups (ADR-0536 §5): each draws the page of one popup, from the scene
//! of its window, on the surface the window's host gave it.
//!
//! A popup is drawn after its window, in the same frame, and what becomes of its frame says
//! nothing of the window's: the tree was shown once the window was. A page that was not shown is
//! drawn again from the scene kept for it, on a pace of its own, so a surface that comes after
//! the frame that placed its popup shows the page with no frame of the window's.

use std::sync::Arc;

use web_time::Instant;

#[cfg(not(target_arch = "wasm32"))]
use super::thread_link::{Leaving, SlotWait, ThreadLink};
use super::{HostSlot, Placed, RasterFactory, RasterHost, RestorePace};

use flui_engine::{
    Error as EngineError, RasterSender, SwapMode,
    executor::{
        ExecutorHealth, FrameStatus, RasterCommand, RasterSendError, SlotChange, SlotConfig,
        SlotFailure, SlotId, SlotSize, SlotTarget, SlotVisibility, Ticks,
    },
    surface::SurfaceState,
};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{FrameEpoch, FrameStamp, PopupId, PresentationAddress, SurfaceGeneration};
use flui_layer::{
    DamageRegion, PopupView, Scene, SceneSnapshot, SceneVersion, SceneVersionId, TrackCadence,
    TrackTime,
};
use flui_platform::SurfaceTarget;
use flui_platform::popup::{PopupSurface, PopupSurfaceChange};

/// The scene a window last sent, kept while it shows a popup.
#[derive(Clone)]
pub(super) struct PopupScene {
    pub(super) epoch: FrameEpoch,
    pub(super) version: SceneVersion,
    pub(super) cadence: Option<TrackCadence>,
}

/// One popup of a window, from the time its host gave it a surface until it takes it back.
pub(super) struct PopupSlot {
    address: PresentationAddress,
    popup: PopupId,
    surface: PopupSurface,
    /// `None` until the executor was sent a slot over the surface.
    slot: Option<SlotId>,
    /// The page last sent, by the version that changed it last, and how: what the surface shows
    /// once the frame settles. `None` while a frame is owed.
    sent: Option<(SceneVersionId, PopupView)>,
    /// When a page that was not shown is drawn next.
    pace: RestorePace,
}

impl PopupSlot {
    fn size(&self) -> flui_foundation::geometry::DeviceSize {
        self.surface.size
    }

    /// The page the popup is owed a frame of, with whether its surface must be made first: `None`
    /// where it shows it, the window's scene holds none, or the device refused the surface's size.
    fn owed(
        &self,
        window: &HostSlot,
        sender: &RasterSender,
    ) -> Option<((SceneVersionId, PopupView), bool)> {
        let scene = window.popup_scene.as_ref()?;
        let page = scene.version.popup_changed(self.popup)?;
        let view = PopupView::new(self.popup, self.surface.scale).corner(self.surface.corner);
        let Some(slot) = self.slot else {
            return Some(((page, view), false));
        };
        let surface = sender.slot_status(slot)?.surface;
        if surface.size == SlotSize::Refused(self.size()) {
            return None;
        }
        let lost = !matches!(
            surface.state,
            SurfaceState::Attached | SurfaceState::Restoring
        );
        (lost || self.sent != Some((page, view))).then_some(((page, view), lost))
    }

    fn not_shown(&mut self, now: Instant) {
        self.sent = None;
        self.pace.attempted(now);
    }
}

impl RasterHost {
    /// Keep `scene` for the popups of the window that sent it, or let go of the last one kept
    /// where it shows none.
    pub(super) fn keep_popup_scene(slot: &mut HostSlot, scene: PopupScene) {
        slot.popup_scene = scene.version.shows_popups().then_some(scene);
    }

    /// Popup `popup` of `address`'s window has the surface `change` names, and its page is drawn
    /// there now; or it is about to lose the one it has, which an inline executor let go of when
    /// this returns, and a raster thread once the shared host waited for it.
    pub(super) fn change_popup_held(
        &mut self,
        address: PresentationAddress,
        popup: PopupId,
        change: PopupSurfaceChange,
        caught: &mut FirstPanic,
    ) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        let found = |slot: &PopupSlot| slot.address == address && slot.popup == popup;
        match change {
            PopupSurfaceChange::Release => {
                if let Some(at) = placed.popups.iter().position(found) {
                    self.detach_popup(at, caught);
                }
            }
            PopupSurfaceChange::Shown(surface) => {
                if !placed.slots.contains_key(&address) {
                    tracing::warn!(?popup, "raster host: a popup of a window with no slot");
                    return;
                }
                if let Some(held) = placed.popups.iter_mut().find(|slot| found(slot)) {
                    // The same native surface, at another size or scale.
                    if held.surface.size != surface.size {
                        held.sent = None;
                    }
                    held.surface = surface;
                    held.pace = RestorePace::default();
                } else {
                    placed.popups.push(PopupSlot {
                        address,
                        popup,
                        surface,
                        slot: None,
                        sent: None,
                        pace: RestorePace::default(),
                    });
                }
                self.draw_popups_held(address, crate::app::runner::run_now(), caught);
                // An inline executor moves the tracks of the page in the window's frames alone.
                if self.popup_tracks_move(address)
                    && let Some(placed) = self.placed.as_ref()
                    && let Some(redraw) = placed.slots.get(&address).and_then(|s| s.redraw.clone())
                {
                    self.snapshot_redraws.push(redraw);
                }
            }
        }
    }

    /// Take the slots of `address`'s popups down, the last opened first.
    pub(super) fn detach_popups_of(
        &mut self,
        address: PresentationAddress,
        caught: &mut FirstPanic,
    ) {
        while let Some(at) = self.placed.as_ref().and_then(|placed| {
            let mut popups = placed.popups.iter();
            popups.rposition(|slot| slot.address == address)
        }) {
            self.detach_popup(at, caught);
        }
    }

    fn detach_popup(&mut self, at: usize, caught: &mut FirstPanic) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        let popup = placed.popups.remove(at);
        let Some(slot) = popup.slot else {
            return;
        };
        let sent = Self::send_with_room(
            placed,
            popup.address,
            RasterCommand::Detach { slot },
            caught,
        );
        #[cfg(not(target_arch = "wasm32"))]
        let taken_down = {
            let mut link = self.link.borrow_mut();
            let wait = link.leave_popup(popup.address, popup.popup);
            let gone = wait.is_none();
            self.leaving.extend(wait);
            gone
        };
        #[cfg(target_arch = "wasm32")]
        let taken_down = false;
        match sent {
            Ok(_) => {}
            // The wait of a release that met the host busy took it down.
            Err(RasterSendError::StaleSlot(_)) if taken_down => {}
            Err(error) => {
                let _logged = caught.contain(|| {
                    tracing::warn!(%error, "raster host: a popup's detach was refused");
                });
            }
        }
        let _turned = caught.contain(|| placed.turn_executor());
    }

    /// Draw the page of each popup of `address`'s window that is owed a frame due by `now`, and
    /// settle what an inline executor drew.
    pub(super) fn draw_popups(&mut self, address: PresentationAddress, now: Instant) {
        let mut caught = FirstPanic::new();
        self.draw_popups_held(address, now, &mut caught);
        self.deferred_panic.absorb(caught);
    }

    fn draw_popups_held(
        &mut self,
        address: PresentationAddress,
        now: Instant,
        caught: &mut FirstPanic,
    ) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        if placed.popups.is_empty() || placed.sender.health() == ExecutorHealth::Died {
            return;
        }
        let mut sent = false;
        for at in 0..placed.popups.len() {
            if placed.popups[at].address != address {
                continue;
            }
            #[cfg(not(target_arch = "wasm32"))]
            let link = &self.link;
            let drawn = Self::draw_popup(&self.factory, placed, at, now, |slot, target| {
                #[cfg(not(target_arch = "wasm32"))]
                link.borrow_mut()
                    .popups
                    .push((address, slot.1, slot.0, target));
                #[cfg(target_arch = "wasm32")]
                let _ = (slot, target);
            });
            match drawn {
                Ok(drew) => sent |= drew,
                Err(error) => {
                    placed.popups[at].not_shown(now);
                    let _logged = caught.contain(|| {
                        tracing::warn!(%error, "raster host: a popup could not be drawn");
                    });
                }
            }
        }
        if sent && placed.executor.inline().is_some() {
            let _turned = caught.contain(|| placed.turn_executor());
        }
        if placed.executor.inline().is_some() {
            Self::settle_popups_held(placed, address, now);
        }
    }

    /// Send popup `at` the frame it is owed, and first the slot, the surface and the size that
    /// frame needs. Answers whether anything was sent.
    fn draw_popup(
        factory: &RasterFactory,
        placed: &mut Placed,
        at: usize,
        now: Instant,
        attached: impl FnOnce((SlotId, PopupId), Arc<dyn SurfaceTarget>),
    ) -> Result<bool, EngineError> {
        let Placed {
            sender,
            surfaces,
            slots,
            popups,
            ..
        } = placed;
        let popup = &mut popups[at];
        let Some(window) = slots.get(&popup.address) else {
            return Ok(false);
        };
        let Some((page, lost)) = popup.owed(window, sender) else {
            return Ok(false);
        };
        if !popup.pace.due(now) {
            return Ok(false);
        }
        let refused = |error: &RasterSendError| super::refused(super::send_refusal(error));
        let slot = if let Some(slot) = popup.slot {
            if lost {
                let surface = surfaces.create(Arc::clone(&popup.surface.target))?;
                sender
                    .send(RasterCommand::Restore { slot, surface })
                    .map_err(|error| refused(&error))?;
                popup.pace.attempted(now);
            }
            slot
        } else {
            let target = popup_target(factory, window.slot, popup);
            let surface = surfaces.create(Arc::clone(&target))?;
            let slot = sender.mint_slot()?;
            sender
                .send(RasterCommand::Attach {
                    slot,
                    address: popup.address,
                    target: SlotTarget::Window(surface),
                    config: popup_config(window),
                })
                .map_err(|error| refused(&error))?;
            popup.slot = Some(slot);
            attached((slot, popup.popup), target);
            slot
        };
        let record = sender.slot_status(slot);
        let size = popup.size();
        if record.is_some_and(|record| record.surface.size.latest() != Some(size)) {
            sender
                .send(RasterCommand::Configure {
                    slot,
                    change: SlotChange::Size(size),
                })
                .map_err(|error| refused(&error))?;
        }
        let generation = sender
            .slot_status(slot)
            .map_or(SurfaceGeneration::ZERO, |record| record.required_generation);
        let Some(scene) = window.popup_scene.clone() else {
            return Ok(true);
        };
        let stamp = FrameStamp::new(popup.address, scene.epoch, generation);
        // The damage of a version is of the window's surface; the engine knows what the popup's
        // shows, and draws the page where that is another.
        let mut snapshot = SceneSnapshot::from_version(
            stamp,
            None,
            DamageRegion::Unchanged,
            scene.version.clone(),
        );
        snapshot.scene = Scene::of_popup(scene.version, page.1);
        if let Some(cadence) = scene.cadence {
            snapshot = snapshot.cadence(cadence);
        }
        sender
            .send(RasterCommand::Frame { slot, snapshot })
            .map_err(|error| refused(&error))?;
        popup.sent = Some(page);
        Ok(true)
    }

    /// Take what became of the frames of `address`'s popups: one that was not shown is owed again.
    pub(super) fn settle_popups(&mut self, address: PresentationAddress, now: Instant) {
        if let Some(placed) = self.placed.as_mut() {
            Self::settle_popups_held(placed, address, now);
        }
    }

    fn settle_popups_held(placed: &mut Placed, address: PresentationAddress, now: Instant) {
        let Placed {
            sender,
            slots,
            popups,
            settlements,
            ..
        } = placed;
        for popup in popups.iter_mut().filter(|popup| popup.address == address) {
            let Some(slot) = popup.slot else {
                continue;
            };
            settlements.clear();
            let failure = sender.drain_outcomes_and_failure(slot, settlements);
            let drawn = popup.sent;
            // The last says what the surface shows; what the earlier ones drew is under it.
            match settlements.last().map(|settlement| settlement.status) {
                Some(FrameStatus::Presented | FrameStatus::NoPresent) => {
                    popup.pace = RestorePace::default();
                }
                // No retry of the page fixes it: its next change draws it.
                None | Some(FrameStatus::Failed) => {}
                Some(_) => popup.not_shown(now),
            }
            if sender.take_redraw_owed(slot) {
                popup.sent = None;
            }
            let Some(window) = slots.get_mut(&address) else {
                continue;
            };
            match failure {
                Some(SlotFailure::Panicked(payload)) => {
                    // A renderer that panics on this page panics on it again: its next change
                    // draws it.
                    popup.sent = drawn;
                    window.panic.record(payload);
                }
                Some(failure) => {
                    let _logged = window.panic.contain(move || {
                        tracing::warn!(?failure, "raster host: a popup's slot failed");
                        drop(failure);
                    });
                }
                None => {}
            }
        }
    }

    /// When a popup of `address`'s window that was not shown is drawn again.
    pub(super) fn popup_retry_at(&self, address: PresentationAddress) -> Option<Instant> {
        let placed = self.placed.as_ref()?;
        let window = placed.slots.get(&address)?;
        if window.visibility != SlotVisibility::Shown {
            return None;
        }
        let popups = placed
            .popups
            .iter()
            .filter(|popup| popup.address == address);
        popups
            .filter(|popup| popup.owed(window, &placed.sender).is_some())
            .filter_map(|popup| popup.pace.next)
            .min()
    }

    /// The painter the window's scene was recorded with went: its popups wait for the next scene.
    pub(super) fn forget_popup_scene(&mut self, address: PresentationAddress) {
        let slots = self.placed.as_mut().map(|placed| &mut placed.slots);
        if let Some(window) = slots.and_then(|slots| slots.get_mut(&address)) {
            window.popup_scene = None;
        }
    }

    /// Whether an inline executor moves tracks on the page of a popup of `address`'s window.
    pub(super) fn popup_tracks_move(&self, address: PresentationAddress) -> bool {
        self.placed.as_ref().is_some_and(|placed| {
            let Some(executor) = placed.executor.inline() else {
                return false;
            };
            let mut popups = placed
                .popups
                .iter()
                .filter(|popup| popup.address == address);
            popups.any(|popup| popup.slot.is_some_and(|slot| executor.tracks_move(slot)))
        })
    }

    /// Move the tracks on the pages of `address`'s popups to `at`, the time of the window's frame.
    pub(super) fn draw_popup_tracks(&mut self, address: PresentationAddress, at: TrackTime) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        for index in 0..placed.popups.len() {
            let popup = &placed.popups[index];
            let Some(slot) = popup.slot.filter(|_| popup.address == address) else {
                continue;
            };
            let moves = (placed.executor.inline()).is_some_and(|inline| inline.tracks_move(slot));
            if moves {
                let turned = &mut self.deferred_panic;
                let _drawn = turned.contain(|| placed.turn_with(Ticks::InFrame { slot, at }));
            }
        }
    }
}

/// What the surfaces of `popup` are made over: a stand-in draws on a fake window, as for a window.
fn popup_target(
    factory: &RasterFactory,
    window: SlotId,
    popup: &PopupSlot,
) -> Arc<dyn SurfaceTarget> {
    match factory {
        RasterFactory::Gpu => {
            let _ = window;
            Arc::clone(&popup.surface.target)
        }
        #[cfg(all(
            feature = "testing",
            not(any(target_os = "android", target_os = "ios", target_arch = "wasm32"))
        ))]
        RasterFactory::StandIn(renderers) => {
            renderers.expect_popup(window, popup.popup);
            Arc::new(flui_engine::testing::FakeWindow::new(1))
        }
        #[cfg(all(test, feature = "testing"))]
        RasterFactory::Scripted(_) => Arc::new(flui_engine::testing::FakeWindow::new(1)),
    }
}

/// The slot of a popup of `window`: as the window's, over a surface that shows what is behind the
/// page, and never waiting for the refresh, which the window's own present waits for already.
fn popup_config(window: &HostSlot) -> SlotConfig {
    window
        .config
        .display_color(window.display)
        .frame_latency(window.frame_latency)
        .debug_overlays(window.debug_overlays)
        .swap_mode(SwapMode::Newest)
        .may_show_material(true)
}

#[cfg(not(target_arch = "wasm32"))]
impl ThreadLink {
    /// Forget the slot of `popup` of `address`'s window, and answer the wait for the thread to
    /// take it down; `None` where no thread holds it.
    pub(super) fn leave_popup(
        &mut self,
        address: PresentationAddress,
        popup: PopupId,
    ) -> Option<SlotWait> {
        let mut popups = self.popups.iter();
        let at = popups.position(|(of, id, ..)| (*of, *id) == (address, popup))?;
        let (.., slot, target) = self.popups.remove(at);
        let (handle, sender, redraws) = self.thread.as_ref()?;
        Some(SlotWait {
            handle: handle.upgrade()?,
            sender: sender.clone(),
            slot,
            redraws: redraws.clone(),
            target,
            leaving: Leaving::Slot,
        })
    }
}
