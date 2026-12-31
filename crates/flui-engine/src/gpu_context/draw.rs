//! The one sequence every frame of a slot runs, of a window and of an offscreen slot alike:
//! [`GpuContext::draw_slot`] and its steps.

use std::sync::Arc;

use flui_foundation::{FrameEpoch, FrameStamp, RasterSteps, panic::FirstPanic};
use flui_layer::{DamageRegion, FullReason, Scene, TrackTime};

use super::{
    DrawClock, GpuContext, not_attached, offscreen_bytes,
    refusal::PreparedFrame,
    scene_images, slot_device,
    slots::{ContextSlot, SlotRecord},
};
use crate::{
    device::{
        domain::DeviceDomain, error_scopes::FrameScopeCollector, phases::PhaseClock,
        timestamps::GpuTimestamps,
    },
    error::{Error, Result},
    executor::{FontReset, PresentOutcome, SlotId},
    frame::{
        painter_reports::{SlotFrame, SlotReport},
        protocol::{FrameMeasure, RasterCounters},
    },
    painter::FramePainter,
    resources::external_textures::ExternalTextureRegistry,
    surface::slot::{SlotFormats, WindowDraw},
};

/// What a slot's frame draws ([`GpuContext::draw_slot`]).
#[derive(Clone, Copy)]
pub(super) enum SlotDraw {
    /// A frame or a tick the executor settles, of either kind of slot:
    /// `frame` stamps it, `damage` is what it owes on top of the slot's debt,
    /// and its tracks are sampled at `at`.
    Frame {
        damage: DamageRegion,
        frame: FrameStamp,
        at: TrackTime,
    },
    /// A headless capture into an offscreen slot: drawn whole, untimed,
    /// its tracks sampled at `at`.
    Capture { at: TrackTime },
    /// A scene lent to a window outside its frames
    /// (`RasterExecutor::render_immediate`), with the fonts it carries.
    Lent { font_reset: FontReset },
}

/// What a draw of a slot draws into.
struct DrawTarget {
    format: wgpu::TextureFormat,
    /// In pixels.
    size: (u32, u32),
    /// The formats a window's frames take, whose pipelines are ordered ahead of the draw.
    window: Option<SlotFormats>,
}

/// What a draw that returned answers: its outcome, and its counters where a report is due.
type Drawn = Result<(PresentOutcome, Option<RasterCounters>)>;

impl GpuContext {
    /// Draws `scene` into `slot` as `draw` asks ([`Self::draw_once`]). A frame that unwinds in
    /// a display list or an effect layer is drawn again at once without it, by a painter made
    /// anew, and that draw's answer is the frame's (ADR-0540 §3). A capture and a lent scene
    /// leave nothing out: their caller waits for the pixels of this scene.
    ///
    /// # Errors
    /// As [`Self::draw_once`].
    ///
    /// # Panics
    /// As [`Self::draw_once`].
    pub(super) fn draw_slot(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        draw: SlotDraw,
    ) -> Result<PresentOutcome> {
        let _engine = self.domain.enter();
        if let SlotDraw::Frame { .. } = draw
            && let Some(record) = self.slots.get_mut(slot)
        {
            record.poisoned.begin_frame();
        }
        let drawn = self.draw_until_answered(slot, scene, draw);
        // Work wgpu finds invalid may be so because the device is gone.
        if matches!(drawn, Err(Error::Gpu { .. })) && self.domain.finds_a_loss() {
            return Err(Error::DeviceLost);
        }
        drawn
    }

    fn draw_until_answered(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        draw: SlotDraw,
    ) -> Result<PresentOutcome> {
        loop {
            if let Some(outcome) = self.draw_once(slot, scene, draw)? {
                return Ok(outcome);
            }
            // Many draws may take longer than an owner waits for a thread that shows nothing.
            crate::pulse::beat();
        }
    }

    /// One draw of `scene` into `slot` as `draw` asks. Every frame of a slot runs
    /// this one sequence: a window's frame and tick, a scene lent to a
    /// window, an offscreen slot's frame and tick and a headless capture.
    ///
    /// 1. A device lost or being rebuilt, a slot not attached and a draw the
    ///    slot does not take are refused before any work; a window with no surface to
    ///    draw into answers [`PresentOutcome::NotShown`].
    /// 2. With texture writes waiting, a frame the submission ledger
    ///    refuses is refused before it writes them.
    /// 3. The slot's uploads and the setup of the painter and the
    ///    presentation blitter run under an error window of their own
    ///    ([`Self::prepare_frame`]).
    /// 4. The slot draws through its [`FrameProtocol::run`]: its submission
    ///    scope holds the frame's error window, whose fault is read before
    ///    anything commits, and its cleanup finishes the painter's frame on
    ///    every exit. A frame that returned reports what it did.
    /// 5. The slot's external textures come back from the painter on every
    ///    exit. A frame that unwound lets the painter go; one the device
    ///    refused also lets the slot's textures go (ADR-0460 §2); any other
    ///    puts the painter back. Texture writes no presented frame carried
    ///    are flushed.
    ///
    /// # Errors
    /// [`Error::DeviceLost`] on a lost device; [`Error::InvalidRenderTarget`]
    /// for a slot not attached or one `draw` does not reach;
    /// [`Error::InvalidTargetSize`] for an offscreen slot without a target;
    /// the ledger's refusal; [`Error::Gpu`] when the device refused the
    /// frame's setup or work; the frame's own errors.
    ///
    /// # Panics
    /// A panic of the frame is resumed once its cleanup ran (ADR-0305 §7).
    ///
    /// [`FrameProtocol::run`]: crate::frame::protocol::FrameProtocol::run
    fn draw_once(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        draw: SlotDraw,
    ) -> Result<Option<PresentOutcome>> {
        if self.rebuilding || self.domain.is_lost() {
            return Err(Error::DeviceLost);
        }
        // Before the frame's formats are read: it may have the surface configured anew.
        if let Some((window, gpu)) = self.window_slot(slot) {
            window.fit_native_views(&gpu)?;
        }
        let Some(target) = self.draw_target(slot, draw)? else {
            return Ok(Some(PresentOutcome::NotShown));
        };
        // Ordered before the frame asks: what it does not get to itself, a
        // thread builds beside it.
        if let Some(formats) = target.window {
            self.warm_frame(slot, formats);
        }
        self.admit_texture_writes(slot)?;
        let mut scopes = self.error_scopes_of(slot, draw);
        let mut prepared =
            match self.prepare_frame(slot, target.format, target.size, scopes.as_mut()) {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.settle_error_scopes(scopes, false);
                    return Err(error);
                }
            };
        if let SlotDraw::Frame { .. } = draw {
            self.swap_poisoned(slot, &mut prepared.painter);
        }
        // From here the painter is out of `self`: a panic before its frame
        // returns it through `drop_torn_painter`, which keeps its ledger.
        let mut caught = FirstPanic::new();
        let lent =
            caught.contain(|| self.lend_to_painter(slot, scene, draw, &mut prepared.painter));
        let Some(own_textures) = lent else {
            self.unwind_before_the_frame(slot, draw, prepared, scopes, caught);
        };
        #[cfg(test)]
        self.lend_submit_faults(&mut prepared.painter);
        // One clock for this draw alone (ADR-0459 §2): a lent frame, or a
        // frame that was not shown, keeps its steps out of the report of the
        // frame after it.
        let mut clock = PhaseClock::default();
        let drawn = caught.contain(|| {
            let _frame = frame_span(slot, draw).entered();
            prepared.painter.resize(target.size.0, target.size.1);
            self.draw_prepared(
                slot,
                scene,
                draw,
                &mut prepared,
                scopes.as_mut(),
                &mut clock,
            )
        });
        let presented = matches!(drawn, Some(Ok((PresentOutcome::Presented, _))));
        self.settle_error_scopes(scopes, presented);
        let PreparedFrame {
            wrote,
            mut painter,
            blit,
        } = prepared;
        self.blit = Some(blit);
        #[cfg(test)]
        self.take_back_submit_faults(&mut painter);
        self.take_back_textures(slot, &mut painter, own_textures);
        if let SlotDraw::Frame { .. } = draw {
            self.swap_poisoned(slot, &mut painter);
        }
        scene_images::take_back(&mut self.slots, &mut painter);
        #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
        {
            let printed = painter.print_recordings(None);
            self.printed = printed.filter(|_| drawn.is_some());
        }
        self.hold_cut_panic(slot, draw, &mut painter, &mut caught);
        let Some(drawn) = drawn else {
            let mut clean = self.drop_torn_painter(painter, &mut caught);
            self.after_unwound_fault(slot, &mut caught);
            clean &= self.domain.frame_errors().unwound().is_none();
            if wrote {
                clean &= caught.contain(|| self.flush_texture_writes()).is_some();
            }
            if self.unwound_with_the_device(&mut caught) {
                return Err(Error::DeviceLost);
            }
            if clean
                && matches!(draw, SlotDraw::Frame { .. })
                && self.leave_out_poisoned(slot, scene.version(), &mut caught)
            {
                return Ok(None);
            }
            caught.resume();
            unreachable!("BUG: a contained call that did not return holds its panic")
        };
        if let Err(Error::Gpu { fault, .. }) = &drawn {
            let fault = *fault;
            self.reset_faulted_painter(slot, painter, &mut caught, fault);
            if wrote {
                let _flushed = caught.contain(|| self.flush_texture_writes());
            }
            self.resume_refused(caught, fault);
            return drawn.map(|(outcome, _)| Some(outcome));
        }
        self.painter = Some(painter);
        if wrote && !presented {
            self.flush_texture_writes();
        }
        // Of a tessellation in a capture, or of a subscriber told of one.
        caught.resume();
        let (outcome, counters) = drawn?;
        if let Some(mut counters) = counters
            && let Some(record) = self.slots.get_mut(slot)
        {
            // Written after the present, which `FrameProtocol::run` has
            // folded no counters for: the draw's clock covers it.
            counters.phases = clock.phases();
            record.unread_counters = Some(counters);
            if let SlotDraw::Frame { frame, .. } = draw
                && let Some(line) = record.time_line.as_mut()
            {
                line.unread_steps = Some(RasterSteps::new(frame.epoch, clock.spans().to_vec()));
            }
        }
        Ok(Some(outcome))
    }

    /// What `draw` draws into on `slot`; `None` for a window with no surface to draw into.
    ///
    /// # Errors
    /// [`Error::InvalidRenderTarget`] for a slot not attached or one `draw` does not reach;
    /// [`Error::InvalidTargetSize`] for an offscreen slot without a target.
    fn draw_target(&self, slot: SlotId, draw: SlotDraw) -> Result<Option<DrawTarget>> {
        let mut formats = None;
        let target = match (self.slots.get(slot).map(|record| &record.target), draw) {
            (Some(ContextSlot::Window(window)), SlotDraw::Frame { .. } | SlotDraw::Lent { .. }) => {
                formats = window.formats();
                window.target_format()
            }
            (
                Some(ContextSlot::Offscreen(entry)),
                SlotDraw::Frame { .. } | SlotDraw::Capture { .. },
            ) => Some(entry.target_format()?),
            (Some(ContextSlot::Standing(entry)), SlotDraw::Frame { .. }) => {
                Some(entry.target_format())
            }
            (Some(ContextSlot::Standing(_)), SlotDraw::Capture { .. } | SlotDraw::Lent { .. }) => {
                return Err(Error::InvalidRenderTarget {
                    reason: "a standing image is drawn by its frames alone",
                });
            }
            (Some(ContextSlot::Window(_)), SlotDraw::Capture { .. }) => {
                return Err(Error::InvalidRenderTarget {
                    reason: "the slot is a window slot, which is not read back",
                });
            }
            (Some(ContextSlot::Offscreen(_)), SlotDraw::Lent { .. }) | (None, _) => {
                return Err(not_attached());
            }
        };
        Ok(target.map(|(format, size)| DrawTarget {
            format,
            size,
            window: formats,
        }))
    }

    /// Asks the submission ledger for a frame ahead of `slot`'s texture writes, only where some
    /// are pending: under a saturated ledger a `write_texture` nothing submits would pile up
    /// staging bytes, and a frame without one still has its protocol skip it first.
    fn admit_texture_writes(&self, slot: SlotId) -> Result<()> {
        let pending = self
            .slots
            .get(self.slots.texture_owner(slot))
            .and_then(|record| record.textures.as_ref())
            .is_some_and(|kept| kept.has_pending_writes(&self.domain));
        if pending {
            self.domain.admits_frame()?;
        }
        Ok(())
    }

    /// What collects the error scopes of `draw`: a frame on a device that answers through them.
    fn error_scopes_of(&self, slot: SlotId, draw: SlotDraw) -> Option<FrameScopeCollector> {
        let SlotDraw::Frame { frame, .. } = draw else {
            return None;
        };
        if !self.domain.uses_error_scopes() {
            return None;
        }
        self.slots
            .get(slot)
            .map(|record| FrameScopeCollector::new(Arc::clone(&record.scope_answers), frame.epoch))
    }

    /// Lets the draw's error scopes go to their answers, which confirm a clean frame only of a
    /// draw that `presented`.
    #[cfg_attr(
        any(not(test), target_arch = "wasm32"),
        expect(
            clippy::needless_pass_by_ref_mut,
            clippy::unused_self,
            reason = "a native test keeps the scopes' futures to drive them"
        )
    )]
    fn settle_error_scopes(&mut self, scopes: Option<FrameScopeCollector>, presented: bool) {
        let Some(scopes) = scopes else {
            return;
        };
        if !presented {
            scopes.mark_not_presented();
        }
        #[cfg(all(test, not(target_arch = "wasm32")))]
        {
            let mut scopes = scopes;
            self.faults.pending_scope_tasks.extend(scopes.take_tasks());
        }
    }

    /// Makes `painter`, checked out of the context, ready for a draw of `slot`: it is lent the
    /// scenes' images and the slot's textures, and its tick and its tracks' time are set.
    /// Answers the painter's own textures, for [`Self::take_back_textures`].
    fn lend_to_painter(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        draw: SlotDraw,
        painter: &mut FramePainter,
    ) -> Option<ExternalTextureRegistry> {
        // Lent before the draw begins, so the draw's tick stamps them.
        scene_images::lend(&mut self.slots, painter, Some(slot));
        self.begin_draw(painter);
        #[cfg(test)]
        assert!(
            !self.faults.take_draw_setup_panic(),
            "injected panic between the painter's checkout and its frame"
        );
        painter.sample_tracks_at(match draw {
            SlotDraw::Frame { at, .. } | SlotDraw::Capture { at } => at,
            SlotDraw::Lent { .. } => TrackTime::REST,
        });
        painter.show_no_native_views();
        #[cfg(all(feature = "testing", not(target_arch = "wasm32")))]
        let _none = painter.print_recordings(self.printed.take());
        self.note_lineage(slot, scene.version(), painter);
        painter.set_active_slot(Some(slot));
        self.lend_textures(slot, painter)
    }

    /// Cleans up after a panic between the painter's checkout and its frame, and resumes it.
    #[cold]
    fn unwind_before_the_frame(
        &mut self,
        slot: SlotId,
        draw: SlotDraw,
        prepared: PreparedFrame,
        scopes: Option<FrameScopeCollector>,
        mut caught: FirstPanic,
    ) -> ! {
        let PreparedFrame {
            wrote,
            mut painter,
            blit,
        } = prepared;
        if let SlotDraw::Frame { .. } = draw {
            self.swap_poisoned(slot, &mut painter);
        }
        painter.set_active_slot(None);
        scene_images::take_back(&mut self.slots, &mut painter);
        self.settle_error_scopes(scopes, false);
        self.blit = Some(blit);
        let _went = self.drop_torn_painter(painter, &mut caught);
        self.after_unwound_fault(slot, &mut caught);
        if wrote {
            let _flushed = caught.contain(|| self.flush_texture_writes());
        }
        caught.resume();
        unreachable!("BUG: a contained call that did not return holds its panic")
    }

    /// Draws `scene` with what [`Self::prepare_frame`] made ready, through the frame protocol of
    /// `slot`'s kind, and reports what a draw that returned did.
    fn draw_prepared(
        &mut self,
        slot: SlotId,
        scene: &Scene,
        draw: SlotDraw,
        prepared: &mut PreparedFrame,
        scopes: Option<&mut FrameScopeCollector>,
        clock: &mut PhaseClock,
    ) -> Drawn {
        #[cfg(feature = "testing")]
        let armed_by_kit = self.pass_scopes_armed;
        #[cfg(not(feature = "testing"))]
        let armed_by_kit = false;
        let Self {
            adapter,
            domain,
            slots,
            painter_reports,
            ..
        } = self;
        let Some(SlotRecord {
            target,
            timestamps,
            time_line,
            ..
        }) = slots.get_mut(slot)
        else {
            unreachable!("BUG: the slot was found above and nothing removed it");
        };
        let armed = armed_by_kit || time_line.is_some();
        let PreparedFrame { painter, blit, .. } = prepared;
        let (kind, rendered) = match (&mut *target, draw) {
            (ContextSlot::Window(window), SlotDraw::Frame { damage, frame, .. }) => {
                let mut ring = slot_timestamps(timestamps, domain, armed, true);
                let rendered = window.render(
                    WindowDraw {
                        gpu: slot_device(adapter, domain),
                        painter,
                        offscreen: blit,
                        scene,
                        timestamps: ring.as_deref_mut(),
                        error_scopes: scopes,
                        clock,
                    },
                    damage,
                    frame,
                );
                if let Some(ring) = ring {
                    ring.collect();
                }
                (SlotFrame::Managed, rendered)
            }
            (ContextSlot::Window(window), SlotDraw::Lent { font_reset }) => (
                SlotFrame::Lent,
                window.render_immediate(
                    WindowDraw {
                        gpu: slot_device(adapter, domain),
                        painter,
                        offscreen: blit,
                        scene,
                        timestamps: None,
                        error_scopes: None,
                        clock,
                    },
                    font_reset,
                ),
            ),
            (ContextSlot::Offscreen(entry), SlotDraw::Frame { .. } | SlotDraw::Capture { .. }) => {
                let (damage, frame) = match draw {
                    SlotDraw::Frame { damage, frame, .. } => (damage, Some(frame)),
                    // A capture owes its whole target and may replay what the
                    // painter keeps. It is timed only while the pass scopes
                    // are armed, under no epoch of the owner's.
                    _ => (DamageRegion::Full(FullReason::FirstFrame), None),
                };
                let mut ring = slot_timestamps(timestamps, domain, armed, frame.is_some());
                let epoch = frame.map_or(FrameEpoch::ZERO, |frame| frame.epoch);
                let rendered = entry.render(
                    domain,
                    (&mut *painter, &mut *blit),
                    scene,
                    damage,
                    FrameMeasure {
                        timestamps: ring.as_deref_mut().map(|ring| (ring, epoch)),
                        error_scopes: scopes,
                        clock,
                    },
                );
                if let (Some(frame), Ok(PresentOutcome::Presented)) = (frame, &rendered) {
                    entry.last_frame = Some(frame);
                }
                if let Some(ring) = ring {
                    ring.collect();
                }
                (SlotFrame::Managed, rendered)
            }
            (ContextSlot::Standing(entry), SlotDraw::Frame { damage, frame, .. }) => {
                let mut ring = slot_timestamps(timestamps, domain, armed, true);
                let rendered = entry.render(
                    domain,
                    (&mut *painter, &mut *blit),
                    scene,
                    damage,
                    FrameMeasure {
                        timestamps: ring.as_deref_mut().map(|ring| (ring, frame.epoch)),
                        error_scopes: scopes,
                        clock,
                    },
                );
                if let Some(ring) = ring {
                    ring.collect();
                }
                (SlotFrame::Managed, rendered)
            }
            (ContextSlot::Window(_), SlotDraw::Capture { .. })
            | (ContextSlot::Standing(_), SlotDraw::Capture { .. } | SlotDraw::Lent { .. })
            | (ContextSlot::Offscreen(_), SlotDraw::Lent { .. }) => {
                unreachable!("BUG: a draw the slot does not take was refused above")
            }
        };
        // Every draw closes its memory once, on every kind of slot: a
        // frame that ended before its content closes it here.
        painter.close_draw_memory();
        rendered.map(|outcome| {
            painter_reports.count_pipeline_builds(blit.take_pipeline_builds());
            let decided = SlotReport::of(kind, outcome, target.counters().as_ref());
            (outcome, painter_reports.deliver(painter, &decided))
        })
    }

    /// Notes that `slot` draws `scene` with `painter`, which drops the
    /// recordings of the lineage the slot drew before once no slot draws it.
    fn note_lineage(
        &mut self,
        slot: SlotId,
        scene: &flui_layer::SceneVersion,
        painter: &mut FramePainter,
    ) {
        if let Some(dead) = self.lineages.draws(slot, Some(scene)) {
            painter.drop_recordings_of(dead);
        }
    }

    /// Begins a draw of `painter`, checked out for a frame: the windows'
    /// released images reach its ledger, the budget follows the shown
    /// windows, and the draw tick advances once per turn, or per frame for
    /// a draw outside a turn. A painter built inside a turn draws at the
    /// turn's tick, and in a turn the memory pass waits for its end.
    fn begin_draw(&mut self, painter: &mut FramePainter) {
        let (advance, per_turn) = match &mut self.draw_clock {
            DrawClock::PerFrame => (true, false),
            DrawClock::PerTurn { advanced } => (!std::mem::replace(advanced, true), true),
        };
        // The painter is checked out: the slots' shares go to its ledger.
        let ledger = painter.memory_mut();
        ledger.set_window_budget(
            self.slots
                .iter()
                .filter_map(|(_, record)| record.target.budget_share()),
        );
        ledger.hold_offscreen_targets(offscreen_bytes(&self.slots));
        for (_, record) in self.slots.iter_mut() {
            record.target.settle_memory(ledger);
        }
        painter.defer_memory_pass(per_turn);
        painter.begin_draw_at(advance);
    }
}

/// The span a draw of `slot` runs in.
fn frame_span(slot: SlotId, draw: SlotDraw) -> tracing::Span {
    match draw {
        SlotDraw::Frame { frame, .. } => tracing::info_span!(
            target: "flui.raster",
            "frame",
            %slot,
            epoch = frame.epoch.get()
        ),
        SlotDraw::Lent { .. } | SlotDraw::Capture { .. } => {
            tracing::info_span!(target: "flui.raster", "frame", %slot)
        }
    }
}

/// The slot's timestamp ring, made on its first timed frame and armed while the
/// slot's time line or the kit's pass scopes are read; `None` while the device offers no timestamp
/// queries, and asked again on the next frame. A draw that is not timed of
/// itself (`timed` false, a capture) has a ring only while its passes
/// are read.
fn slot_timestamps<'t>(
    ring: &'t mut Option<Box<GpuTimestamps>>,
    domain: &DeviceDomain,
    armed: bool,
    timed: bool,
) -> Option<&'t mut GpuTimestamps> {
    if !(timed || armed) {
        return None;
    }
    if ring.is_none() {
        *ring = GpuTimestamps::try_new(domain.device(), domain.queue());
    }
    let ring = ring.as_deref_mut()?;
    ring.arm_pass_scopes(armed);
    Some(ring)
}
