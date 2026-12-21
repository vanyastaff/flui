//! Per-window pending snapshot ticket table on [`RasterHost`] (ADR-0472 §1).
//!
//! Each window holds at most [`MAX_PENDING_SNAPSHOTS`] (4) pending tickets.
//! A fifth request is refused [`SnapshotRefusal::Busy`] before anything is
//! sent. On `Detach` or executor stop/death, the owner refuses
//! [`SnapshotRefusal::SlotGone`] for every unanswered ticket in the table,
//! because the executor releases the slot record unread. Every callback is
//! collected into a delivery list and invoked after the host borrow is
//! released (ADR-0287).

use std::sync::Arc;

use flui_engine::executor::{
    ExecutorHealth, MAX_PENDING_SNAPSHOTS, RasterSendError, SnapshotAnswer, SnapshotOutcome,
    SnapshotRefusal, SnapshotTicket,
};
use flui_foundation::{PresentationAddress, geometry::DeviceRect};
use flui_platform::RedrawRequester;

use super::{HostSlot, Placed, RasterHost};

/// Callback invoked once on the owner's thread with a snapshot answer.
pub(crate) type SnapshotDelivery = (Box<dyn FnOnce(SnapshotAnswer)>, SnapshotAnswer);

/// One pending snapshot request owned by a window's [`HostSlot`].
pub(super) struct PendingSnapshotTicket {
    ticket: SnapshotTicket,
    region: Option<DeviceRect>,
    /// Whether this request has already triggered the one `keep_image` retry
    /// after `NoImage` (ADR-0472 §2).
    retried: bool,
    /// Waiting for the `keep_image` frame to present before re-sending the
    /// snapshot request once.
    waiting_for_keep_image: bool,
    on_answer: Box<dyn FnOnce(SnapshotAnswer)>,
}

impl HostSlot {
    /// Refuses every pending snapshot ticket held by this slot with `refusal`
    /// and appends the callbacks to `deliver`.
    pub(super) fn refuse_all_snapshots(
        &mut self,
        refusal: SnapshotRefusal,
        deliver: &mut Vec<SnapshotDelivery>,
    ) {
        for entry in self.pending_snapshots.drain(..) {
            deliver.push((entry.on_answer, SnapshotAnswer::Refused(refusal)));
        }
        self.keep_image_owed = false;
    }

    /// Consumes `keep_image_owed` when submitting a frame so that frame draws
    /// in full into the retained image (ADR-0472 §2).
    pub(super) fn take_keep_image(&mut self) -> bool {
        std::mem::take(&mut self.keep_image_owed)
    }
}

impl RasterHost {
    /// Request a live window snapshot for `address`, routing through the slot's
    /// bounded lifecycle queue (ADR-0472 §1).
    ///
    /// Any immediate answers (such as `Busy`, `SlotGone`, or an inline answer)
    /// are pushed into `self.snapshot_deliveries` so [`SharedRasterHost`]
    /// invokes them after releasing its borrow of `RasterHost`.
    pub(crate) fn request_snapshot(
        &mut self,
        address: PresentationAddress,
        region: Option<DeviceRect>,
        on_answer: Box<dyn FnOnce(SnapshotAnswer)>,
    ) {
        let Some(placed) = self.placed.as_mut() else {
            self.snapshot_deliveries.push((
                on_answer,
                SnapshotAnswer::Refused(SnapshotRefusal::SlotGone),
            ));
            return;
        };
        if placed.sender.health() != ExecutorHealth::Running {
            self.snapshot_deliveries.push((
                on_answer,
                SnapshotAnswer::Refused(SnapshotRefusal::SlotGone),
            ));
            return;
        }
        let Some(slot) = placed.slots.get_mut(&address) else {
            self.snapshot_deliveries.push((
                on_answer,
                SnapshotAnswer::Refused(SnapshotRefusal::SlotGone),
            ));
            return;
        };
        if slot.pending_snapshots.len() >= MAX_PENDING_SNAPSHOTS {
            self.snapshot_deliveries
                .push((on_answer, SnapshotAnswer::Refused(SnapshotRefusal::Busy)));
            return;
        }
        let Ok(raw) = slot.snapshot_tickets.next() else {
            self.snapshot_deliveries
                .push((on_answer, SnapshotAnswer::Refused(SnapshotRefusal::Busy)));
            return;
        };
        let ticket = SnapshotTicket::new(raw);
        let id = slot.slot;
        match placed.sender.snapshot(id, ticket, region) {
            Ok(()) => {
                slot.pending_snapshots.push(PendingSnapshotTicket {
                    ticket,
                    region,
                    retried: false,
                    waiting_for_keep_image: false,
                    on_answer,
                });
                if placed.executor.inline().is_some() {
                    let _turned = Self::turn_for(placed, address);
                    Self::drain_snapshots_for(
                        placed,
                        address,
                        &mut self.snapshot_deliveries,
                        &mut self.snapshot_redraws,
                    );
                    if placed
                        .executor
                        .inline()
                        .is_some_and(flui_engine::RasterExecutor::has_pending_snapshots)
                    {
                        placed.owner_turn_owed = true;
                    }
                }
            }
            Err(RasterSendError::Full(_)) => {
                self.snapshot_deliveries
                    .push((on_answer, SnapshotAnswer::Refused(SnapshotRefusal::Busy)));
            }
            Err(_) => {
                self.snapshot_deliveries.push((
                    on_answer,
                    SnapshotAnswer::Refused(SnapshotRefusal::SlotGone),
                ));
            }
        }
    }

    /// Drains snapshot answers for `address`'s slot into
    /// `self.snapshot_deliveries` (and polls an inline executor while a map is
    /// pending).
    pub(crate) fn drain_snapshots(&mut self, address: PresentationAddress) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        if placed
            .executor
            .inline()
            .is_some_and(flui_engine::RasterExecutor::has_pending_snapshots)
        {
            let _turned = Self::turn_for(placed, address);
        }
        Self::drain_snapshots_for(
            placed,
            address,
            &mut self.snapshot_deliveries,
            &mut self.snapshot_redraws,
        );
    }

    /// Owner-turn poll and drain for pending window snapshots across all slots
    /// (both inline and threaded, including hidden or idle windows that run no
    /// frames, ADR-0472 §2, §3).
    pub(super) fn poll_and_drain_snapshots(&mut self) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        if placed
            .executor
            .inline()
            .is_some_and(flui_engine::RasterExecutor::has_pending_snapshots)
        {
            placed.turn_executor();
            if placed
                .executor
                .inline()
                .is_some_and(flui_engine::RasterExecutor::has_pending_snapshots)
            {
                placed.owner_turn_owed = true;
            }
        }
        let pending_addresses: Vec<PresentationAddress> = placed
            .slots
            .iter()
            .filter_map(|(&address, slot)| (!slot.pending_snapshots.is_empty()).then_some(address))
            .collect();
        for address in pending_addresses {
            Self::drain_snapshots_for(
                placed,
                address,
                &mut self.snapshot_deliveries,
                &mut self.snapshot_redraws,
            );
        }
    }

    /// Re-sends any pending snapshots that were waiting on a `keep_image`
    /// frame once a frame of `address` has settled `Presented` (ADR-0472 §2).
    pub(super) fn after_presented_for_snapshots(
        placed: &mut Placed,
        address: PresentationAddress,
        deliver: &mut Vec<SnapshotDelivery>,
        redraws: &mut Vec<Arc<dyn RedrawRequester>>,
    ) {
        let Some(slot) = placed.slots.get_mut(&address) else {
            return;
        };
        if !slot
            .pending_snapshots
            .iter()
            .any(|entry| entry.waiting_for_keep_image)
        {
            return;
        }
        let id = slot.slot;
        let mut sent_any = false;
        let mut kept = Vec::with_capacity(slot.pending_snapshots.len());
        for mut entry in slot.pending_snapshots.drain(..) {
            if !entry.waiting_for_keep_image {
                kept.push(entry);
                continue;
            }
            let Ok(raw) = slot.snapshot_tickets.next() else {
                deliver.push((
                    entry.on_answer,
                    SnapshotAnswer::Refused(SnapshotRefusal::Busy),
                ));
                continue;
            };
            let new_ticket = SnapshotTicket::new(raw);
            entry.ticket = new_ticket;
            entry.waiting_for_keep_image = false;
            match placed.sender.snapshot(id, new_ticket, entry.region) {
                Ok(()) => {
                    sent_any = true;
                    kept.push(entry);
                }
                Err(RasterSendError::Full(_)) => {
                    deliver.push((
                        entry.on_answer,
                        SnapshotAnswer::Refused(SnapshotRefusal::Busy),
                    ));
                }
                Err(_) => {
                    deliver.push((
                        entry.on_answer,
                        SnapshotAnswer::Refused(SnapshotRefusal::SlotGone),
                    ));
                }
            }
        }
        slot.pending_snapshots = kept;
        if sent_any && placed.executor.inline().is_some() {
            let _turned = Self::turn_for(placed, address);
            Self::drain_snapshots_for(placed, address, deliver, redraws);
        }
    }

    /// Drains `address`'s slot snapshot answer record, handling the one
    /// `keep_image` retry on `NoImage`, dropping answers for unknown tickets,
    /// and refusing remaining tickets `SlotGone` if the executor stopped.
    pub(super) fn drain_snapshots_for(
        placed: &mut Placed,
        address: PresentationAddress,
        deliver: &mut Vec<SnapshotDelivery>,
        redraws: &mut Vec<Arc<dyn RedrawRequester>>,
    ) {
        let Some(id) = placed.slots.get(&address).map(|slot| slot.slot) else {
            return;
        };
        let mut raw = Vec::new();
        let _count = placed.sender.drain_snapshots(id, &mut raw);
        let stopped = placed.sender.health() != ExecutorHealth::Running;
        let Some(slot) = placed.slots.get_mut(&address) else {
            return;
        };
        let mut need_redraw = false;
        for SnapshotOutcome { ticket, answer, .. } in raw {
            let Some(pos) = slot
                .pending_snapshots
                .iter()
                .position(|entry| entry.ticket == ticket)
            else {
                // Unknown or already-answered ticket: drop the late answer.
                continue;
            };
            if matches!(answer, SnapshotAnswer::Refused(SnapshotRefusal::NoImage))
                && !slot.pending_snapshots[pos].retried
                && !stopped
            {
                slot.pending_snapshots[pos].retried = true;
                slot.pending_snapshots[pos].waiting_for_keep_image = true;
                slot.keep_image_owed = true;
                need_redraw = true;
                continue;
            }
            let entry = slot.pending_snapshots.remove(pos);
            deliver.push((entry.on_answer, answer));
        }
        if stopped && !slot.pending_snapshots.is_empty() {
            slot.refuse_all_snapshots(SnapshotRefusal::SlotGone, deliver);
        }
        if need_redraw && let Some(redraw) = slot.redraw.as_ref() {
            redraws.push(Arc::clone(redraw));
        }
    }

    /// Whether an inline executor currently has a pending snapshot map and
    /// needs a 1 ms poll turn (ADR-0472 §3).
    pub(super) fn snapshot_poll_at(&self) -> Option<web_time::Instant> {
        if self.executor_died() {
            return None;
        }
        let has_pending = self
            .placed
            .as_ref()?
            .executor
            .inline()?
            .has_pending_snapshots();
        has_pending.then(|| {
            super::super::run_clock::now()
                .checked_add(flui_engine::executor::SNAPSHOT_POLL_INTERVAL)
                .unwrap_or_else(super::super::run_clock::now)
        })
    }
}

/// Converts an engine [`SnapshotAnswer`] into the runtime's GPU-free
/// [`flui_runtime::snapshot::WindowSnapshotAnswer`].
pub(super) fn into_runtime_answer(
    answer: SnapshotAnswer,
) -> flui_runtime::snapshot::WindowSnapshotAnswer {
    use flui_runtime::snapshot::{
        WindowSnapshotAnswer, WindowSnapshotFormat, WindowSnapshotPixels, WindowSnapshotRefusal,
    };

    match answer {
        SnapshotAnswer::Pixels(pixels) => {
            #[expect(
                clippy::wildcard_enum_match_arm,
                reason = "wgpu::TextureFormat has dozens of non-colour formats; only working colour formats are convertible"
            )]
            let format = match pixels.format {
                flui_engine::wgpu::TextureFormat::Rgba8Unorm
                | flui_engine::wgpu::TextureFormat::Rgba8UnormSrgb => {
                    WindowSnapshotFormat::Rgba8Srgb
                }
                flui_engine::wgpu::TextureFormat::Bgra8Unorm
                | flui_engine::wgpu::TextureFormat::Bgra8UnormSrgb => {
                    WindowSnapshotFormat::Bgra8Srgb
                }
                flui_engine::wgpu::TextureFormat::Rgba16Float => WindowSnapshotFormat::Rgba16Float,
                flui_engine::wgpu::TextureFormat::Rgb10a2Unorm => {
                    WindowSnapshotFormat::Rgb10a2Unorm
                }
                _ => return WindowSnapshotAnswer::Refused(WindowSnapshotRefusal::NoImage),
            };
            WindowSnapshotAnswer::Pixels(WindowSnapshotPixels::new(
                format,
                pixels.width,
                pixels.height,
                pixels.bytes,
                pixels.frame.epoch.get(),
            ))
        }
        SnapshotAnswer::Refused(refusal) => WindowSnapshotAnswer::Refused(match refusal {
            SnapshotRefusal::TooLarge => WindowSnapshotRefusal::TooLarge,
            SnapshotRefusal::DeviceLost => WindowSnapshotRefusal::DeviceLost,
            SnapshotRefusal::TimedOut => WindowSnapshotRefusal::TimedOut,
            SnapshotRefusal::SlotGone => WindowSnapshotRefusal::SlotGone,
            SnapshotRefusal::Busy => WindowSnapshotRefusal::Busy,
            SnapshotRefusal::NoImage | _ => WindowSnapshotRefusal::NoImage,
        }),
        _ => WindowSnapshotAnswer::Refused(WindowSnapshotRefusal::NoImage),
    }
}
