//! A panic at a point where the layer walk runs code it does not own fails
//! the frame it unwinds, keeps the first of two, and leaves the next frame
//! to draw the same scene and leave the same list out (ADR-0463, ADR-0281).
//!
//! The walk's code it does not own is a `tracing` subscriber at the events
//! it emits (the debug event of a list's fault, inside the list's open
//! scope, and the frame's warning after the walk) and the `Drop` of the
//! painter a panic tore.

use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::{
    FrameEpoch, FrameStamp, LayerFault, PresentationAddress, PresentationId, SurfaceGeneration,
    UiRuntimeId,
    geometry::{DeviceSize, Rect},
    panic::discard_payload,
};
use flui_layer::{DamageRegion, Scene, SceneBuilder, SceneSnapshot};
use flui_painting::{
    Canvas,
    paint::{FilterQuality, Paint, TextureId},
    styling::Color,
};
use tracing::field::{Field, Visit};

use super::GpuContext;
use super::tests::context_or_skip;
use crate::executor::{
    FrameOutcome, FrameStatus, RasterCommand, RasterExecutor, SendOutcome, SlotConfig, SlotFailure,
    SlotTarget,
};

/// What the injected panic says, so the slot's record shows whose it is.
const INJECTED: &str = "injected panic at a tracing event of the layer walk";

/// The debug event a list's fault raises inside its open scope.
const AT_FAULT: &str = "a recording scope left out for its own fault";
/// The warning the frame raises once its walk left anything out.
const AT_REPORT: &str = "the frame left out";

/// A subscriber that panics once, at the first event whose message holds
/// `marker`: a subscriber is code the walk does not own.
struct PanicAtEvent {
    marker: &'static str,
    armed: AtomicBool,
}

impl PanicAtEvent {
    fn new(marker: &'static str) -> Self {
        Self {
            marker,
            armed: AtomicBool::new(true),
        }
    }
}

impl tracing::Subscriber for PanicAtEvent {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Message(String);
        impl Visit for Message {
            fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = format!("{value:?}");
                }
            }
        }
        let mut message = Message(String::new());
        event.record(&mut message);
        if message.0.contains(self.marker) && self.armed.swap(false, Ordering::Relaxed) {
            std::panic::panic_any(INJECTED);
        }
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A list that samples a texture nobody registered, beside a red box drawn
/// in a list of its own.
fn scene_with_a_left_out_list() -> Scene {
    let mut faulting = Canvas::new();
    faulting.draw_texture(
        TextureId::new(99_999),
        Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
        None,
        FilterQuality::None,
        1.0,
    );
    let mut sibling = Canvas::new();
    sibling.draw_rect(
        Rect::from_xywh(8.0, 0.0, 8.0, 8.0),
        &Paint::fill(Color::RED).with_anti_alias(false),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(faulting.finish());
    builder.add_picture(sibling.finish());
    builder.build()
}

struct Window {
    executor: RasterExecutor<GpuContext>,
    sender: crate::executor::RasterSender,
    slot: crate::executor::SlotId,
    address: PresentationAddress,
    generation: SurfaceGeneration,
}

impl Window {
    fn open() -> Option<Self> {
        let context = context_or_skip()?;
        let (executor, sender) = RasterExecutor::new(
            context,
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        let slot = sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let receipt = sender
            .send(RasterCommand::Attach {
                slot,
                address,
                target: SlotTarget::Offscreen {
                    size: DeviceSize::new(32, 16),
                    format: wgpu::TextureFormat::Rgba8Unorm,
                },
                config: SlotConfig::new(),
            })
            .expect("the attach is accepted");
        let SendOutcome::Configured(generation) = receipt else {
            panic!("an attach of a positive size configures the slot: {receipt:?}");
        };
        Some(Self {
            executor,
            sender,
            slot,
            address,
            generation,
        })
    }

    /// Draws one frame of the scene and answers how it settled.
    fn draw(&mut self) -> FrameOutcome {
        self.sender
            .send(RasterCommand::Frame {
                slot: self.slot,
                snapshot: SceneSnapshot::new(
                    FrameStamp::new(self.address, FrameEpoch::ZERO, self.generation),
                    DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                    scene_with_a_left_out_list(),
                ),
            })
            .expect("the frame is accepted");
        let _ = self.executor.step();
        let mut settled = Vec::new();
        self.sender.drain_outcomes(self.slot, &mut settled);
        assert_eq!(settled.len(), 1, "the frame settles once");
        settled.pop().expect("BUG: one outcome is in the list")
    }

    /// Draws a frame under a subscriber that panics at `marker`'s event, and
    /// answers the panic the slot's record holds.
    fn draw_panicking_at(&mut self, marker: &'static str) -> Box<dyn std::any::Any + Send> {
        let outcome = tracing::subscriber::with_default(PanicAtEvent::new(marker), || self.draw());
        assert_eq!(
            outcome.status,
            FrameStatus::Retry,
            "the unwound frame is not shown"
        );
        let Some(SlotFailure::Panicked(payload)) = self.sender.take_failure(self.slot) else {
            panic!("the slot's record holds a panic");
        };
        payload
    }

    /// The frame after containment draws the scene and leaves the same list
    /// out, from a painter whose stacks start empty.
    fn assert_next_frame_draws(&mut self) {
        let outcome = self.draw();
        assert_eq!(
            outcome.status,
            FrameStatus::Presented,
            "the next frame draws"
        );
        let counters = outcome.counters.expect("a GPU frame reports its counters");
        assert_eq!(counters.chunks_left_out, 1, "the same list is left out");
        assert_eq!(
            counters.first_left_out.map(|left| left.kind),
            Some(LayerFault::External)
        );
        assert_eq!(counters.chunks_recorded, 1, "its sibling records");
    }
}

/// A panic inside a list's open scope, at the event its fault raises, fails
/// that frame alone; the next frame starts with no scope open and draws.
/// The slot lets the painter the panic tore go and builds the next frame's
/// anew; a painter kept across an unwind is cleared when its next frame
/// begins (`a_frame_begun_after_an_unwound_scope_starts_with_none_open`).
///
/// Red-check: keep the painter a walk unwound in, in place of a new one,
/// without the clears of `reset_frame_state`, and the next frame's scope
/// opens inside the old one.
#[test]
fn a_panic_inside_a_faulting_lists_scope_fails_only_its_frame() {
    let Some(mut window) = Window::open() else {
        return;
    };
    let payload = window.draw_panicking_at(AT_FAULT);
    assert_eq!(payload.downcast_ref::<&str>().copied(), Some(INJECTED));
    discard_payload(payload);
    window.assert_next_frame_draws();
}

/// A panic at the frame's left-out warning, after its walk, fails that
/// frame alone; the next frame draws and warns again.
#[test]
fn a_panic_at_the_frames_left_out_warning_fails_only_its_frame() {
    let Some(mut window) = Window::open() else {
        return;
    };
    let payload = window.draw_panicking_at(AT_REPORT);
    assert_eq!(payload.downcast_ref::<&str>().copied(), Some(INJECTED));
    discard_payload(payload);
    window.assert_next_frame_draws();
}

/// A panic inside a list's scope and a second one dropping the painter it
/// tore: the slot's record keeps the first, and the next frame draws.
///
/// Red-check: drop the torn painter outside the frame's containment and the
/// record holds the cleanup's panic.
#[test]
fn two_panics_in_a_walk_keep_the_first() {
    let Some(mut window) = Window::open() else {
        return;
    };
    window.executor.backend_mut().panic_in_next_cleanup();
    let payload = window.draw_panicking_at(AT_FAULT);
    assert_eq!(
        payload.downcast_ref::<&str>().copied(),
        Some(INJECTED),
        "the record holds the walk's panic, not the cleanup's"
    );
    discard_payload(payload);
    window.assert_next_frame_draws();
}
