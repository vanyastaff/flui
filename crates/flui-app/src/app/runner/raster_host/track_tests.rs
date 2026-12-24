//! A window's scene whose tracks move (ADR-0439 §3): drawn in each of the window's frames by an
//! inline executor, and moved on by a frame of the window's wherever their ticks were cut.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use flui_animation::SpringDescription;
use flui_engine::executor::PresentOutcome;
use flui_engine::testing::{ScriptedAnswer, ScriptedSlots};
use flui_engine::{Error, RasterPlacement};
use flui_foundation::MonotonicClock;
use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_layer::TrackTime;
use flui_objects::TranslationFraction;
use flui_view::prelude::*;
use flui_view::{LifecycleContext, RebuildHandle, RebuildReason};
use flui_widgets::{AnimatedSlide, MotionBuilder, SizedBox};
use web_time::Instant;

use super::super::frame_pacing::WakeAction;
use super::RasterSlot;
use super::tests::{window_placed, window_showing};
use crate::app::ui_runtime::UiRuntime;

/// One refresh of a 60 Hz display.
const REFRESH: Duration = Duration::from_micros(16_667);

/// A box that slides to where `offset` says by a slow spring.
#[derive(Clone, StatefulView)]
struct Slid {
    offset: Rc<Cell<f64>>,
    rebuild: Rc<RefCell<Option<RebuildHandle>>>,
}

struct SlidState(Rc<RefCell<Option<RebuildHandle>>>);

impl StatefulView for Slid {
    type State = SlidState;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> SlidState {
        SlidState(Rc::clone(&self.rebuild))
    }
}

impl ViewState<Slid> for SlidState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.0.replace(Some(ctx.rebuild_handle()));
    }

    fn build(&self, view: &Slid, _ctx: &dyn BuildContext) -> impl IntoView {
        let slow = SpringDescription::with_damping_ratio(1.0, 1.0, 1.0).expect("a spring");
        AnimatedSlide::new(TranslationFraction::new(view.offset.get(), 0.0))
            .spring(slow)
            .child(SizedBox::new(10.0, 10.0))
    }
}

impl Slid {
    /// The box at rest, before its first frame.
    fn at_rest() -> Self {
        Self {
            offset: Rc::default(),
            rebuild: Rc::default(),
        }
    }

    /// Begin the slide in the window's next frame.
    fn slide(&self) {
        self.offset.set(3.0);
        let rebuild = self.rebuild.borrow().clone();
        (rebuild.expect("the root is built")).schedule(RebuildReason::StateChange);
    }
}

/// A window whose root is a [`Slid`] box that begins to slide in its next frame.
fn window_sliding() -> (UiRuntime, RasterSlot, ScriptedSlots) {
    let root = Slid::at_rest();
    let window = window_showing(&root);
    root.slide();
    window
}

/// The time each draw of `slots` after the first `drawn` showed its tracks at.
fn shown(slots: &ScriptedSlots, drawn: usize) -> Vec<TrackTime> {
    let sampled = slots.sampled();
    sampled[drawn..].iter().map(|&(_, at)| at).collect()
}

fn track_time(at: Instant) -> TrackTime {
    TrackTime::since_epoch(at - flui_foundation::SystemClock.epoch())
}

/// Each frame of the window's draws the scene once, its tracks at the frame's own time: a frame
/// with a scene of its own, and one with nothing new but the time. While a track moves the
/// window asks for the next frame at once, as a running animation of the tree does, so the host
/// gives it one at every refresh of the display; at rest it asks for none.
///
/// Red-check: draw the ticks due in the turn before a frame or in `Placed::turn_executor`, and
/// the tracks run ahead of the frames; ask for no frame while a track moves in
/// `UiRuntime::render_frame`, and nothing wakes the window.
#[test]
fn a_moving_track_is_drawn_once_in_each_frame_of_the_window() {
    let (mut ui_runtime, mut slot, slots) = window_sliding();
    let drawn = slots.sampled().len();
    let start = Instant::now();
    let times: Vec<_> = (0..6).map(|n| start + REFRESH * n).collect();
    // The executor's clock is ahead of every frame: by it each has ticks due.
    std::thread::sleep(REFRESH * 8);

    for (n, &at) in times.iter().enumerate() {
        if n % 2 == 1 {
            ui_runtime.mark_primary_needs_full_repaint();
        }
        assert!(slot.pump(&mut ui_runtime, at, None), "frame {n} draws");
        assert!(ui_runtime.needs_redraw(), "frame {n} asks for the next");
        // The executor turns between the frames too, for work that is no window's.
        let budget = Some(1 << (30 + n));
        let _turned = (slot.host).try_with(|host| host.set_memory_budget(budget));
    }
    let expected: Vec<_> = times.iter().copied().map(track_time).collect();
    assert_eq!(shown(&slots, drawn), expected);

    // Two frames in one refresh show the tracks once.
    let _ = slot.pump(&mut ui_runtime, times[5], None);
    assert_eq!(slots.sampled().len(), drawn + 6);

    let at_rest = start + Duration::from_secs(600);
    assert!(slot.pump(&mut ui_runtime, at_rest, None), "drawn at rest");
    let _ = slot.pump(&mut ui_runtime, at_rest + REFRESH, None);
    assert!(
        !ui_runtime.needs_redraw(),
        "a scene at rest asks for no frame"
    );
}

/// A frame that could not draw the tracks owes the window one that draws its scene, in a window
/// where nothing else changes: the tracks move on from there.
///
/// Red-check: drop the word that the tracks were cut in `RasterSlot::settle_tracks`, and the
/// window asks for no frame while its box stands on its way.
#[test]
fn tracks_that_could_not_be_drawn_move_on_with_the_next_frame() {
    for (what, answer) in [
        (
            "not shown",
            ScriptedAnswer::Answer(PresentOutcome::NotShown),
        ),
        ("refused", ScriptedAnswer::Fail(Error::GpuBackpressure)),
        ("panicked", ScriptedAnswer::Panic),
    ] {
        let (mut ui_runtime, mut slot, slots) = window_sliding();
        let start = Instant::now();
        let at = |n: u32| start + REFRESH * n;
        assert!(slot.pump(&mut ui_runtime, at(0), None), "{what}: slides");
        slots.script_render(answer);
        let mut caught = FirstPanic::new();
        let presented = caught.contain(|| slot.pump(&mut ui_runtime, at(1), None));
        assert_ne!(presented, Some(true), "{what}: no draw");
        if let Some(payload) = caught.into_payload() {
            discard_payload(payload);
        }

        let drawn = slots.sampled().len();
        for n in 2..5 {
            assert!(ui_runtime.needs_redraw(), "{what}: frame {n} is asked for");
            assert!(slot.pump(&mut ui_runtime, at(n), None), "{what}: frame {n}");
        }
        assert_eq!(
            shown(&slots, drawn),
            [2, 3, 4].map(|n| track_time(at(n))),
            "{what}"
        );
    }
}

/// A slide whose window hides on its way moves on in the window's first frame once it is seen
/// again, where nothing else in it changes.
///
/// Red-check: hide the slot with no word to the runtime in `RasterSlot::show`, or end the ticks
/// of a hidden slot with none in the executor, and the box stands on its way.
#[test]
fn a_slide_in_a_window_that_hid_goes_on_once_it_is_seen() {
    let (mut ui_runtime, mut slot, slots) = window_sliding();
    let id = slot.address.presentation_id;
    let start = Instant::now();
    assert!(slot.pump(&mut ui_runtime, start, None), "slides");

    ui_runtime.update_window_visibility(id, false);
    slot.show(&mut ui_runtime, false);
    let drawn = slots.sampled().len();
    ui_runtime.pump_background();

    ui_runtime.update_window_visibility(id, true);
    assert!(ui_runtime.needs_redraw(), "the window is owed a frame");
    slot.show(&mut ui_runtime, true);
    let seen = start + REFRESH * 3;
    assert!(slot.pump(&mut ui_runtime, seen, None));
    assert_eq!(shown(&slots, drawn), [track_time(seen)]);
}

/// A window whose frames do not come may still be seen, so its slot stays shown in the wakes that
/// draw no frame, and its slide goes on; one nobody sees hides in the same wake.
///
/// Red-check: hide the slot in each wake without a frame, or in none.
#[test]
fn a_window_whose_frames_do_not_come_keeps_its_slot_shown() {
    let (mut ui_runtime, slot, _slots) = window_sliding();
    let shown = |slot: &RasterSlot| {
        let read = |host: &super::RasterHost| {
            let placed = host.placed.as_ref().expect("the window has a slot");
            placed.slots[&slot.address].visibility.is_shown()
        };
        slot.host.try_read(read).expect("the host is at rest")
    };
    ui_runtime.scheduler().withhold_frames();
    slot.show_for(&mut ui_runtime, WakeAction::PumpBackground);
    assert!(shown(&slot), "it may be seen");

    ui_runtime.update_window_visibility(slot.address.presentation_id, false);
    slot.show_for(&mut ui_runtime, WakeAction::Skip);
    assert!(shown(&slot), "a wake that does nothing");
    slot.show_for(&mut ui_runtime, WakeAction::PumpBackground);
    assert!(!shown(&slot), "nobody sees it");
    slot.show_for(&mut ui_runtime, WakeAction::Render);
    assert!(shown(&slot), "it draws the frame it owes its surface");
}

/// A raster thread draws the tracks with no frame of the window's, and a tick of its own that
/// could not be drawn brings the window a wake that asks for one.
///
/// Red-check: settle no tracks in the wakes of a raster thread, and the window never asks.
#[test]
fn a_tick_cut_on_a_raster_thread_asks_its_window_for_a_frame() {
    let root = Slid::at_rest();
    let (mut ui_runtime, mut slot, slots) = window_placed(&root, RasterPlacement::Threaded);
    let deadline = Instant::now() + Duration::from_secs(20);
    let wake_until =
        |slot: &mut RasterSlot, ui_runtime: &mut UiRuntime, done: &dyn Fn(&UiRuntime) -> bool| {
            while !done(ui_runtime) {
                assert!(Instant::now() < deadline, "the raster thread answers");
                std::thread::sleep(Duration::from_millis(1));
                slot.settle(ui_runtime).1.resume();
            }
        };
    let frame = |slot: &mut RasterSlot, ui_runtime: &mut UiRuntime| {
        let shown = slots.sampled().len();
        let _queued = slot.pump(ui_runtime, Instant::now(), None);
        wake_until(slot, ui_runtime, &|_| slots.sampled().len() > shown);
        slot.settle(ui_runtime).1.resume();
    };
    frame(&mut slot, &mut ui_runtime);
    root.slide();
    frame(&mut slot, &mut ui_runtime);
    let ticked = slots.sampled().len() + 2;
    wake_until(&mut slot, &mut ui_runtime, &|_| {
        slots.sampled().len() >= ticked
    });
    assert!(!ui_runtime.needs_redraw(), "the ticks take no frame");

    slots.script_render(ScriptedAnswer::Answer(PresentOutcome::NotShown));
    wake_until(&mut slot, &mut ui_runtime, &UiRuntime::needs_redraw);
}
