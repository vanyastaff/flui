//! A frame's submission to a slot and the settlement of what the executor
//! answers, inline or from a raster thread.

use std::num::NonZeroUsize;

use super::{PendingFrame, PlacedExecutor, RasterHost, SlotTurn};

use flui_engine::{
    executor::{FrameStatus, RasterCommand, RasterOutcome, SendOutcome},
    surface::SurfaceState,
};
use flui_foundation::panic::FirstPanic;
use flui_foundation::{FrameEpoch, FrameStamp, PresentationAddress};
use flui_layer::{DamageBaseline, ScenePublication, SceneSnapshot, SurfaceKey};
use flui_runtime::sink::SubmitVerdict;

impl RasterHost {
    /// Send `publication`, the frame `epoch` names in its UI runtime's
    /// sequence, to `address`'s slot, measured on `surface`, turn
    /// the executor and answer what became of the frame. A panic of the
    /// frame is held for the window to report to its UI runtime after the
    /// frame ([`RasterSlot::report_frame_panic`](super::RasterSlot::report_frame_panic)); the frame is refused
    /// (`SubmitVerdict::Refused`), and the window's next change draws in full.
    /// A size past the device's limit refuses the frame too, until the
    /// platform announces another size.
    pub(super) fn submit(
        &mut self,
        address: PresentationAddress,
        surface: (u32, u32),
        epoch: FrameEpoch,
        publication: ScenePublication,
    ) -> SubmitVerdict {
        let Some(placed) = self.placed.as_mut() else {
            tracing::error!("BUG: raster host: a frame for a window with no executor");
            return SubmitVerdict::Failed;
        };
        if let Some(slot) = placed.slots.get_mut(&address) {
            slot.last_counters = None;
            slot.last_fault = None;
        }
        // A dead executor takes no frame (ADR-0305 §9): the frame is finished
        // as far as the window can tell, and commits, so input and the agent
        // keep reading the tree while the window draws nothing. Its texture
        // updates are taken into the slot's carry, newest per id, which a
        // replacing executor receives: left in the registry they would keep
        // the window's texture frame owed, a frame every period.
        if placed.sender.health() == flui_engine::executor::ExecutorHealth::Died {
            if let Some(slot) = placed.slots.get_mut(&address)
                && let Some(textures) = &slot.textures
            {
                textures.take_updates_into(&mut slot.carried);
            }
            return SubmitVerdict::NoPresent;
        }
        Self::flush_programs_for_slot(placed, &self.programs, address, &mut self.deferred_panic);
        let Some(generation) = Self::configure(placed, address, surface) else {
            // Past the device's limit, a retry is refused the same way.
            // Otherwise (a zero size, no surface yet) nothing is drawn until
            // the next resize.
            return if Self::size_refused(placed, address, surface) {
                SubmitVerdict::Refused
            } else {
                SubmitVerdict::NotShown
            };
        };
        let slot = placed
            .slots
            .get_mut(&address)
            .expect("BUG: `configure` found the slot");
        let key = SurfaceKey::new(surface, generation);
        let stamp = FrameStamp::new(address, epoch, generation);
        // The images a replaced context kept go first, so the registry's
        // newer frames replace them, folded into the carried buffer. The
        // buffer rides the snapshot to the raster thread, so a texture frame
        // costs its list here; a frame with no update allocates nothing.
        let mut updates = std::mem::take(&mut slot.carried);
        if let Some(textures) = &slot.textures {
            textures.take_updates_into(&mut updates);
        }
        let damage = slot.base.damage_for(
            &publication,
            key,
            updates.changed(),
            &mut placed.texture_damage,
        );
        if !updates.is_empty() {
            Self::renew_popups(&mut placed.popups, address, &publication.scene, &updates);
        }
        Self::keep_popup_scene(
            slot,
            super::popup_slots::PopupScene {
                epoch,
                version: publication.scene.clone(),
                cadence: publication.cadence,
            },
        );
        let shown = publication.scene.id();
        let cadence = publication.cadence;
        let keep_image = slot.owes_kept_image();
        let mut snapshot =
            SceneSnapshot::from_version(stamp, publication.base, damage, publication.scene);
        if keep_image {
            snapshot = snapshot.keep_image(true);
        }
        // The cadence the presentation stated with the frame: the executor samples the frame's
        // tracks on it and draws them again at each later tick (ADR-0439 §3).
        if let Some(cadence) = cadence {
            snapshot = snapshot.cadence(cadence);
        }
        if !updates.is_empty() {
            snapshot = snapshot.textures(updates);
        }
        let id = slot.slot;
        // Told before the thread can present the frame. One the send refuses is
        // over with the wake, which leaves none on the thread.
        let threaded = placed.executor.inline().is_none();
        if threaded {
            slot.surface_target.frame_sent_notify(stamp);
        }
        let receipt = match placed
            .sender
            .send(RasterCommand::Frame { slot: id, snapshot })
        {
            Ok(receipt) => receipt,
            Err(error) => {
                tracing::error!(%error, "raster host: a frame was refused");
                // The texture frames it took from the registry and the carry
                // reached no backend: the window's next frame takes them.
                if let RasterCommand::Frame { snapshot, .. } = error.into_command() {
                    slot.carried = snapshot.textures;
                }
                return SubmitVerdict::Failed;
            }
        };
        if keep_image {
            slot.kept_image_submitted(epoch);
        }
        let frame = PendingFrame {
            epoch,
            shown,
            key,
            tainted: false,
        };
        if threaded {
            return Self::queue(placed, address, frame, receipt);
        }
        // The turn runs code that is not ours; its settlements are drained
        // whatever it did, so a panic leaves none for the next frame to trip
        // over. A panic of the turn itself (a retired scene's `Drop`) is held
        // for the window's report and does not change what the frame became.
        let turned = Self::turn_for(placed, address);
        placed.settlements.clear();
        placed.sender.drain_outcomes(id, &mut placed.settlements);
        let settled_outcome = placed
            .settlements
            .iter()
            .find(|settlement| settlement.epoch == epoch);
        let settled = settled_outcome.map(|settlement| settlement.status);
        let counters = settled_outcome.and_then(|settlement| settlement.counters);
        let fault = settled_outcome.and_then(|settlement| settlement.fault);
        let grant = settled_outcome.and_then(|settlement| settlement.grant);
        let Some(verdict) = Self::settle_one(placed, address, frame, settled, turned) else {
            let slot = placed
                .slots
                .get_mut(&address)
                .expect("BUG: the window an inline frame settled for holds its slot");
            let _logged = slot.panic.contain(move || {
                tracing::error!(?epoch, "raster host: an inline frame settled nothing");
            });
            return SubmitVerdict::Failed;
        };
        if let Some(slot) = placed.slots.get_mut(&address) {
            slot.last_counters = counters;
            slot.last_fault = fault;
            if grant.is_some() {
                slot.present_grant = grant;
            }
        }
        Self::drain_snapshots_for(
            placed,
            address,
            &mut self.snapshot_deliveries,
            &mut self.snapshot_redraws,
        );
        if verdict == SubmitVerdict::Presented {
            Self::after_presented_for_snapshots(
                placed,
                address,
                epoch,
                &mut self.snapshot_deliveries,
                &mut self.snapshot_redraws,
            );
        }
        verdict
    }

    /// Hold `frame`, which a raster thread took with `receipt`, until it
    /// settles: answered [`SubmitVerdict::Queued`], or
    /// [`SubmitVerdict::QueuedReplacing`] naming the frame it took the place
    /// of, which never settles and is no longer held (ADR-0305 §4).
    fn queue(
        placed: &mut PlacedExecutor,
        address: PresentationAddress,
        mut frame: PendingFrame,
        receipt: SendOutcome,
    ) -> SubmitVerdict {
        let slot = placed
            .slots
            .get_mut(&address)
            .expect("BUG: `configure` found the slot");
        let verdict = match receipt {
            SendOutcome::Replaced(replaced) => {
                // The replacement inherits the replaced frame's taint, as it
                // inherits its damage, and presents in its place.
                if let Some(at) = slot.pending.iter().position(|held| held.epoch == replaced) {
                    let held = slot.pending.remove(at);
                    frame.tainted |= held.tainted;
                    let ended = FrameStamp::new(address, replaced, held.key.generation);
                    let ended = flui_platform::SettledFrames::Undrawn(ended);
                    slot.surface_target.frames_settled_notify(ended);
                }
                SubmitVerdict::QueuedReplacing(replaced)
            }
            SendOutcome::Accepted | SendOutcome::Configured(_) | SendOutcome::Unconfigured => {
                SubmitVerdict::Queued
            }
        };
        slot.pending.push(frame);
        verdict
    }

    /// What `frame` of `address`'s window became, once the executor settled
    /// it `settled` in a turn that `turned`, with the slot's base moved to
    /// what the screen now holds; `None` when nothing settled it and nothing
    /// refuses it.
    pub(super) fn settle_one(
        placed: &mut PlacedExecutor,
        address: PresentationAddress,
        frame: PendingFrame,
        settled: Option<FrameStatus>,
        turned: SlotTurn,
    ) -> Option<SubmitVerdict> {
        let PendingFrame {
            shown,
            key,
            tainted,
            ..
        } = frame;
        let id = placed.slots.get(&address)?.slot;
        // No surface the GPU takes, or no size it draws at: the frame is
        // refused, and nothing until the window's next change (or a rebuilt
        // device) asks again. Retried, the frame would meet the same refusal.
        let stuck = settled != Some(FrameStatus::Presented)
            && (placed
                .sender
                .slot_status(id)
                .is_some_and(|record| record.surface.state == SurfaceState::Rejected)
                || Self::size_refused(placed, address, key.size));
        let slot = placed.slots.get_mut(&address)?;
        if turned == SlotTurn::Panicked {
            let verdict = match settled {
                // The render itself panicked, which the executor settles as
                // a retry. Refused: a renderer that panics on this scene
                // panics on its retry too, and the window's next change
                // draws again.
                Some(FrameStatus::Retry) | None => SubmitVerdict::Refused,
                // A command before the frame panicked (a resize, an upload)
                // and the frame settled otherwise: what it became stands, so
                // a stale surface is retried and applies what is still
                // pending. Once per surface: another frame on it that meets
                // the panic again (the retry, or one queued behind the first)
                // is the size's or the driver's failure, not the moment's,
                // and the window's next change tries it again.
                Some(FrameStatus::SurfaceStale) if slot.stale_panic == Some(key) => {
                    SubmitVerdict::Refused
                }
                Some(verdict) => {
                    let verdict = Self::verdict(&mut slot.base, verdict, shown, key);
                    slot.stale_panic = (verdict == SubmitVerdict::SurfaceStale).then_some(key);
                    verdict
                }
            };
            // The image may be torn or miss an upload: the next frame is
            // drawn in full.
            slot.base.forget();
            return Some(verdict);
        }
        match settled {
            // Nothing settled says nothing of the surface.
            None => {}
            // A frame held when its slot's panic was taken may have met the
            // panic and lost its mark: settled stale, it counts as the
            // panicked frame does.
            Some(FrameStatus::SurfaceStale) if tainted => {
                if slot.stale_panic == Some(key) {
                    slot.base.forget();
                    return Some(SubmitVerdict::Refused);
                }
                slot.stale_panic = Some(key);
            }
            // Any other settlement ends the surface's retry.
            Some(_) => slot.stale_panic = None,
        }
        if stuck {
            slot.base.forget();
            return Some(SubmitVerdict::Refused);
        }
        Some(Self::verdict(&mut slot.base, settled?, shown, key))
    }

    /// Drain what a raster thread settled of `address`'s frames into
    /// `into`, each with the verdict its UI runtime settles it with
    /// (`UiRuntime::settle_frame`). A frame whose turn panicked (its
    /// settlement's mark) settles as a panicked one, its panic held for the window's
    /// report; a frame settled with no record of it held (one the
    /// owner forgot on a detach) is dropped. An inline executor settles each
    /// frame in its own submit and leaves nothing here.
    #[cfg_attr(
        all(
            any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
            not(all(test, feature = "testing"))
        ),
        expect(dead_code, reason = "only the desktop loop turns a raster thread")
    )]
    pub(crate) fn drain_settled(
        &mut self,
        address: PresentationAddress,
        into: &mut Vec<flui_runtime::sink::FrameSettlement>,
    ) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        if placed.executor.inline().is_some() {
            return;
        }
        let Some(id) = placed.slots.get(&address).map(|slot| slot.slot) else {
            return;
        };
        let mut settlements = std::mem::take(&mut placed.settlements);
        settlements.clear();
        // The slot's failure is taken with its settlements, under one lock,
        // for its payload, which the window reports. Which frame a panic came
        // with is each settlement's own mark; taking the panic ends the mark,
        // so a frame held now and not settled in this drain may settle
        // unmarked though the panic came with its turn (or with a command
        // before it): it is tainted, its settlement does not move the base,
        // and settled stale it counts toward the surface's retry.
        let failure = placed
            .sender
            .drain_outcomes_and_failure(id, &mut settlements);
        // Read after the drain, which settles what the death left in the
        // inboxes: a death the drain saw is seen here.
        let died = placed.sender.health() == flui_engine::executor::ExecutorHealth::Died;
        let slot = placed
            .slots
            .get_mut(&address)
            .expect("BUG: the window whose slot drained still holds it");
        let panicked = Self::hold_slot_failure(
            slot,
            failure,
            FirstPanic::new(),
            placed.sender.device().painter_epoch,
        ) == SlotTurn::Panicked;
        if panicked {
            for held in &mut slot.pending {
                held.tainted |= !settlements
                    .iter()
                    .any(|settlement| settlement.epoch == held.epoch);
            }
        }
        let turned = |settlement: &RasterOutcome| {
            if settlement.panicked {
                SlotTurn::Panicked
            } else {
                SlotTurn::Clean
            }
        };
        // A frame drawn after a panicked one of this drain was drawn over its
        // image, which may be torn or miss an upload: it does not move the
        // base either (after a panicked render, whose next frame the executor
        // draws in full anyway, that costs one more full frame).
        let mut torn = false;
        let mut presented: Option<FrameEpoch> = None;
        for settlement in &settlements {
            torn |= settlement.panicked;
            let Some(slot) = placed.slots.get_mut(&address) else {
                break;
            };
            let Some(at) = slot
                .pending
                .iter()
                .position(|held| held.epoch == settlement.epoch)
            else {
                let epoch = settlement.epoch;
                let _logged = slot.panic.contain(move || {
                    tracing::warn!(
                        ?epoch,
                        "raster host: a settlement for a frame the window does not hold"
                    );
                });
                continue;
            };
            let frame = slot.pending.remove(at);
            if settlement.grant.is_some() {
                slot.present_grant = settlement.grant;
            }
            let forget = frame.tainted || torn;
            let verdict = Self::settle_one(
                placed,
                address,
                frame,
                Some(settlement.status),
                turned(settlement),
            )
            .unwrap_or(SubmitVerdict::Failed);
            if forget && let Some(slot) = placed.slots.get_mut(&address) {
                slot.base.forget();
            }
            // After the death no later frame shows the tree: one that will not
            // be shown (the executor's own `Failed` at the death, a stale or
            // withheld one) is finished with nothing to present, so it commits
            // and its held input replays (ADR-0305 §9).
            let shown = matches!(verdict, SubmitVerdict::Presented | SubmitVerdict::NoPresent);
            let verdict = if died && !shown {
                SubmitVerdict::NoPresent
            } else {
                verdict
            };
            if verdict == SubmitVerdict::Presented {
                presented = presented.max(Some(settlement.epoch));
            }
            into.push(
                flui_runtime::sink::FrameSettlement::new(address, settlement.epoch, verdict)
                    .counters(settlement.counters)
                    .fault(settlement.fault),
            );
        }
        // A dead executor's frames still held never settle, or settle only
        // if a wedged render returns: the window settles them now, as
        // finished with nothing to present, so its UI runtime commits the
        // tree they were painted from and the input held for that commit
        // replays. The window is quarantined, not closed (ADR-0305 §9): its
        // frames go on against the current tree while it draws nothing. A
        // settlement the thread still sends for one of them is a frame the
        // window no longer holds.
        if died
            && let Some(slot) = placed.slots.get_mut(&address)
            && !slot.pending.is_empty()
        {
            slot.base.forget();
            into.extend(slot.pending.drain(..).map(|frame| {
                flui_runtime::sink::FrameSettlement::new(
                    address,
                    frame.epoch,
                    SubmitVerdict::NoPresent,
                )
            }));
        }
        // After a panic the next frame the window asks for draws in full,
        // whatever settled clean in this drain.
        if panicked && let Some(slot) = placed.slots.get_mut(&address) {
            slot.base.forget();
        }
        Self::drain_snapshots_for(
            placed,
            address,
            &mut self.snapshot_deliveries,
            &mut self.snapshot_redraws,
        );
        if let Some(presented) = presented {
            Self::after_presented_for_snapshots(
                placed,
                address,
                presented,
                &mut self.snapshot_deliveries,
                &mut self.snapshot_redraws,
            );
        }
        placed.settlements = settlements;
    }

    /// Drain late GPU fault answers for already-settled frames of `address`'s
    /// slot into `into` (browser WebGPU error scopes, ADR-0460 §1, §2).
    ///
    /// On an inline executor, turns the executor first when late scope answers
    /// are waiting so ready events move into the slot's record before the
    /// drain; when a fault drained, forgets the slot's base so the recovery
    /// frame draws in full.
    pub(crate) fn drain_late_faults(
        &mut self,
        address: PresentationAddress,
        into: &mut Vec<flui_engine::executor::LateFrameFault>,
    ) {
        let Some(placed) = self.placed.as_mut() else {
            return;
        };
        if placed.executor.inline().is_some() && placed.sender.has_pending_late_answers() {
            let _turned = Self::turn_for(placed, address);
        }
        let Some(id) = placed.slots.get(&address).map(|slot| slot.slot) else {
            return;
        };
        let before = into.len();
        let _drained = placed.sender.drain_late_faults(id, into);
        if into.len() == before {
            return;
        }
        let is_inline = placed.executor.inline().is_some();
        let painters = placed.sender.device().painter_epoch;
        let failure = (!is_inline)
            .then(|| placed.sender.take_failure(id))
            .flatten();
        if let Some(slot) = placed.slots.get_mut(&address) {
            slot.base.forget();
            if failure.is_some() {
                let _turned = Self::hold_slot_failure(slot, failure, FirstPanic::new(), painters);
            }
        }
    }

    /// Move the GPU times the executor holds for `address`'s slot into
    /// `into` (ADR-0388), and tell the window of them
    /// (`SurfaceTarget::frame_gpu_time_notify`); a window with no slot has none.
    pub(super) fn drain_gpu_times(
        &self,
        address: PresentationAddress,
        into: &mut Vec<flui_foundation::GpuFrameTime>,
    ) {
        let Some(placed) = self.placed.as_ref() else {
            return;
        };
        if let Some(slot) = placed.slots.get(&address) {
            let held = into.len();
            let _drained = placed.sender.drain_gpu_times(slot.slot, into);
            for time in &into[held..] {
                slot.surface_target.frame_gpu_time_notify(*time);
            }
        }
    }

    /// Move the time lines the executor holds of the frames of `address`'s slot into `into`
    /// and return how many sets the slot's inbox dropped before this drain (ADR-0603 §3); a
    /// window with no slot has none.
    pub(crate) fn drain_timings(
        &self,
        address: PresentationAddress,
        into: &mut Vec<flui_foundation::FrameTiming>,
    ) -> u64 {
        let Some(placed) = self.placed.as_ref() else {
            return 0;
        };
        if let Some(slot) = placed.slots.get(&address) {
            placed.sender.drain_timings_with_dropped(slot.slot, into).1
        } else {
            0
        }
    }

    /// The ticks `address`'s window drew its motion tracks at, over every slot it had.
    pub(super) fn track_ticks(
        &self,
        address: PresentationAddress,
    ) -> Option<flui_layer::TrackTicks> {
        let placed = self.placed.as_ref();
        let slot = placed.and_then(|placed| Some((placed.slots.get(&address)?, &placed.sender)));
        match slot {
            Some((slot, sender)) => Some(slot.track_ticks(sender)),
            None => self.carried.get(&address).map(|carried| carried.ticks),
        }
    }

    /// Take the executor's report that `address`'s slot drew its scene with every track
    /// settled (ADR-0439 §6), once.
    pub(super) fn take_track_settled(
        &self,
        address: PresentationAddress,
    ) -> Option<flui_layer::TrackSettled> {
        let placed = self.placed.as_ref()?;
        let slot = placed.slots.get(&address)?;
        placed.sender.take_track_settled(slot.slot)
    }

    /// Take the executor's report that a tick of `address`'s scene could not be drawn, so its
    /// tracks move on with the window's next frame alone (ADR-0439 §3), once.
    pub(super) fn take_tracks_cut(&self, address: PresentationAddress) -> bool {
        self.placed.as_ref().is_some_and(|placed| {
            let slot = placed.slots.get(&address);
            slot.is_some_and(|slot| placed.sender.take_tracks_cut(slot.slot))
        })
    }

    /// Take the executor's report that the image `address`'s window shows lacks glyphs the next
    /// draw of its scene has (ADR-0511 §2), once.
    pub(super) fn take_redraw_owed(&self, address: PresentationAddress) -> bool {
        self.placed.as_ref().is_some_and(|placed| {
            let slot = placed.slots.get(&address);
            slot.is_some_and(|slot| placed.sender.take_redraw_owed(slot.slot))
        })
    }

    /// Take the raster counters of `address`'s last inline frame, if any.
    pub(super) fn take_last_counters(
        &mut self,
        address: PresentationAddress,
    ) -> Option<flui_foundation::RasterCounters> {
        self.placed
            .as_mut()?
            .slots
            .get_mut(&address)?
            .last_counters
            .take()
    }

    /// What `address`'s last presented frame was presented with (ADR-0462
    /// §3); `None` for a window with no slot or that presented no frame yet.
    pub(crate) fn present_grant(
        &self,
        address: PresentationAddress,
    ) -> Option<flui_engine::PresentGrant> {
        self.placed.as_ref()?.slots.get(&address)?.present_grant
    }

    /// Whether the host paces `address`'s frames by the refresh period
    /// (ADR-0462 §2): the display paces its surface and its last frame
    /// presented in a mode whose present does not wait for the refresh
    /// (`Mailbox`, `Immediate`). A compositor-paced window is paced by the
    /// compositor's frame callback, and a window that presented nothing yet
    /// by its present, as under `Fifo`.
    #[cfg(all(
        not(target_os = "android"),
        not(target_os = "ios"),
        not(target_arch = "wasm32")
    ))]
    pub(crate) fn paces_by_refresh(&self, address: PresentationAddress) -> bool {
        let Some(slot) = self
            .placed
            .as_ref()
            .and_then(|placed| placed.slots.get(&address))
        else {
            return false;
        };
        slot.pacing == flui_platform::FramePacing::Display
            && slot
                .present_grant
                .is_some_and(|grant| !grant.mode.waits_for_refresh())
    }

    /// What the GPU refused of `address`'s last inline frame, taken once.
    pub(super) fn take_last_fault(
        &mut self,
        address: PresentationAddress,
    ) -> Option<flui_foundation::GpuFault> {
        self.placed
            .as_mut()?
            .slots
            .get_mut(&address)?
            .last_fault
            .take()
    }

    /// How many frames of `address`'s window its sink may hold unsettled
    /// ([`in_flight_limit`](super::in_flight_limit)); one for a window with no slot, whose frames
    /// are refused.
    pub(super) fn in_flight_limit(&self, address: PresentationAddress) -> NonZeroUsize {
        self.placed
            .as_ref()
            .and_then(|placed| placed.slots.get(&address))
            .map_or(NonZeroUsize::MIN, |slot| slot.in_flight_limit)
    }

    /// Whether the in-flight floor of `address`'s presentation still guards
    /// a settlement (ADR-0305 §5): `false` only once a raster thread has
    /// settled every frame it holds of the window and its wake has returned
    /// after them, so the window was asked for the frame that drains them,
    /// which its host delivers once the window can take one: woken at the
    /// floor's pace before then, the loop would only ask the other windows
    /// for frames they do not owe. Inline, with no slot, with a frame still
    /// on the thread, or with a settlement whose wake has not returned (it
    /// has not run yet, or a requester panicked), the floor stands.
    #[cfg_attr(
        target_arch = "wasm32",
        expect(
            dead_code,
            reason = "the web runs its raster inline, where no threaded floor is owed"
        )
    )]
    pub(crate) fn floor_owed(&self, address: PresentationAddress) -> bool {
        let Some(placed) = self.placed.as_ref() else {
            return true;
        };
        if placed.executor.inline().is_some() {
            return true;
        }
        let Some(slot) = placed.slots.get(&address) else {
            return true;
        };
        slot.pending.is_empty() || placed.sender.announced_outcomes(slot.slot) < slot.pending.len()
    }

    /// Whether `address`'s window holds frames a raster thread has not
    /// settled yet.
    #[cfg_attr(
        all(
            any(target_os = "android", target_os = "ios", target_arch = "wasm32"),
            not(all(test, feature = "testing"))
        ),
        expect(dead_code, reason = "only the desktop loop turns a raster thread")
    )]
    pub(crate) fn has_pending(&self, address: PresentationAddress) -> bool {
        self.placed
            .as_ref()
            .and_then(|placed| placed.slots.get(&address))
            .is_some_and(|slot| !slot.pending.is_empty())
    }

    /// The surface target of `address`'s window while no frame of it waits on
    /// a raster thread: every frame it delivered has presented or never will,
    /// which its host is told (`SurfaceTarget::frames_settled_notify`).
    #[cfg_attr(
        any(
            target_arch = "wasm32",
            all(not(test), any(target_os = "android", target_os = "ios"))
        ),
        expect(dead_code, reason = "only the desktop loop turns a raster thread")
    )]
    pub(crate) fn settled_target(
        &self,
        address: PresentationAddress,
    ) -> Option<std::sync::Arc<dyn flui_platform::SurfaceTarget>> {
        let slot = self.placed.as_ref()?.slots.get(&address)?;
        slot.pending
            .is_empty()
            .then(|| std::sync::Arc::clone(&slot.surface_target))
    }

    /// What a settled frame of `version`, drawn on `surface`, became, with
    /// the slot's base moved to what the screen now holds.
    pub(super) fn verdict(
        base: &mut DamageBaseline,
        verdict: FrameStatus,
        version: flui_layer::SceneVersionId,
        surface: SurfaceKey,
    ) -> SubmitVerdict {
        match verdict {
            FrameStatus::Presented => {
                base.set_shown(version, surface);
                SubmitVerdict::Presented
            }
            FrameStatus::NoPresent => {
                base.set_shown(version, surface);
                SubmitVerdict::NoPresent
            }
            FrameStatus::NotShown => SubmitVerdict::NotShown,
            FrameStatus::Retry => SubmitVerdict::Retry,
            FrameStatus::SurfaceStale => {
                // The surface the image was on is gone.
                base.forget();
                SubmitVerdict::SurfaceStale
            }
            FrameStatus::DeviceLost => {
                // The image went with the device: the next frame is drawn in full.
                base.forget();
                SubmitVerdict::DeviceLost
            }
            FrameStatus::Failed => SubmitVerdict::Failed,
        }
    }
}
