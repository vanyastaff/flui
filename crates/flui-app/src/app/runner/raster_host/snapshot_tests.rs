//! Pending snapshot ticket table tests on `RasterHost` (ADR-0472 §1, §2).

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;

use flui_engine::{
    RasterPlacement,
    executor::{LIFECYCLE_CAPACITY, MAX_PENDING_SNAPSHOTS, SnapshotAnswer, SnapshotRefusal},
    testing::{CallHold, ScriptedSlots, ScriptedSnapshot, SlotCall},
};
use flui_foundation::{
    FrameEpoch, PresentationAddress, PresentationId,
    geometry::{DeviceRect, Point},
};
use flui_runtime::sink::{FrameSettlement, SubmitVerdict};

use super::snapshot::KEPT_IMAGE_DEADLINE;
use super::tests::{
    AT, THREAD_WAIT, TestScene, address, attach_two, settle_threaded, submit_threaded,
    threaded_host, window_frame, window_shown,
};
use super::{RasterFactory, SharedRasterHost};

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
    use super::tests::threaded_host_at;
    use flui_engine::executor::{SlotVisibility, SnapshotPixels};
    use flui_foundation::{FrameStamp, SurfaceGeneration};

    // 1. Inline placement: hidden window with a pending snapshot arms
    //    `turn_deadline`, progresses via `release_idle` with no frame pumped,
    //    and delivers the answer once.
    {
        let (mut ui_runtime, mut slot, slots) = window_shown();
        slot.show(&mut ui_runtime, false);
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
/// ```diff
/// src/app/runner/raster_host/snapshot.rs
/// -                slot.refuse_overdue_snapshots(now, &mut self.snapshot_deliveries);
/// ```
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
/// ```diff
/// src/app/runner/raster_host/snapshot.rs
/// -            KeptImageFrame::Submitted(epoch) if presented >= epoch => {}
/// -            KeptImageFrame::NotOwed | KeptImageFrame::Owed | KeptImageFrame::Submitted(_) => {
/// +            KeptImageFrame::Submitted(_) | KeptImageFrame::Owed => {}
/// +            KeptImageFrame::NotOwed => {
/// ```
#[test]
fn a_frame_submitted_before_the_kept_one_does_not_answer_the_snapshot() {
    fn snapshots(slots: &ScriptedSlots) -> usize {
        slots
            .calls()
            .iter()
            .filter(|call| matches!(call, SlotCall::Snapshot(..)))
            .count()
    }

    let (host, slots, _wakes) = threaded_host();
    let mut scene = TestScene::new(AT);
    slots.script_snapshot(ScriptedSnapshot::Immediate(SnapshotAnswer::Refused(
        SnapshotRefusal::NoImage,
    )));
    let received: Rc<RefCell<Vec<SnapshotAnswer>>> = Rc::new(RefCell::new(Vec::new()));
    let out = Rc::clone(&received);
    host.try_with(|host| {
        host.request_snapshot(
            address(),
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
    while received.borrow().is_empty() && waiting.elapsed() < THREAD_WAIT {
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

type Answers = Rc<RefCell<Vec<SnapshotAnswer>>>;

const NO_IMAGE: ScriptedSnapshot =
    ScriptedSnapshot::Immediate(SnapshotAnswer::Refused(SnapshotRefusal::NoImage));

/// The address of the window numbered `number`; [`address`] is number 1.
fn address_of(number: usize) -> PresentationAddress {
    PresentationAddress {
        presentation_id: PresentationId::new(number),
        ..address()
    }
}

/// Asks for `region` of the window at `at`, its answer pushed to `answers`. Whether the owner's
/// loop is asked for a turn.
fn request(
    host: &SharedRasterHost,
    at: PresentationAddress,
    region: Option<DeviceRect>,
    answers: &Answers,
) -> bool {
    let answers = Rc::clone(answers);
    host.try_with(|host| {
        host.request_snapshot(
            at,
            region,
            Box::new(move |answer| answers.borrow_mut().push(answer)),
        );
        host.take_owner_turn_owed()
    })
    .expect("the host is idle")
}

/// When the first snapshot waiting for a frame stops waiting; `None` when none waits.
fn wait_ends(host: &SharedRasterHost) -> Option<web_time::Instant> {
    host.try_read(super::RasterHost::snapshot_turn_at).flatten()
}

/// The regions of the snapshots the backend was asked for, in order.
fn regions(slots: &ScriptedSlots) -> Vec<Option<DeviceRect>> {
    slots
        .calls()
        .into_iter()
        .filter_map(|call| {
            if let SlotCall::Snapshot(_, _, region) = call {
                Some(region)
            } else {
                None
            }
        })
        .collect()
}

/// A host whose executor turns inline, over scripted slots, with no window.
fn inline_host() -> (SharedRasterHost, ScriptedSlots) {
    let slots = ScriptedSlots::new();
    let host = SharedRasterHost::new(
        RasterFactory::Scripted(slots.clone()),
        RasterPlacement::Inline,
    );
    (host, slots)
}

/// A snapshot that waits for a frame asks its window to draw one, which an idle window does not
/// do by itself, and the owner's loop for a turn, at which it reads when the wait ends: a hidden
/// window serves no redraw. The first wait to end, of every window's, is the one the loop is
/// told, and ends the wait of that snapshot alone.
#[test]
fn a_snapshot_waiting_for_a_frame_asks_for_the_frame_and_for_the_end_of_its_wait() {
    let (host, slots) = inline_host();
    assert_eq!(wait_ends(&host), None, "no window, no snapshot");
    let (first, second) = (address_of(1), address_of(2));
    let redraws = attach_two(&host, first, second);
    let answers = [Answers::default(), Answers::default(), Answers::default()];
    let asked = redraws.load(Ordering::SeqCst);

    // One answered at once asks for neither.
    slots.script_snapshot(ScriptedSnapshot::Immediate(SnapshotAnswer::Refused(
        SnapshotRefusal::DeviceLost,
    )));
    assert!(!request(&host, first, None, &Answers::default()));
    assert_eq!(redraws.load(Ordering::SeqCst), asked);

    let mut ends = None;
    for (at, answers) in [first, first, second].into_iter().zip(&answers) {
        slots.script_snapshot(NO_IMAGE);
        assert!(request(&host, at, None, answers), "the loop takes a turn");
        ends = ends.or(wait_ends(&host));
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(redraws.load(Ordering::SeqCst), asked + 2, "one a snapshot");
    let ends = ends.expect("the first snapshot waits");
    assert_eq!(wait_ends(&host), Some(ends), "the first wait ends first");

    host.release_idle(ends);
    assert_eq!(
        answers.each_ref().map(|answers| answers.borrow().len()),
        [1, 0, 0],
        "only the first snapshot's wait ended"
    );
    assert!(
        host.owes_kept_image(first),
        "the window's other snapshot still waits for the frame"
    );
}

/// The frame a waiting snapshot asked for sends that snapshot again, for the region it was asked
/// for, and no other of the window's: one the executor holds is answered from where it is. An
/// inline executor that holds the snapshot sent again is polled, so the loop is asked for a turn.
#[test]
fn only_the_snapshots_that_wait_are_sent_again_each_for_its_region() {
    let (host, slots) = inline_host();
    let (at, other) = (address(), address_of(2));
    let _redraws = attach_two(&host, at, other);
    // The first frame leaves the executor an idle release to run, which asks for a turn itself.
    let mut scene = TestScene::new(AT);
    host.try_with(|host| scene.submit(host));
    let region = Some(DeviceRect::from_min_max(Point::new(1, 2), Point::new(4, 6)));
    let answers = Answers::default();
    slots.script_snapshot(NO_IMAGE);
    request(&host, at, region, &answers);
    slots.script_snapshot(ScriptedSnapshot::Pending);
    request(&host, at, None, &answers);
    assert_eq!(regions(&slots), [region, None]);

    slots.script_snapshot(ScriptedSnapshot::Pending);
    let (verdict, turn_owed) = host
        .try_with(|host| (scene.submit(host), host.take_owner_turn_owed()))
        .expect("the host is idle");
    assert_eq!(verdict, SubmitVerdict::Presented);
    assert_eq!(regions(&slots), [region, None, region]);
    assert!(turn_owed, "the executor holds what was sent again");
    assert!(answers.borrow().is_empty());
}

/// The snapshot is sent again after the frame drawn for it presented, however the frames around
/// it settle: one submitted before it presents while the snapshot waits, one submitted after it
/// is not waited for.
#[test]
fn a_waiting_snapshot_follows_the_frame_drawn_for_it_and_no_other() {
    let at = address();
    let (host, slots, _wakes) = threaded_host();
    let mut scene = TestScene::new(AT);
    let begun = |render: &CallHold| {
        assert!(render.has_begun_within(THREAD_WAIT), "the thread renders");
    };

    // The earlier frame is drawn, and the owner has not read that it presented.
    let render = slots.hold_next_render();
    let (earlier, _) = submit_threaded(&host, &mut scene);
    begun(&render);
    render.release();
    let answers = Answers::default();
    slots.script_snapshot(NO_IMAGE);
    request(&host, at, None, &answers);
    let started = std::time::Instant::now();
    while !host.owes_kept_image(at) {
        assert!(started.elapsed() < THREAD_WAIT, "the snapshot is refused");
        host.try_with(|host| host.drain_snapshots(at));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }

    let render = slots.hold_next_render();
    let (kept, _) = submit_threaded(&host, &mut scene);
    begun(&render);
    assert_eq!(epochs(&settle_threaded(&host, 1)), [earlier]);
    assert!(
        wait_ends(&host).is_some(),
        "the earlier frame left no image"
    );

    let later_render = slots.hold_next_render();
    let (later, _) = submit_threaded(&host, &mut scene);
    render.release();
    begun(&later_render);
    assert_eq!(epochs(&settle_threaded(&host, 1)), [kept]);
    assert_eq!(wait_ends(&host), None, "sent again after the kept frame");
    later_render.release();
    assert_eq!(epochs(&settle_threaded(&host, 1)), [later]);
}

fn epochs(settled: &[FrameSettlement]) -> Vec<FrameEpoch> {
    settled.iter().map(|settlement| settlement.epoch).collect()
}
