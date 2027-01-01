//! The raster executor on its own thread against its owner, in many orders of
//! the two (`flui_foundation::testing::schedules`): what the hand-ordered cases
//! of `raster_thread` hold for the order they name, these hold for a sample of
//! all of them.
//!
//! No time passes in a run, so an owner here waits as a window's thread does:
//! for the executor's wake, and for nothing else. A settlement without a wake
//! leaves it waiting, which fails the run.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use flui_engine::{
    Error, ExecutorHandle, PendingSurface, RasterExecutor, RasterSender,
    device::DeviceHealth,
    executor::{
        ExecutorFailure, ExecutorHealth, FrameStatus, RasterCommand, RasterOutcome,
        RasterSendError, SendOutcome, SlotChange, SlotConfig, SlotFailure, SlotId, SlotPhase,
        SlotTarget,
    },
    surface::SurfaceState,
    testing::{
        FakeDisplay, FakeWindow, ScriptedAnswer, ScriptedSlots, SlotCall, noop_surface_factory,
    },
};
use flui_foundation::{
    FrameEpoch, ManualClock, PresentationAddress, PresentationId, UiRuntimeId,
    geometry::DeviceSize,
    sync::{CrossThreadCondvar, CrossThreadMutex, spin, thread},
    testing::{
        goals::Goals,
        schedules::{Explored, Schedules},
    },
};
use flui_platform::{DisplayConnection, OwnerWait};

use super::raster_thread::{Attached, attach_command, epoch, frame};

/// The orders each scenario runs in.
const ORDERS: u64 = 400;

/// A time that is never up in a run.
pub(super) const NEVER_UP: Duration = Duration::from_secs(3600);

/// A latch one thread sets and another waits for: the event a host's wake
/// posts to its window's thread, and a platform's wait for the raster thread.
#[derive(Default)]
pub(super) struct Event {
    set: CrossThreadMutex<bool>,
    changed: CrossThreadCondvar,
}

impl Event {
    fn set(&self) {
        *self.set.lock() = true;
        self.changed.notify_all();
    }

    pub(super) fn take(&self) {
        let mut set = self.set.lock();
        while !*set {
            self.changed.wait(&mut set);
        }
        *set = false;
    }
}

impl OwnerWait for Event {
    fn notify(&self) {
        self.set();
    }

    fn wait(&self, timeout: Duration) {
        if !timeout.is_zero() {
            self.take();
        }
    }
}

/// An owner with a raster thread over the scripted backend.
pub(super) struct Owner {
    pub(super) handle: ExecutorHandle,
    pub(super) sender: RasterSender,
    pub(super) backend: ScriptedSlots,
    pub(super) woken: Arc<Event>,
}

/// One slot of an [`Owner`], with the frames it owes a settlement for.
pub(super) struct Window {
    pub(super) at: Attached,
    owed: VecDeque<FrameEpoch>,
    settled: Vec<RasterOutcome>,
}

impl Owner {
    pub(super) fn start(owner_wait: Option<Arc<dyn OwnerWait>>) -> Self {
        let backend = ScriptedSlots::new();
        let woken = Arc::new(Event::default());
        let wakes = Arc::clone(&woken);
        let (handle, sender) = RasterExecutor::spawn(
            backend.clone(),
            Arc::new(ManualClock::new()),
            move || wakes.set(),
            owner_wait,
        )
        .expect("the raster thread starts");
        Self {
            handle,
            sender,
            backend,
            woken,
        }
    }

    /// Send an attach and do not wait for its answer.
    pub(super) fn open(&self, presentation: usize) -> Window {
        let slot = self.sender.mint_slot().expect("a slot id is left");
        let receipt = self
            .sender
            .send(attach_command(slot, presentation))
            .expect("the attach is accepted");
        let SendOutcome::Configured(generation) = receipt else {
            panic!("a positive size configures the slot: {receipt:?}");
        };
        Window {
            at: Attached {
                slot,
                address: PresentationAddress {
                    ui_runtime_id: UiRuntimeId::new(1),
                    presentation_id: PresentationId::new(presentation),
                },
                generation,
            },
            owed: VecDeque::new(),
            settled: Vec::new(),
        }
    }

    /// Attach a window that shows its frames on `surface`, sized.
    fn open_window(&self, surface: PendingSurface) -> Window {
        let slot = self.sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let attached = self.sender.send(RasterCommand::Attach {
            slot,
            address,
            target: SlotTarget::Window(surface),
            config: SlotConfig::new(),
        });
        assert!(matches!(attached, Ok(SendOutcome::Unconfigured)));
        let sized = self.sender.send(RasterCommand::Configure {
            slot,
            change: SlotChange::Size(DeviceSize::new(8, 8)),
        });
        let Ok(SendOutcome::Configured(generation)) = sized else {
            panic!("a positive size configures the window: {sized:?}");
        };
        Window {
            at: Attached {
                slot,
                address,
                generation,
            },
            owed: VecDeque::new(),
            settled: Vec::new(),
        }
    }

    /// Send `window`'s frame `n`, and note whose settlement it takes over.
    fn draw(&self, window: &mut Window, n: u64) {
        let receipt = self
            .sender
            .send(frame(window.at, n))
            .expect("the frame is accepted");
        if let SendOutcome::Replaced(replaced) = receipt {
            assert_eq!(
                window.owed.pop_back(),
                Some(replaced),
                "a frame replaces the one sent before it"
            );
        }
        window.owed.push_back(epoch(n));
    }

    /// Read what settled: each frame once, in the order they were sent.
    fn drain(&self, window: &mut Window) {
        let read = window.settled.len();
        self.sender
            .drain_outcomes(window.at.slot, &mut window.settled);
        for settlement in &window.settled[read..] {
            assert_eq!(
                window.owed.pop_front(),
                Some(settlement.epoch),
                "a settlement is the oldest owed one's"
            );
        }
    }

    /// Wait, by the executor's wakes alone, until `window` owes nothing.
    fn settle(&self, window: &mut Window) {
        loop {
            self.drain(window);
            if window.owed.is_empty() {
                return;
            }
            self.woken.take();
        }
    }

    /// The calls about `slot`.
    pub(super) fn calls(&self, slot: SlotId) -> Vec<SlotCall> {
        let about = |call: &SlotCall| match *call {
            SlotCall::Attach(id, _)
            | SlotCall::Render(id, _)
            | SlotCall::Release(id)
            | SlotCall::Restore(id)
            | SlotCall::Detach(id) => id == slot,
            _ => false,
        };
        self.backend.calls().into_iter().filter(about).collect()
    }
}

/// How many frames were drawn after the call `gone` names.
fn drawn_after(calls: &[SlotCall], gone: SlotCall) -> usize {
    let at = (calls.iter().position(|call| *call == gone)).expect("the call was made");
    calls[at..]
        .iter()
        .filter(|call| matches!(call, SlotCall::Render(..)))
        .count()
}

/// The threads met in enough orders for the pass to say something.
#[track_caller]
fn is_varied(explored: Explored) {
    assert!(
        explored.orders as u64 > ORDERS / 2,
        "the runs hardly differ: {explored:?}"
    );
}

/// Every frame the owner sent is settled once, in order, or taken over by a
/// later one, the last one is shown, and the owner hears of each by a wake,
/// whichever wait its platform has. Nothing is drawn after the detach.
///
/// Red-check: with `SharedState::ring` left out of the drain that frees a ring's place, neither
/// thread can go on.
/// ```diff
/// src/executor/sender.rs
/// - self.shared.ring();
///   }
///   (drained, failure)
/// ```
#[test]
fn every_frame_settles_in_order_and_the_last_is_shown() {
    for through_the_platform in [false, true] {
        let goals = Goals::new();
        let taken_over = goals.must("a frame was taken over by a later one");
        let overtaken = goals.must("a frame was drawn before the last was sent");
        is_varied(Schedules::new(ORDERS).run(move || {
            let wait =
                through_the_platform.then(|| Arc::new(Event::default()) as Arc<dyn OwnerWait>);
            let mut owner = Owner::start(wait);
            let mut window = owner.open(1);
            for n in 1..=4 {
                if n == 4 {
                    let is_drawn = |call: &SlotCall| matches!(call, SlotCall::Render(..));
                    overtaken.reach_if(owner.calls(window.at.slot).iter().any(is_drawn));
                }
                owner.draw(&mut window, n);
                if n == 3 && through_the_platform {
                    owner.drain(&mut window);
                }
            }
            owner.settle(&mut window);
            taken_over.reach_if(window.settled.len() < 4);
            assert!(
                (window.settled.iter()).all(|frame| frame.status == FrameStatus::Presented),
                "{:?}",
                window.settled
            );
            assert_eq!(
                window.settled.last().map(|frame| frame.epoch),
                Some(epoch(4))
            );

            let slot = window.at.slot;
            assert_eq!(owner.handle.detach(&owner.sender, slot, NEVER_UP), Ok(()));
            assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));
            let calls = owner.calls(slot);
            assert_eq!(calls.len(), window.settled.len() + 2, "{calls:?}");
            assert_eq!(drawn_after(&calls, SlotCall::Detach(slot)), 0);
        }));
    }
}

/// A stop that comes while frames are on their way answers each of them, and
/// takes each window down once.
///
/// Red-check: with the frame of an attach still queued not settled by the executor's stop, it is
/// never answered.
/// ```diff
/// src/executor.rs
///   first.contain(move || drop(target));
/// - inbox
/// + continue
/// ```
#[test]
fn a_stop_answers_every_frame_it_overtakes() {
    let goals = Goals::new();
    let unattached = goals.must("the stop came before a window was attached");
    let undrawn = goals.must("the stop came before a frame was drawn");
    let drawn = goals.must("a frame was drawn before the stop");
    is_varied(Schedules::new(ORDERS).run(move || {
        let mut owner = Owner::start(None);
        let mut windows = [owner.open(1), owner.open(2)];
        for window in &mut windows {
            owner.draw(window, 1);
            owner.draw(window, 2);
        }
        assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));
        for window in &mut windows {
            owner.drain(window);
            assert!(window.owed.is_empty(), "unanswered: {:?}", window.owed);
            assert!(matches!(
                owner.sender.send(frame(window.at, 3)),
                Err(RasterSendError::Gone(_))
            ));
            let calls = owner.calls(window.at.slot);
            unattached.reach_if(calls.is_empty());
            for frame in &window.settled {
                let is_shown = frame.status == FrameStatus::Presented;
                drawn.reach_if(is_shown);
                undrawn.reach_if(!is_shown && !calls.is_empty());
            }
            let detaches = (calls.iter()).filter(|call| matches!(call, SlotCall::Detach(_)));
            let attaches = (calls.iter()).filter(|call| matches!(call, SlotCall::Attach(..)));
            assert_eq!(detaches.count(), attaches.count(), "{calls:?}");
        }
    }));
}

/// The owner is told its surface is let go only once the thread let go of it,
/// with no frame in its hands, and the frames around the release are answered.
///
/// Red-check: with `ExecutorHandle::release` not looking at `pending_releases`, it returns ahead
/// of the thread.
/// ```diff
/// src/executor/thread.rs
/// - let on_its_way = record.pending_releases > 0;
/// + let on_its_way = false;
/// ```
#[test]
fn a_surface_is_handed_back_once_the_thread_let_go_of_it() {
    let goals = Goals::new();
    let taken_over = goals.must("the second frame took over the first");
    let drawn = goals.must("both frames were drawn before the surface went");
    is_varied(Schedules::new(ORDERS).run(move || {
        let mut owner = Owner::start(None);
        let mut window = owner.open(1);
        let slot = window.at.slot;
        owner.draw(&mut window, 1);
        owner.draw(&mut window, 2);
        assert_eq!(owner.handle.release(&owner.sender, slot, NEVER_UP), Ok(()));
        let calls = owner.calls(slot);
        let releases = (calls.iter()).filter(|call| matches!(call, SlotCall::Release(_)));
        assert_eq!(releases.count(), 1, "{calls:?}");
        assert_eq!(
            (owner.sender.slot_status(slot)).map(|record| record.surface.state),
            Some(SurfaceState::Released)
        );
        owner.settle(&mut window);
        let shown = (window.settled.iter())
            .filter(|frame| frame.status == FrameStatus::Presented)
            .count();
        taken_over.reach_if(window.settled.len() == 1);
        drawn.reach_if(shown == 2);
        assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));
    }));
}

/// A frame that panics is answered as one, its panic reaches the owner, and
/// the thread draws the next.
///
/// Red-check: with the settlement not taking the mark of the held panic, the owner cannot tell
/// which frame it came with.
/// ```diff
/// src/executor/inbox.rs
/// - panicked: std::mem::take(&mut self.panicked),
/// + panicked: false,
/// ```
#[test]
fn a_panicking_frame_is_answered_and_its_panic_is_there_to_take() {
    let goals = Goals::new();
    let ahead = goals.must("the frame was sent before its window was attached");
    let behind = goals.must("the frame was sent to an attached window");
    is_varied(Schedules::new(ORDERS).run(move || {
        let mut owner = Owner::start(None);
        owner.backend.script_render(ScriptedAnswer::Panic);
        let mut window = owner.open(1);
        let slot = window.at.slot;
        let is_attached = !owner.calls(slot).is_empty();
        ahead.reach_if(!is_attached);
        behind.reach_if(is_attached);
        owner.draw(&mut window, 1);
        owner.settle(&mut window);
        assert!(window.settled[0].panicked, "{:?}", window.settled);
        assert!(matches!(
            owner.sender.take_failure(slot),
            Some(SlotFailure::Panicked(_))
        ));
        owner.draw(&mut window, 2);
        owner.settle(&mut window);
        assert_eq!(window.settled[1].status, FrameStatus::Presented);
        assert!(!window.settled[1].panicked);
        assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));
    }));
}

/// A window the backend refuses is refused for the owner that waits for the
/// answer, and a frame sent ahead of it is answered.
///
/// Red-check: with the frame left in the inbox at the refusal, the owner waits for it for ever.
/// ```diff
/// src/executor.rs
///   let extra = state.hold_failure(failure);
/// - let frame = state.frame.take().map(|(frame, _queued_at)| frame);
/// + let frame: Option<SceneSnapshot> = None;
/// ```
#[test]
fn a_refused_window_answers_the_frame_sent_ahead_of_it() {
    let goals = Goals::new();
    let ahead = goals.must("the frame was accepted before the refusal");
    let behind = goals.must("the frame was sent after the refusal");
    is_varied(Schedules::new(ORDERS).run(move || {
        let mut owner = Owner::start(None);
        owner.backend.script_attach(ScriptedAnswer::Panic);
        let mut window = owner.open(1);
        let slot = window.at.slot;
        if let Ok(receipt) = owner.sender.send(frame(window.at, 1)) {
            assert!(matches!(receipt, SendOutcome::Accepted), "{receipt:?}");
            window.owed.push_back(epoch(1));
            ahead.reach();
        } else {
            behind.reach();
        }
        assert_eq!(
            owner.handle.await_attach(&owner.sender, slot, NEVER_UP),
            Ok(())
        );
        assert_eq!(
            owner.sender.slot_status(slot).map(|record| record.phase),
            Some(SlotPhase::Refused)
        );
        assert!(owner.sender.take_failure(slot).is_some());
        owner.settle(&mut window);
        assert_eq!(owner.handle.detach(&owner.sender, slot, NEVER_UP), Ok(()));
        assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));
    }));
}

/// An owner that gives the thread up at an arbitrary moment gets every frame
/// of its other window answered, in order, and no send accepted after it.
///
/// Red-check: with the owner settling every pending frame at the death, one behind a render under
/// way settles ahead of it.
/// ```diff
/// src/executor/sender.rs
/// - if behind_a_render {
/// -     continue;
/// - }
/// ```
#[test]
fn an_executor_given_up_still_answers_the_other_windows_frames() {
    let goals = Goals::new();
    let owed = goals.must("the thread was given up with a frame unanswered");
    let drawn = goals.must("a frame was drawn for the thread given up");
    let undrawn = goals.must("a frame was given up undrawn");
    is_varied(Schedules::new(ORDERS).run(move || {
        let owner = Owner::start(None);
        let mut window = owner.open(1);
        let given_up = owner.open(2);
        owner.draw(&mut window, 1);
        owner.draw(&mut window, 2);
        let waited = Duration::ZERO;
        let slot = given_up.at.slot;
        // No time is left once the detach is sent, so it never hears the answer.
        let failure = ExecutorFailure::Wedged { waited };
        assert_eq!(
            owner.handle.detach(&owner.sender, slot, waited),
            Err(failure.clone())
        );
        assert_eq!(owner.handle.health(), ExecutorHealth::Died);
        assert!(matches!(
            owner.sender.send(frame(window.at, 3)),
            Err(RasterSendError::Gone(_))
        ));
        owner.drain(&mut window);
        owed.reach_if(!window.owed.is_empty());
        owner.settle(&mut window);
        for frame in &window.settled {
            let is_shown = frame.status == FrameStatus::Presented;
            drawn.reach_if(is_shown);
            undrawn.reach_if(!is_shown);
        }
        assert_eq!(owner.sender.take_executor_failure(), Some(failure));
    }));
}

/// A resize between two frames leaves none drawn at the size it was not laid
/// out for: one stamped before the size settles stale once the size applied,
/// and the frame stamped after it is shown.
///
/// Red-check: with a frame drawn whatever generation it is stamped with, one laid out for the old
/// size is drawn at the new one.
/// ```diff
/// src/executor/turn.rs
/// - if stamped == SurfaceGeneration::ZERO || stamped != slot.applied {
/// + if stamped == SurfaceGeneration::ZERO {
/// ```
#[test]
fn a_frame_is_drawn_at_the_size_it_was_laid_out_for() {
    let goals = Goals::new();
    let stale = goals.must("a frame of the old size came to a window of the new");
    let in_time = goals.must("a frame of the old size was drawn before the new");
    is_varied(Schedules::new(ORDERS).run(move || {
        let mut owner = Owner::start(None);
        let mut window = owner.open(1);
        let slot = window.at.slot;
        let size = DeviceSize::new(16, 16);
        owner.draw(&mut window, 1);
        owner.draw(&mut window, 2);
        let receipt = owner
            .sender
            .send(RasterCommand::Configure {
                slot,
                change: SlotChange::Size(size),
            })
            .expect("the size is accepted");
        let SendOutcome::Configured(resized) = receipt else {
            panic!("a positive size configures the slot: {receipt:?}");
        };
        window.at.generation = resized;
        owner.draw(&mut window, 3);
        owner.settle(&mut window);
        let last = window.settled.last().expect("a frame settled");
        assert_eq!(
            (last.epoch, last.status),
            (epoch(3), FrameStatus::Presented)
        );
        assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));

        let calls = owner.backend.calls();
        let sized = (calls.iter())
            .position(|call| *call == SlotCall::Resize(slot, size))
            .expect("the size reached the backend");
        let drawn = (calls.iter())
            .enumerate()
            .filter(|(_, call)| matches!(call, SlotCall::Render(..)));
        let (before, after): (Vec<_>, Vec<_>) = drawn.partition(|(at, _)| *at < sized);
        let shown = (window.settled.iter())
            .filter(|frame| frame.status == FrameStatus::Presented)
            .count();
        let is_stale = |frame: &RasterOutcome| frame.status == FrameStatus::SurfaceStale;
        stale.reach_if(window.settled.iter().any(is_stale));
        in_time.reach_if(!before.is_empty());
        assert_eq!(after.len(), 1, "{calls:?}");
        assert_eq!(before.len() + 1, shown, "{:?}", window.settled);
    }));
}

/// A window whose device is lost under it shows a frame again: its owner,
/// woken by the executor alone, gives it the surface it asks for and draws,
/// while a worker answers the request for another device at any moment.
///
/// Red-check: with no wake for a device whose health moved, the owner waits for ever for the
/// rebuilt device.
/// ```diff
/// src/executor.rs
/// - if outcome.settled > 0 || outcome.snapshots > 0 || device_moved || told {
/// + if outcome.settled > 0 || outcome.snapshots > 0 || told {
/// ```
#[test]
fn a_window_draws_again_once_its_lost_device_is_rebuilt() {
    let goals = Goals::new();
    let lost = goals.must("a frame was answered by the loss of its device");
    let rebuilding = goals.must("the owner found the device on its way back");
    let rebuilt = goals.must("the owner found the device back at its first look");
    is_varied(Schedules::new(ORDERS).run(move || {
        let mut owner = Owner::start(None);
        owner.backend.hold_device_requests();
        owner.backend.lose_device_in_next_render();
        let display: Arc<dyn DisplayConnection> = Arc::new(FakeDisplay);
        let factory = noop_surface_factory(display);
        let surface = || {
            factory
                .create(Arc::new(FakeWindow::new(7)))
                .expect("the no-op backend makes a surface for any window")
        };
        let backend = owner.backend.clone();
        let worker = thread::start("worker", move || {
            while !backend.answer_device_request() {
                spin();
            }
        })
        .expect("a thread starts");

        let mut window = owner.open_window(surface());
        let slot = window.at.slot;
        (owner.backend).refuse_on_rebuild(slot, Error::IncompatibleSurface);
        let mut drawn = 0;
        let mut waited = false;
        loop {
            owner.drain(&mut window);
            let record = owner.sender.slot_status(slot).expect("the slot is held");
            if record.surface.state == SurfaceState::NeedsRestore {
                let receipt = owner
                    .sender
                    .send(RasterCommand::Restore {
                        slot,
                        surface: surface(),
                    })
                    .expect("the surface is accepted");
                let SendOutcome::Configured(restored) = receipt else {
                    panic!("a restore of a sized window configures it: {receipt:?}");
                };
                assert_ne!(restored, window.at.generation);
                continue;
            }
            let is_shown =
                (window.settled.last()).is_some_and(|frame| frame.status == FrameStatus::Presented);
            if is_shown {
                break;
            }
            let is_healthy = owner.sender.device().health == DeviceHealth::Healthy;
            if window.owed.is_empty() && is_healthy {
                drawn += 1;
                window.at.generation = record.required_generation;
                assert!(drawn < 50, "the window never shows: {:?}", window.settled);
                owner.draw(&mut window, drawn);
            } else {
                waited |= !is_healthy;
                owner.woken.take();
            }
        }
        let restores = (owner.calls(slot).iter())
            .filter(|call| matches!(call, SlotCall::Restore(_)))
            .count();
        assert_eq!(restores, 1, "the rebuilt device wants one surface");
        rebuilding.reach_if(waited);
        rebuilt.reach_if(!waited);
        lost.reach_if((window.settled.iter()).any(|frame| frame.status == FrameStatus::DeviceLost));
        worker.join().expect("the worker does not panic");
        assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));
    }));
}
