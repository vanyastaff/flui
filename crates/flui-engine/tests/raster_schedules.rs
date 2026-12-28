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
    ExecutorHandle, RasterExecutor, RasterSender,
    executor::{
        ExecutorFailure, ExecutorHealth, FrameOutcome, FrameStatus, RasterSendError, SendOutcome,
        SlotFailure, SlotId, SlotPhase,
    },
    surface::SurfaceState,
    testing::{ScriptedAnswer, ScriptedSlots, SlotCall},
};
use flui_foundation::{
    FrameEpoch, ManualClock, PresentationAddress, PresentationId, UiRuntimeId,
    sync::{CrossThreadCondvar, CrossThreadMutex},
    testing::schedules::{Explored, Schedules},
};
use flui_platform::OwnerWait;

use super::raster_thread::{Attached, attach_command, epoch, frame};

/// The orders each scenario runs in.
const ORDERS: u64 = 400;

/// A time that is never up in a run.
const NEVER_UP: Duration = Duration::from_secs(3600);

/// A latch one thread sets and another waits for: the event a host's wake
/// posts to its window's thread, and a platform's wait for the raster thread.
#[derive(Default)]
struct Event {
    set: CrossThreadMutex<bool>,
    changed: CrossThreadCondvar,
}

impl Event {
    fn set(&self) {
        *self.set.lock() = true;
        self.changed.notify_all();
    }

    fn take(&self) {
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
struct Owner {
    handle: ExecutorHandle,
    sender: RasterSender,
    backend: ScriptedSlots,
    woken: Arc<Event>,
}

/// One slot of an [`Owner`], with the frames it owes a settlement for.
struct Window {
    at: Attached,
    owed: VecDeque<FrameEpoch>,
    settled: Vec<FrameOutcome>,
}

impl Owner {
    fn start(owner_wait: Option<Arc<dyn OwnerWait>>) -> Self {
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
    fn open(&self, presentation: usize) -> Window {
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
    fn calls(&self, slot: SlotId) -> Vec<SlotCall> {
        let about = |call: &SlotCall| match *call {
            SlotCall::Attach(id, _)
            | SlotCall::Render(id, _)
            | SlotCall::Release(id)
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
/// Red-check: with `SharedState::ring` left out of the drain that frees a
/// ring's place, or the wake called before the settlement is written, a run
/// cannot go on.
#[test]
fn every_frame_settles_in_order_and_the_last_is_shown() {
    for through_the_platform in [false, true] {
        is_varied(Schedules::new(ORDERS).run(move || {
            let wait =
                through_the_platform.then(|| Arc::new(Event::default()) as Arc<dyn OwnerWait>);
            let mut owner = Owner::start(wait);
            let mut window = owner.open(1);
            for n in 1..=4 {
                owner.draw(&mut window, n);
                if n == 3 && through_the_platform {
                    owner.drain(&mut window);
                }
            }
            owner.settle(&mut window);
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
/// Red-check: with the stop draining the queue before the sends under way are
/// in it, an attach and its frame are lost.
#[test]
fn a_stop_answers_every_frame_it_overtakes() {
    is_varied(Schedules::new(ORDERS).run(|| {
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
            let detaches = (calls.iter()).filter(|call| matches!(call, SlotCall::Detach(_)));
            let attaches = (calls.iter()).filter(|call| matches!(call, SlotCall::Attach(..)));
            assert_eq!(detaches.count(), attaches.count(), "{calls:?}");
        }
    }));
}

/// The owner is told its surface is let go only once the thread let go of it,
/// with no frame in its hands, and the frames around the release are answered.
///
/// Red-check: with `ExecutorHandle::release` not looking at
/// `pending_releases`, it returns ahead of the thread.
#[test]
fn a_surface_is_handed_back_once_the_thread_let_go_of_it() {
    is_varied(Schedules::new(ORDERS).run(|| {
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
        assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));
    }));
}

/// A frame that panics is answered as one, its panic reaches the owner, and
/// the thread draws the next.
///
/// Red-check: with the failure held after the settlement's wake, an owner
/// woken by it finds none.
#[test]
fn a_panicking_frame_is_answered_and_its_panic_is_there_to_take() {
    is_varied(Schedules::new(ORDERS).run(|| {
        let mut owner = Owner::start(None);
        owner.backend.script_render(ScriptedAnswer::Panic);
        let mut window = owner.open(1);
        let slot = window.at.slot;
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
/// Red-check: with the frame left in the inbox at the refusal, the owner
/// waits for it for ever.
#[test]
fn a_refused_window_answers_the_frame_sent_ahead_of_it() {
    is_varied(Schedules::new(ORDERS).run(|| {
        let mut owner = Owner::start(None);
        owner.backend.script_attach(ScriptedAnswer::Panic);
        let mut window = owner.open(1);
        let slot = window.at.slot;
        if let Ok(receipt) = owner.sender.send(frame(window.at, 1)) {
            assert!(matches!(receipt, SendOutcome::Accepted), "{receipt:?}");
            window.owed.push_back(epoch(1));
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
/// Red-check: with the owner settling every pending frame at the death, one
/// behind a render under way settles ahead of it.
#[test]
fn an_executor_given_up_still_answers_the_other_windows_frames() {
    is_varied(Schedules::new(ORDERS).run(|| {
        let mut owner = Owner::start(None);
        let mut window = owner.open(1);
        let given_up = owner.open(2);
        owner.draw(&mut window, 1);
        owner.draw(&mut window, 2);
        let waited = Duration::ZERO;
        let slot = given_up.at.slot;
        match owner.handle.detach(&owner.sender, slot, waited) {
            Ok(()) => {
                owner.settle(&mut window);
                assert_eq!(owner.handle.shutdown(NEVER_UP), Ok(()));
            }
            Err(failure) => {
                assert_eq!(failure, ExecutorFailure::Wedged { waited });
                assert_eq!(owner.handle.health(), ExecutorHealth::Died);
                assert!(matches!(
                    owner.sender.send(frame(window.at, 3)),
                    Err(RasterSendError::Gone(_))
                ));
                owner.settle(&mut window);
                assert_eq!(owner.sender.take_executor_failure(), Some(failure));
            }
        }
    }));
}
