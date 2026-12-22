//! Pending snapshot ticket table tests on `RasterHost` (ADR-0472 §1, §2).

use std::cell::RefCell;
use std::rc::Rc;

use flui_engine::{
    executor::{LIFECYCLE_CAPACITY, MAX_PENDING_SNAPSHOTS, SnapshotAnswer, SnapshotRefusal},
    testing::{ScriptedSnapshot, SlotCall},
};

use super::snapshot::KEPT_IMAGE_DEADLINE;
use super::tests::{window_frame, window_shown};

/// At most four snapshot requests may be pending per window; a fifth is
/// refused `Busy` immediately before anything is sent (ADR-0472 §1).
#[test]
fn a_fifth_pending_snapshot_is_refused_busy() {
    let (_ui_runtime, slot, slots) = window_shown();
    for _ in 0..MAX_PENDING_SNAPSHOTS {
        slots.script_snapshot(ScriptedSnapshot::Pending);
    }
    let received: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
    for _ in 0..MAX_PENDING_SNAPSHOTS {
        let out = Rc::clone(&received);
        slot.host.try_with(|host| {
            host.request_snapshot(
                slot.address,
                None,
                Box::new(move |answer| out.borrow_mut().push(answer)),
            );
        });
    }
    assert!(
        received.borrow().is_empty(),
        "first four requests are pending"
    );
    assert_eq!(slots.pending_snapshot_count(), MAX_PENDING_SNAPSHOTS);

    // Fifth request is refused Busy before anything reaches the backend.
    let fifth_out = Rc::clone(&received);
    slot.host.try_with(|host| {
        host.request_snapshot(
            slot.address,
            None,
            Box::new(move |answer| fifth_out.borrow_mut().push(answer)),
        );
    });
    assert_eq!(
        *received.borrow(),
        vec![SnapshotAnswer::Refused(SnapshotRefusal::Busy)]
    );
    assert_eq!(slots.pending_snapshot_count(), MAX_PENDING_SNAPSHOTS);
}

/// A window without a retained image gets `NoImage`, which triggers one
/// `keep_image` frame and one automatic snapshot retry that answers pixels
/// (ADR-0472 §2).
#[test]
fn a_snapshot_without_a_retained_image_is_refused_no_image() {
    let (mut ui_runtime, mut slot, slots) = window_shown();
    // Force NoImage on the first snapshot, simulating a direct frame or fresh slot.
    slots.script_snapshot(ScriptedSnapshot::Immediate(SnapshotAnswer::Refused(
        SnapshotRefusal::NoImage,
    )));
    let received: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
    let out = Rc::clone(&received);
    slot.host.try_with(|host| {
        host.request_snapshot(
            slot.address,
            None,
            Box::new(move |answer| out.borrow_mut().push(answer)),
        );
    });
    assert!(
        received.borrow().is_empty(),
        "first NoImage holds the ticket for one keep_image retry"
    );

    // Next frame carries keep_image and presents; host automatically retries once.
    ui_runtime.mark_primary_needs_full_repaint();
    assert!(window_frame(&mut slot, &mut ui_runtime));
    assert!(
        slots
            .calls()
            .iter()
            .any(|call| matches!(call, SlotCall::KeepNextImage(_))),
        "retry frame must set keep_image"
    );
    assert_eq!(received.borrow().len(), 1);
    assert!(
        matches!(received.borrow()[0], SnapshotAnswer::Pixels(_)),
        "retry after keep_image answers pixels: {:?}",
        received.borrow()
    );
}

/// Every pending ticket is answered exactly once across detach, device loss,
/// and executor stop, and any late answer for an unknown or already-answered
/// ticket is dropped (ADR-0472 §1).
#[test]
fn every_ticket_is_answered_once() {
    // 1. Detach: owner refuses SlotGone for every unanswered ticket.
    {
        let (_ui_runtime, slot, slots) = window_shown();
        slots.script_snapshot(ScriptedSnapshot::Pending);
        slots.script_snapshot(ScriptedSnapshot::Pending);
        let answers: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
        for _ in 0..2 {
            let out = Rc::clone(&answers);
            slot.host.try_with(|host| {
                host.request_snapshot(
                    slot.address,
                    None,
                    Box::new(move |answer| out.borrow_mut().push(answer)),
                );
            });
        }
        assert!(answers.borrow().is_empty());
        let host = slot.host.clone();
        let addr = slot.address;
        drop(slot);
        assert_eq!(
            *answers.borrow(),
            vec![
                SnapshotAnswer::Refused(SnapshotRefusal::SlotGone),
                SnapshotAnswer::Refused(SnapshotRefusal::SlotGone),
            ],
            "detach answers every pending ticket once with SlotGone"
        );
        // Draining after detach does not duplicate answers.
        host.try_with(|h| h.drain_snapshots(addr));
        assert_eq!(answers.borrow().len(), 2);
    }

    // 2. Device loss: pending map answers DeviceLost once.
    {
        let (_ui_runtime, slot, slots) = window_shown();
        slots.script_snapshot(ScriptedSnapshot::Pending);
        let answers: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
        let out = Rc::clone(&answers);
        slot.host.try_with(|host| {
            host.request_snapshot(
                slot.address,
                None,
                Box::new(move |answer| out.borrow_mut().push(answer)),
            );
        });
        assert!(answers.borrow().is_empty());
        slots.lose_device();
        slot.host
            .try_with(|host| host.drain_snapshots(slot.address));
        assert_eq!(
            *answers.borrow(),
            vec![SnapshotAnswer::Refused(SnapshotRefusal::DeviceLost)]
        );
        // Detaching afterwards must not answer the ticket a second time.
        drop(slot);
        assert_eq!(answers.borrow().len(), 1);
    }

    // 3. Executor retirement / stop: answers remaining pending tickets once with SlotGone.
    {
        let (_ui_runtime, slot, slots) = window_shown();
        slots.script_snapshot(ScriptedSnapshot::Pending);
        let answers: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
        let out = Rc::clone(&answers);
        slot.host.try_with(|host| {
            host.request_snapshot(
                slot.address,
                None,
                Box::new(move |answer| out.borrow_mut().push(answer)),
            );
        });
        assert!(answers.borrow().is_empty());
        slot.host.try_with(super::RasterHost::retire_executor);
        assert_eq!(
            *answers.borrow(),
            vec![SnapshotAnswer::Refused(SnapshotRefusal::SlotGone)]
        );
        drop(slot);
        assert_eq!(answers.borrow().len(), 1);
    }
}

/// When the lifecycle queue is full, `RasterHost::request_snapshot` refuses
/// `Busy` instead of dropping or coalescing the request (ADR-0472 §1).
#[test]
fn a_full_lifecycle_queue_refuses_busy() {
    let (_ui_runtime, slot, _slots) = window_shown();
    let answers: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
    let out = Rc::clone(&answers);
    slot.host.try_with(|host| {
        let placed = host.placed.as_ref().expect("placed");
        let id = placed.slots.get(&slot.address).expect("slot").slot;
        for _ in 0..LIFECYCLE_CAPACITY {
            placed
                .sender
                .send(flui_engine::executor::RasterCommand::Release { slot: id })
                .expect("fills lifecycle queue");
        }
        host.request_snapshot(
            slot.address,
            None,
            Box::new(move |answer| out.borrow_mut().push(answer)),
        );
    });
    assert_eq!(
        *answers.borrow(),
        vec![SnapshotAnswer::Refused(SnapshotRefusal::Busy)]
    );
}

/// An idle or hidden window's pending snapshot completes via the owner-turn
/// poll/drain hook (`SharedRasterHost::release_idle`) without running any
/// frame, on both inline and threaded placements (ADR-0472 §2, §3).
#[test]
fn an_idle_or_hidden_windows_pending_snapshot_completes_via_owner_turn_without_a_frame() {
    use super::tests::{THREAD_WAIT, threaded_host_at};
    use flui_engine::executor::{SlotVisibility, SnapshotPixels};
    use flui_foundation::{FrameEpoch, FrameStamp, PresentationAddress, SurfaceGeneration};

    // 1. Inline placement: hidden window with a pending snapshot arms
    //    `turn_deadline`, progresses via `release_idle` with no frame pumped,
    //    and delivers the answer once.
    {
        let (_ui_runtime, slot, slots) = window_shown();
        slot.show(false);
        slots.script_snapshot(ScriptedSnapshot::Pending);
        let received: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
        let out = Rc::clone(&received);
        slot.host.try_with(|host| {
            host.request_snapshot(
                slot.address,
                None,
                Box::new(move |answer| out.borrow_mut().push(answer)),
            );
        });
        assert!(received.borrow().is_empty());
        assert!(
            slot.host
                .try_read(super::RasterHost::turn_deadline)
                .flatten()
                .is_some(),
            "inline pending snapshot must arm a 1 ms turn deadline"
        );
        let ticket = slots
            .calls()
            .into_iter()
            .find_map(|call| {
                if let SlotCall::Snapshot(_, ticket, _) = call {
                    Some(ticket)
                } else {
                    None
                }
            })
            .expect("snapshot call recorded");
        let stamp = FrameStamp::new(
            slot.address,
            FrameEpoch::ZERO.next(),
            SurfaceGeneration::ZERO.next(),
        );
        assert!(slots.complete_pending_snapshot(
            ticket,
            SnapshotAnswer::Pixels(SnapshotPixels::new(
                flui_engine::wgpu::TextureFormat::Rgba8Unorm,
                2,
                2,
                vec![7u8; 16],
                stamp,
            )),
        ));
        // Owner turn polls and drains without running any frame.
        slot.host.release_idle(web_time::Instant::now());
        assert_eq!(received.borrow().len(), 1);
        assert!(matches!(received.borrow()[0], SnapshotAnswer::Pixels(_)));
    }

    // 2. Threaded placement: hidden/idle window with no frame running drains
    //    its completed snapshot via the owner-turn hook (`release_idle`).
    {
        let ui_runtime = crate::app::ui_runtime::UiRuntime::for_test();
        let addr = PresentationAddress {
            ui_runtime_id: ui_runtime.id(),
            presentation_id: ui_runtime.active_presentation_for_test(),
        };
        let (host, slots, _wakes) = threaded_host_at(addr, None);
        host.set_visibility(addr, SlotVisibility::Hidden);
        slots.script_snapshot(ScriptedSnapshot::Pending);
        let received: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
        let out = Rc::clone(&received);
        host.try_with(|h| {
            h.request_snapshot(
                addr,
                None,
                Box::new(move |answer| out.borrow_mut().push(answer)),
            );
        });
        let started = std::time::Instant::now();
        let ticket = loop {
            if let Some(ticket) = slots.calls().into_iter().find_map(|call| {
                if let SlotCall::Snapshot(_, ticket, _) = call {
                    Some(ticket)
                } else {
                    None
                }
            }) {
                break ticket;
            }
            assert!(
                started.elapsed() < THREAD_WAIT,
                "threaded snapshot call did not arrive"
            );
            std::thread::sleep(std::time::Duration::from_millis(1));
        };
        let stamp = FrameStamp::new(
            addr,
            FrameEpoch::ZERO.next(),
            SurfaceGeneration::ZERO.next(),
        );
        assert!(slots.complete_pending_snapshot(
            ticket,
            SnapshotAnswer::Pixels(SnapshotPixels::new(
                flui_engine::wgpu::TextureFormat::Rgba8Unorm,
                2,
                2,
                vec![9u8; 16],
                stamp,
            )),
        ));
        let wait = std::time::Instant::now();
        while received.borrow().is_empty() && wait.elapsed() < THREAD_WAIT {
            host.release_idle(web_time::Instant::now());
            if received.borrow().is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        assert_eq!(received.borrow().len(), 1);
        assert!(matches!(received.borrow()[0], SnapshotAnswer::Pixels(_)));
    }
}

/// A snapshot waiting for a frame its window never draws (it is hidden, a
/// scene plugin draws it) is refused `NoImage` at the end of its wait, which
/// the loop takes a turn at, and its place is free for another request.
///
/// Red-check: drop `refuse_overdue_snapshots` from `poll_and_drain_snapshots`,
/// and four such snapshots have every later one refused `Busy` for good.
#[test]
fn a_snapshot_whose_window_draws_no_frame_is_refused_at_the_end_of_its_wait() {
    let (mut ui_runtime, mut slot, slots) = window_shown();
    let received: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
    let request = |slot: &super::RasterSlot| {
        let out = Rc::clone(&received);
        slot.host.try_with(|host| {
            host.request_snapshot(
                slot.address,
                None,
                Box::new(move |answer| out.borrow_mut().push(answer)),
            );
        });
    };
    let before = web_time::Instant::now();
    for _ in 0..MAX_PENDING_SNAPSHOTS {
        slots.script_snapshot(ScriptedSnapshot::Immediate(SnapshotAnswer::Refused(
            SnapshotRefusal::NoImage,
        )));
        request(&slot);
    }
    let after = web_time::Instant::now();
    let ends = slot
        .host
        .try_read(super::RasterHost::turn_deadline)
        .flatten()
        .expect("the loop takes a turn when the wait ends");
    assert!(
        (before + KEPT_IMAGE_DEADLINE..=after + KEPT_IMAGE_DEADLINE).contains(&ends),
        "the wait of the first snapshot ends first"
    );

    slot.host.release_idle(before);
    assert!(received.borrow().is_empty(), "the wait is not over");
    slot.host.release_idle(after + KEPT_IMAGE_DEADLINE);
    assert_eq!(
        *received.borrow(),
        vec![SnapshotAnswer::Refused(SnapshotRefusal::NoImage); MAX_PENDING_SNAPSHOTS]
    );
    assert_eq!(
        slot.host
            .try_read(super::RasterHost::snapshot_turn_at)
            .flatten(),
        None,
        "nothing waits any more"
    );

    // No later frame is drawn in full for a snapshot nobody waits for.
    assert!(window_frame(&mut slot, &mut ui_runtime));
    assert!(
        !slots
            .calls()
            .iter()
            .any(|call| matches!(call, SlotCall::KeepNextImage(_)))
    );
    request(&slot);
    assert!(
        matches!(received.borrow().last(), Some(SnapshotAnswer::Pixels(_))),
        "a new request takes a freed place: {:?}",
        received.borrow().last()
    );
}

/// A frame submitted before the frame a snapshot waits for may present after
/// it was asked for, and leaves no image: the snapshot is sent again only
/// after a frame drawn into the retained image (ADR-0472 §2).
///
/// Red-check: have `after_presented_for_snapshots` send again after any
/// presented frame, and the one retry is spent on the earlier frame.
#[test]
fn a_frame_submitted_before_the_kept_one_does_not_answer_the_snapshot() {
    use super::tests::{TestScene, settle_threaded, submit_threaded, threaded_host};

    fn snapshots(slots: &flui_engine::testing::ScriptedSlots) -> usize {
        slots
            .calls()
            .iter()
            .filter(|call| matches!(call, SlotCall::Snapshot(..)))
            .count()
    }

    let (host, slots, _wakes) = threaded_host();
    let mut scene = TestScene::new(super::tests::AT);
    slots.script_snapshot(ScriptedSnapshot::Immediate(SnapshotAnswer::Refused(
        SnapshotRefusal::NoImage,
    )));
    let received: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
    let out = Rc::clone(&received);
    host.try_with(|host| {
        host.request_snapshot(
            super::tests::address(),
            None,
            Box::new(move |answer| out.borrow_mut().push(answer)),
        );
    });
    // The raster thread refuses the snapshot before it draws this frame, and
    // the owner reads both answers in one drain.
    let _earlier = submit_threaded(&host, &mut scene);
    assert_eq!(settle_threaded(&host, 1).len(), 1);
    assert_eq!(
        snapshots(&slots),
        1,
        "the earlier frame sends nothing again"
    );
    assert!(received.borrow().is_empty());

    let _kept = submit_threaded(&host, &mut scene);
    assert_eq!(settle_threaded(&host, 1).len(), 1);
    let waiting = std::time::Instant::now();
    while received.borrow().is_empty() && waiting.elapsed() < super::tests::THREAD_WAIT {
        host.release_idle(web_time::Instant::now());
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    assert_eq!(snapshots(&slots), 2, "sent again once");
    assert!(
        matches!(received.borrow().as_slice(), [SnapshotAnswer::Pixels(_)]),
        "{:?}",
        received.borrow()
    );
}
