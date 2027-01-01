//! Late GPU fault correction for an already-settled frame (ADR-0460 §1, §2).
//!
//! On browser WebGPU the three `wgpu::ErrorFilter` scopes around a frame's
//! submission answer asynchronously after the frame settled optimistically as
//! shown. When a scope resolves with an error, the raster executor resets its
//! retained target and painter, escalates the slot's fault streak, and hands
//! the owner a late fault record; the host passes it here so the presentation
//! records the dropped frame, arms its retry or backoff, marks a full repaint,
//! and delivers [`FrameFailureKind::GpuFault`].

use flui_foundation::{FrameEpoch, GpuFault, PresentationAddress, panic::FirstPanic};

use super::{UiRuntime, settlement::RetryDraw};
use crate::frame_failure::FrameFailureKind;
use crate::sink::{SettleOutcome, SubmitVerdict};

impl UiRuntime {
    /// Corrects a frame of `address` stamped `epoch` that had already settled
    /// as shown before its asynchronous GPU error scope answered with `fault`
    /// and escalated to `verdict` (ADR-0460 §1, §2).
    ///
    /// Restores the consecutive failure run across the optimistic commit,
    /// counts the dropped frame, arms the retry or dropped-frame backoff and
    /// full repaint `verdict` owes, and reports [`FrameFailureKind::GpuFault`]
    /// (after [`FrameFailureKind::DeviceLost`] when `verdict` is
    /// [`SubmitVerdict::DeviceLost`]). Returns [`SettleOutcome::Stale`] for another
    /// runtime's address, a gone presentation, a non-failure verdict, or an
    /// epoch outside the presentation's recent shown window or already
    /// corrected.
    ///
    /// The host calls this on the owner thread with no borrow of its own held:
    /// the platform wake and the application's failure handler run contained,
    /// and the first panic resumes after the retry and settledness checks complete.
    pub fn correct_settled_frame(
        &mut self,
        address: PresentationAddress,
        epoch: FrameEpoch,
        verdict: SubmitVerdict,
        fault: GpuFault,
    ) -> SettleOutcome {
        self.enter(|ui_runtime| {
            ui_runtime.correct_settled_frame_entered(address, epoch, verdict, fault)
        })
    }

    fn correct_settled_frame_entered(
        &self,
        address: PresentationAddress,
        epoch: FrameEpoch,
        verdict: SubmitVerdict,
        fault: GpuFault,
    ) -> SettleOutcome {
        let stale = |why: &'static str| {
            tracing::trace!(
                target: "flui.frame",
                epoch = epoch.get(),
                why,
                "stale late frame fault ignored"
            );
            SettleOutcome::Stale
        };
        if matches!(
            verdict,
            SubmitVerdict::Presented
                | SubmitVerdict::NoPresent
                | SubmitVerdict::Queued
                | SubmitVerdict::QueuedReplacing(_)
                | SubmitVerdict::Skipped
        ) {
            return stale("a late fault never carries a shown, queued or skipped verdict");
        }
        if address.ui_runtime_id != self.id {
            return stale("another runtime's frame");
        }
        let Some(producer) = self.presentations.get(address.presentation_id) else {
            return stale("its presentation is gone");
        };
        let Some(context) = producer.begin_late_fault(epoch) else {
            return stale("no settled shown frame has its epoch");
        };

        let live_streak = producer.frame_failure_streak();
        let streak_before = if context.later_clean_shown {
            context.prior_streak
        } else {
            live_streak.max(context.prior_streak)
        };
        producer.set_frame_failure_streak(streak_before);
        producer.record_frame_lost(context.number);

        let mut retry_immediately = false;
        let mut needs_repaint = false;
        let mut device_report = None;

        match verdict {
            SubmitVerdict::Retry | SubmitVerdict::SurfaceStale | SubmitVerdict::NotShown => {
                retry_immediately = true;
            }
            SubmitVerdict::Failed => {
                if !producer.device_abandoned() {
                    if !context.later_clean_shown {
                        producer.note_frame_failure();
                        Self::arm_failure_retry(producer);
                    }
                    needs_repaint = true;
                }
            }
            SubmitVerdict::Refused => {}
            SubmitVerdict::DeviceLost => {
                if !producer.device_abandoned() {
                    let recovery = producer.device_recovery().unwrap_or_default();
                    let report = self
                        .frame_failure_report(producer, FrameFailureKind::DeviceLost { recovery });
                    Self::arm_failure_retry(producer);
                    device_report = Some(report);
                }
                needs_repaint = true;
            }
            SubmitVerdict::Presented
            | SubmitVerdict::NoPresent
            | SubmitVerdict::Queued
            | SubmitVerdict::QueuedReplacing(_)
            | SubmitVerdict::Skipped => {
                unreachable!("BUG: shown, queued and skipped verdicts were refused above")
            }
        }

        let uncounted = producer.frame_failure_streak() == streak_before;
        let fault_report = self.gpu_fault_report(producer, fault, uncounted);
        producer.finish_late_fault(
            context.serial,
            fault_report.consecutive_failures,
            context.later_clean_shown,
            live_streak,
        );

        let mut held = FirstPanic::new();
        if retry_immediately {
            held.contain(|| {
                self.owe_retry_draw(producer, RetryDraw::Repaint);
                if !producer.clock().is_hidden() {
                    self.wake_frame();
                }
            });
        } else if needs_repaint {
            held.contain(|| self.mark_needs_full_repaint_for(producer));
        }
        if let Some(report) = device_report {
            held.contain(|| self.deliver_failure_report(report));
        }
        held.contain(|| self.deliver_failure_report(fault_report));
        held.contain(|| self.answer_waits_after_settlement());
        held.resume();
        SettleOutcome::Applied
    }
}
