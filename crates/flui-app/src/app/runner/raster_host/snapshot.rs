//! Per-window pending snapshot ticket table on [`RasterHost`] (ADR-0472 §1).
//!
//! Each window holds at most [`MAX_PENDING_SNAPSHOTS`] (4) pending tickets.
//! A fifth request is refused [`SnapshotRefusal::Busy`] before anything is
//! sent. On `Detach` or executor stop/death, the owner refuses
//! [`SnapshotRefusal::SlotGone`] for every unanswered ticket in the table,
//! because the executor releases the slot record unread. Every callback is
//! collected into a delivery list and invoked after the host borrow is
//! released (ADR-0287).
//!
//! A ticket the executor refused [`SnapshotRefusal::NoImage`] waits for one
//! frame drawn in full into the window's retained image ([`KeptImageFrame`]),
//! which the window's next frame request asks its UI runtime for though
//! nothing in the tree changed. A window that draws no such frame within
//! [`KEPT_IMAGE_DEADLINE`] (a hidden one, one a scene plugin draws) has the
//! ticket refused `NoImage`, so no ticket holds its place for good.

use std::{sync::Arc, time::Duration};

use flui_engine::executor::{
    ExecutorHealth, MAX_PENDING_SNAPSHOTS, RasterSendError, SnapshotAnswer, SnapshotOutcome,
    SnapshotRefusal, SnapshotTicket,
};
use flui_foundation::{FrameEpoch, PresentationAddress, geometry::DeviceRect};
use flui_platform::RedrawRequester;
use web_time::Instant;

use super::{HostSlot, PlacedExecutor, RasterHost};

/// How long a snapshot refused `NoImage` waits for the frame its one retry
/// needs before the owner refuses it `NoImage` (ADR-0472 §2).
pub(super) const KEPT_IMAGE_DEADLINE: Duration = Duration::from_secs(2);

/// Callback invoked once on the owner's thread with a snapshot answer.
pub(crate) type SnapshotDelivery = (Box<dyn FnOnce(SnapshotAnswer)>, SnapshotAnswer);

/// One pending snapshot request owned by a window's [`HostSlot`].
pub(super) struct PendingSnapshotTicket {
    ticket: SnapshotTicket,
    region: Option<DeviceRect>,
    /// Whether this request has already triggered the one `keep_image` retry
    /// after `NoImage` (ADR-0472 §2).
    retried: bool,
    /// While the ticket waits for the window's [`KeptImageFrame`] to be sent
    /// again, when the owner stops waiting. The executor holds no request of a
    /// waiting ticket.
    waits_until: Option<Instant>,
    on_answer: Box<dyn FnOnce(SnapshotAnswer)>,
}

/// The frame drawn in full into a window's retained image that its waiting
/// snapshots are sent again after (ADR-0472 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum KeptImageFrame {
    /// No snapshot of the window waits for one.
    #[default]
    NotOwed,
    /// The next frame submitted for the window is to be it.
    Owed,
    /// Frame `epoch` was submitted as it: the image is there from the first
    /// frame presented from `epoch` on. A frame submitted before it may still
    /// present after it was asked for, and leaves no image.
    Submitted(FrameEpoch),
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
        self.kept_image = KeptImageFrame::NotOwed;
    }

    /// Whether the next frame submitted for the window must draw in full into
    /// its retained image.
    pub(super) fn owes_kept_image(&self) -> bool {
        self.kept_image == KeptImageFrame::Owed
    }

    /// The executor took frame `epoch` as the one [`Self::owes_kept_image`]
    /// asked for.
    pub(super) fn kept_image_submitted(&mut self, epoch: FrameEpoch) {
        self.kept_image = KeptImageFrame::Submitted(epoch);
    }

    /// Refuses `NoImage` every ticket whose wait for the window's
    /// [`KeptImageFrame`] ended by `now`, and asks for that frame no longer
    /// when no ticket is left waiting.
    fn refuse_overdue_snapshots(&mut self, now: Instant, deliver: &mut Vec<SnapshotDelivery>) {
        let overdue = self.pending_snapshots.extract_if(.., |entry| {
            entry.waits_until.is_some_and(|until| until <= now)
        });
        for entry in overdue {
            deliver.push((
                entry.on_answer,
                SnapshotAnswer::Refused(SnapshotRefusal::NoImage),
            ));
        }
        if self.snapshot_wait_ends().is_none() {
            self.kept_image = KeptImageFrame::NotOwed;
        }
    }

    /// When the first ticket waiting for the window's [`KeptImageFrame`] is
    /// refused; `None` when none waits.
    fn snapshot_wait_ends(&self) -> Option<Instant> {
        self.pending_snapshots
            .iter()
            .filter_map(|entry| entry.waits_until)
            .min()
    }
}

impl RasterHost {
    /// Request a live window snapshot for `address`, routing through the slot's
    /// bounded lifecycle queue (ADR-0472 §1).
    ///
    /// Any immediate answers (such as `Busy`, `SlotGone`, or an inline answer)
    /// are pushed into `self.snapshot_deliveries` so `SharedRasterHost`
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
                    waits_until: None,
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
    /// frames, ADR-0472 §2, §3), then the refusal of every snapshot whose wait for
    /// a kept image ended by `now`.
    pub(super) fn poll_and_drain_snapshots(&mut self, now: Instant) {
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
            if let Some(slot) = placed.slots.get_mut(&address) {
                slot.refuse_overdue_snapshots(now, &mut self.snapshot_deliveries);
            }
        }
    }

    /// Whether `address`'s next frame request must have its UI runtime draw
    /// the held scene over the whole window though nothing in it changed: a
    /// snapshot waits for the image that frame leaves ([`KeptImageFrame`]).
    pub(crate) fn owes_kept_image(&self, address: PresentationAddress) -> bool {
        self.placed
            .as_ref()
            .and_then(|placed| placed.slots.get(&address))
            .is_some_and(HostSlot::owes_kept_image)
    }

    /// Re-sends the snapshots of `address` that wait for its
    /// [`KeptImageFrame`] once frame `presented`, that one or a later one,
    /// presented (ADR-0472 §2).
    pub(super) fn after_presented_for_snapshots(
        placed: &mut PlacedExecutor,
        address: PresentationAddress,
        presented: FrameEpoch,
        deliver: &mut Vec<SnapshotDelivery>,
        redraws: &mut Vec<Arc<dyn RedrawRequester>>,
    ) {
        let Some(slot) = placed.slots.get_mut(&address) else {
            return;
        };
        match slot.kept_image {
            KeptImageFrame::Submitted(epoch) if presented >= epoch => {}
            KeptImageFrame::NotOwed | KeptImageFrame::Owed | KeptImageFrame::Submitted(_) => {
                return;
            }
        }
        slot.kept_image = KeptImageFrame::NotOwed;
        let id = slot.slot;
        let mut sent_any = false;
        let mut kept = Vec::with_capacity(slot.pending_snapshots.len());
        for mut entry in slot.pending_snapshots.drain(..) {
            if entry.waits_until.take().is_none() {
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
            placed.owner_turn_owed |= placed
                .executor
                .inline()
                .is_some_and(flui_engine::RasterExecutor::has_pending_snapshots);
        }
    }

    /// Drains `address`'s slot snapshot answer record, handling the one
    /// `keep_image` retry on `NoImage`, dropping answers for unknown tickets,
    /// and refusing remaining tickets `SlotGone` if the executor stopped.
    pub(super) fn drain_snapshots_for(
        placed: &mut PlacedExecutor,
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
        let mut frame_owed = false;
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
                let now = super::super::run_clock::now();
                slot.pending_snapshots[pos].waits_until =
                    Some(now.checked_add(KEPT_IMAGE_DEADLINE).unwrap_or(now));
                slot.kept_image = KeptImageFrame::Owed;
                frame_owed = true;
                continue;
            }
            let entry = slot.pending_snapshots.remove(pos);
            deliver.push((entry.on_answer, answer));
        }
        if stopped && !slot.pending_snapshots.is_empty() {
            slot.refuse_all_snapshots(SnapshotRefusal::SlotGone, deliver);
        }
        if frame_owed {
            if let Some(redraw) = slot.redraw.as_ref() {
                redraws.push(Arc::clone(redraw));
            }
            // The owner's loop reads the deadline of the wait after a turn: a
            // window that serves no redraw (a hidden one) gives it none.
            placed.owner_turn_owed = true;
        }
    }

    /// When the owner's next turn for the windows' snapshots is due: an inline
    /// executor's pending map is polled every millisecond (ADR-0472 §3), and a
    /// snapshot waiting for a kept image is refused at the end of its wait.
    pub(super) fn snapshot_turn_at(&self) -> Option<Instant> {
        if self.executor_died() {
            return None;
        }
        let placed = self.placed.as_ref()?;
        let poll = placed
            .executor
            .inline()
            .is_some_and(flui_engine::RasterExecutor::has_pending_snapshots)
            .then(|| {
                let now = super::super::run_clock::now();
                now.checked_add(flui_engine::executor::SNAPSHOT_POLL_INTERVAL)
                    .unwrap_or(now)
            });
        let wait_ends = placed
            .slots
            .values()
            .filter_map(HostSlot::snapshot_wait_ends)
            .min();
        super::super::host::merge_wake_deadlines(poll, wait_ends)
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
