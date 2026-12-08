//! Opaque future destructors run under containment and never replace an
//! already authoritative failure (ADR-0281).

use flui_scheduler::__runtime::DriveFrame as _;
use flui_scheduler::{OwnerFrame, TaskToken, UpdateScheduler};
use std::cell::RefCell;
use std::future::Future;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

/// Counts its drop and, when armed, panics from it. One aggregate holds at
/// most one armed capture: a second destructor panicking while the first
/// unwinds aborts, as in std (ADR-0281).
struct DropBomb {
    drops: Arc<AtomicUsize>,
    armed: bool,
}

impl Drop for DropBomb {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::Relaxed);
        assert!(!self.armed, "future destructor");
    }
}

enum Outcome {
    Panic,
    Ready,
    Cancel(Rc<RefCell<Option<TaskToken>>>),
    Pending,
}

struct ProbeFuture {
    outcome: Outcome,
    observed: Rc<RefCell<Option<Waker>>>,
    // Both fields have user destruction obligations. In the nested case the
    // first field panics before the nested token starts unwinding.
    _bombs: Vec<DropBomb>,
    _nested: Option<TaskToken>,
}

impl Future for ProbeFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<()> {
        *self.observed.borrow_mut() = Some(ctx.waker().clone());
        match &self.outcome {
            Outcome::Panic => {
                ctx.waker().wake_by_ref();
                panic!("poll failure");
            }
            Outcome::Ready => Poll::Ready(()),
            Outcome::Cancel(token) => {
                let token = token.borrow_mut().take();
                token.expect("live token").cancel();
                Poll::Pending
            }
            Outcome::Pending => {
                ctx.waker().wake_by_ref();
                Poll::Pending
            }
        }
    }
}

fn probe(
    outcome: Outcome,
    bombs: usize,
    drops: &Arc<AtomicUsize>,
    observed: &Rc<RefCell<Option<Waker>>>,
    nested: Option<TaskToken>,
) -> Pin<Box<ProbeFuture>> {
    Box::pin(ProbeFuture {
        outcome,
        observed: Rc::clone(observed),
        _bombs: (0..bombs)
            .map(|index| DropBomb {
                drops: Arc::clone(drops),
                armed: index == 0,
            })
            .collect(),
        _nested: nested,
    })
}

fn assert_panic(result: std::thread::Result<()>, message: &str) {
    let payload = result.expect_err("the original failure must propagate");
    assert_eq!(
        flui_foundation::panic::payload_text(&*payload),
        Some(message)
    );
}

fn assert_next_task(frame: &OwnerFrame) {
    let driver = frame.async_driver();
    let token = driver.spawn_local(Box::pin(async {}));
    assert_eq!(frame.pump_background(|| {}).expect("live owner turn"), 1);
    assert_eq!(driver.pending_task_count(), 0);
    drop(token);
}

fn poll_failure(eager: bool, bombs: usize) {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let driver = frame.async_driver();
    let drops = Arc::new(AtomicUsize::new(0));
    let observed = Rc::new(RefCell::new(None));
    let future = probe(Outcome::Panic, bombs, &drops, &observed, None);
    if eager {
        assert_panic(
            catch_unwind(AssertUnwindSafe(|| {
                let _token = driver.spawn_local_eager(future);
            })),
            "poll failure",
        );
    } else {
        let token = driver.spawn_local(future);
        let sibling_ran = Arc::new(AtomicUsize::new(0));
        let ran = Arc::clone(&sibling_ran);
        let sibling = driver.spawn_local(Box::pin(async move {
            ran.fetch_add(1, Ordering::Relaxed);
        }));
        assert_panic(
            catch_unwind(AssertUnwindSafe(|| {
                frame.pump_background(|| {}).expect("live owner turn");
            })),
            "poll failure",
        );
        assert_eq!(driver.pending_task_count(), 1);
        assert_eq!(frame.ready_task_count(), 1);
        assert_eq!(frame.pump_background(|| {}).expect("live owner turn"), 1);
        assert_eq!(sibling_ran.load(Ordering::Relaxed), 1);
        drop((token, sibling));
    }
    assert_eq!(
        drops.load(Ordering::Relaxed),
        bombs,
        "the failed future is destroyed after its poll failure"
    );
    let stale = observed.borrow_mut().take().expect("poll waker");
    stale.wake_by_ref();
    assert_eq!(frame.ready_task_count(), 0);
    assert_eq!(frame.pump_background(|| {}).expect("live owner turn"), 0);
    assert_next_task(&frame);
}

fn lazy_poll() {
    poll_failure(false, 0);
}
fn lazy_poll_one_drop() {
    poll_failure(false, 1);
}
fn lazy_poll_two_drops() {
    poll_failure(false, 2);
}
fn eager_poll() {
    poll_failure(true, 0);
}
fn eager_poll_one_drop() {
    poll_failure(true, 1);
}
fn eager_poll_two_drops() {
    poll_failure(true, 2);
}

fn token_during_unwind() {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let driver = frame.async_driver();
    let drops = Arc::new(AtomicUsize::new(0));
    let observed = Rc::new(RefCell::new(None));
    assert_panic(
        catch_unwind(AssertUnwindSafe(|| {
            let _token = driver.spawn_local(probe(Outcome::Pending, 2, &drops, &observed, None));
            panic!("outer failure");
        })),
        "outer failure",
    );
    assert_eq!(
        drops.load(Ordering::Relaxed),
        2,
        "the detached future is destroyed during the unwind"
    );
    assert_eq!(driver.pending_task_count(), 0);
    assert_next_task(&frame);
}

fn retirement(cancel: bool, nested: bool) {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let driver = frame.async_driver();
    let drops = Arc::new(AtomicUsize::new(0));
    let nested_drops = Arc::new(AtomicUsize::new(0));
    let observed = Rc::new(RefCell::new(None));
    let cancellation = Rc::new(RefCell::new(None));
    let nested_task = nested
        .then(|| driver.spawn_local(probe(Outcome::Pending, 2, &nested_drops, &observed, None)));
    let outcome = if cancel {
        Outcome::Cancel(Rc::clone(&cancellation))
    } else {
        Outcome::Ready
    };
    let token = driver.spawn_local(probe(outcome, 1, &drops, &observed, nested_task));
    *cancellation.borrow_mut() = Some(token);
    let sibling = driver.spawn_local(Box::pin(async {}));
    assert_panic(
        catch_unwind(AssertUnwindSafe(|| {
            frame.pump_background(|| {}).expect("live owner turn");
        })),
        "future destructor",
    );
    assert_eq!(drops.load(Ordering::Relaxed), 1);
    assert_eq!(
        nested_drops.load(Ordering::Relaxed),
        if nested { 2 } else { 0 },
        "the nested token destroys its future too"
    );
    assert_eq!(driver.pending_task_count(), 1);
    assert_eq!(frame.ready_task_count(), 1);
    assert_eq!(frame.pump_background(|| {}).expect("live owner turn"), 1);
    drop(sibling);
    assert_next_task(&frame);
}

fn ready_retirement() {
    retirement(false, false);
}
fn cancelled_retirement() {
    retirement(true, false);
}
fn nested_retirement() {
    retirement(false, true);
}

fn spawn_hook_failure(eager: bool) {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let driver = frame.async_driver();
    driver.set_request_frame(|| panic!("spawn hook"));
    let drops = Arc::new(AtomicUsize::new(0));
    let observed = Rc::new(RefCell::new(None));
    assert_panic(
        catch_unwind(AssertUnwindSafe(|| {
            let future = probe(Outcome::Pending, 2, &drops, &observed, None);
            if eager {
                let _token = driver.spawn_local_eager(future);
            } else {
                let _token = driver.spawn_local(future);
            }
        })),
        "spawn hook",
    );
    assert_eq!(
        driver.pending_task_count(),
        0,
        "failed spawn must not orphan a task"
    );
    assert_eq!(
        drops.load(Ordering::Relaxed),
        2,
        "the refused future is destroyed"
    );
    driver.set_request_frame(|| {});
    assert_next_task(&frame);
}

fn lazy_spawn_hook() {
    spawn_hook_failure(false);
}
fn eager_spawn_hook() {
    spawn_hook_failure(true);
}

/// Counts its drops without panicking.
struct Counted(Arc<AtomicUsize>);

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

/// The UI runtime's frame hook is user code too: retirement drops its captures
/// under the same catch as the tasks', keeps the first panic, and refuses a
/// hook installed afterwards instead of keeping it past the UI runtime.
fn hook_retirement() {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
    let driver = frame.async_driver();
    let drops = Arc::new(AtomicUsize::new(0));
    let bomb = DropBomb {
        drops: Arc::clone(&drops),
        armed: true,
    };
    driver.set_request_frame(move || {
        let _capture = &bomb;
    });
    let first = frame.retire().expect("the hook's capture panicked");
    assert_eq!(
        flui_foundation::panic::payload_text(&*first),
        Some("future destructor")
    );
    assert_eq!(drops.load(Ordering::Relaxed), 1, "dropped once, by retire");

    let late = Arc::new(AtomicUsize::new(0));
    let capture = Counted(Arc::clone(&late));
    driver.set_request_frame(move || {
        let _capture = &capture;
    });
    assert_eq!(
        late.load(Ordering::Relaxed),
        1,
        "a hook offered to a retired store is refused at once"
    );

    // A refused hook whose capture panics hands that panic to the caller.
    let refused_drops = Arc::new(AtomicUsize::new(0));
    let refused = DropBomb {
        drops: Arc::clone(&refused_drops),
        armed: true,
    };
    let offered = catch_unwind(AssertUnwindSafe(|| {
        driver.set_request_frame(move || {
            let _capture = &refused;
        });
    }));
    let payload = offered.expect_err("the refused hook's destructor panic reaches the caller");
    assert_eq!(
        flui_foundation::panic::payload_text(&*payload),
        Some("future destructor")
    );
    assert_eq!(refused_drops.load(Ordering::Relaxed), 1);

    drop(frame);
    assert_eq!(drops.load(Ordering::Relaxed), 1);

    // A driver whose store is gone refuses the same way.
    let dead_drops = Arc::new(AtomicUsize::new(0));
    let dead = DropBomb {
        drops: Arc::clone(&dead_drops),
        armed: true,
    };
    let offered = catch_unwind(AssertUnwindSafe(|| {
        driver.set_request_frame(move || {
            let _capture = &dead;
        });
    }));
    let payload = offered.expect_err("a dead driver hands the destructor panic back");
    assert_eq!(
        flui_foundation::panic::payload_text(&*payload),
        Some("future destructor")
    );
    assert_eq!(dead_drops.load(Ordering::Relaxed), 1);
}

struct ReenterOnDrop(Option<Box<dyn FnOnce()>>);

impl Drop for ReenterOnDrop {
    fn drop(&mut self) {
        if let Some(callback) = self.0.take() {
            callback();
        }
    }
}

fn callback_retirement_closes_task_admission() {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("owner frame");
    let driver = frame.async_driver();
    let polls = Rc::new(std::cell::Cell::new(0));
    let observed = Rc::clone(&polls);
    let capture = ReenterOnDrop(Some(Box::new(move || {
        let token = driver.spawn_local_eager(Box::pin(async move {
            observed.set(observed.get() + 1);
        }));
        assert!(token.expect("refused task token").is_cancelled());
    })));
    frame
        .post_frame_handle()
        .schedule(move |_| {
            drop(capture);
        })
        .expect("queued callback");
    assert!(frame.retire().is_none());
    assert_eq!(polls.get(), 0, "retirement must refuse even inline polling");
    assert_eq!(frame.async_driver().pending_task_count(), 0);
}

fn task_retirement_disarms_sibling_wakers() {
    let scheduler = UpdateScheduler::new();
    let frame = OwnerFrame::try_new(&scheduler).expect("owner frame");
    let driver = frame.async_driver();
    let observed = Rc::new(RefCell::new(None::<Waker>));
    let sibling_waker = Rc::clone(&observed);
    let capture = ReenterOnDrop(Some(Box::new(move || {
        sibling_waker
            .borrow()
            .as_ref()
            .expect("polled sibling")
            .wake_by_ref();
    })));
    let first = driver.spawn_local(Box::pin(async move {
        let _capture = capture;
        std::future::pending::<()>().await;
    }));
    let second = driver
        .spawn_local_eager(Box::pin(std::future::poll_fn(move |ctx| {
            *observed.borrow_mut() = Some(ctx.waker().clone());
            Poll::Pending
        })))
        .expect("pending sibling");
    frame.pump_background(|| {}).expect("live owner turn");
    let wakes = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&wakes);
    driver.set_request_frame(move || {
        count.fetch_add(1, Ordering::Relaxed);
    });
    let before = wakes.load(Ordering::Relaxed);
    assert!(frame.retire().is_none());
    assert_eq!(
        wakes.load(Ordering::Relaxed),
        before,
        "no sibling can request a frame during retirement"
    );
    assert!(first.is_cancelled());
    assert!(second.is_cancelled());
}

fn eager_poll_cannot_reopen_retired_owner() {
    let scheduler = UpdateScheduler::new();
    let frame = Rc::new(OwnerFrame::try_new(&scheduler).expect("owner frame"));
    let driver = frame.async_driver();
    let owner = Rc::clone(&frame);
    let token = driver
        .spawn_local_eager(Box::pin(async move {
            assert!(owner.retire().is_none());
            std::future::pending::<()>().await;
        }))
        .expect("refused task token");
    assert!(token.is_cancelled());
    assert_eq!(frame.async_driver().pending_task_count(), 0);
    assert_eq!(
        frame.pump_background(|| {}),
        Err(flui_scheduler::ExecutionError::Retired)
    );
}

fn independent_owner_turn_preserves_pending_demand() {
    for direct in [false, true] {
        let scheduler = UpdateScheduler::new();
        let owner = OwnerFrame::try_new(&scheduler).expect("owner frame");
        let foreign_scheduler = UpdateScheduler::new();
        let foreign = OwnerFrame::try_new(&foreign_scheduler).expect("foreign owner frame");
        let driver = owner.async_driver();
        let ran = Rc::new(std::cell::Cell::new(false));
        let observed = Rc::clone(&ran);
        let token = driver.spawn_local(Box::pin(async move {
            observed.set(true);
        }));
        assert!(scheduler.is_frame_scheduled());
        if direct {
            assert_eq!(
                foreign.pump_background(|| {}).expect("foreign owner turn"),
                0
            );
        } else {
            let now = flui_scheduler::Instant::now();
            foreign
                .drive_frame(now, || {}, || {})
                .expect("foreign owner frame");
        }
        assert!(
            scheduler.is_frame_scheduled(),
            "an independent owner must not consume another scheduler's demand"
        );
        assert!(!ran.get());
        assert_eq!(scheduler.frame_count(), 0);
        owner
            .drive_frame(flui_scheduler::Instant::now(), || {}, || {})
            .expect("live owner frame");
        assert!(ran.get());
        assert!(!token.is_cancelled());
    }
}

/// During an existing unwind the hook's captures are destroyed under
/// containment, and the incoming unwind stays the failure (ADR-0281).
fn hook_retirement_during_unwind() {
    let drops = Arc::new(AtomicUsize::new(0));
    assert_panic(
        catch_unwind(AssertUnwindSafe(|| {
            let scheduler = UpdateScheduler::new();
            let frame =
                OwnerFrame::try_new(&scheduler).expect("the scheduler has no live owner frame");
            let bomb = DropBomb {
                drops: Arc::clone(&drops),
                armed: true,
            };
            frame.async_driver().set_request_frame(move || {
                let _capture = &bomb;
            });
            let _frame = frame;
            panic!("outer failure");
        })),
        "outer failure",
    );
    assert_eq!(drops.load(Ordering::Relaxed), 1);
}

/// A subscriber whose every event panics.
struct PanickingSubscriber;

impl tracing::Subscriber for PanickingSubscriber {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, _: &tracing::Event<'_>) {
        panic!("subscriber");
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

/// Spawns its future through a dead driver from its own `Drop`.
struct SpawnOnDrop {
    driver: flui_scheduler::AsyncDriver,
    future: Option<Pin<Box<ProbeFuture>>>,
}

impl Drop for SpawnOnDrop {
    fn drop(&mut self) {
        let future = self.future.take().expect("spawned once");
        let token = self.driver.spawn_local(future);
        assert!(token.is_cancelled());
    }
}

/// A spawn refused because the UI runtime is gone destroys the rejected future
/// under containment before any diagnostic runs, during an unwind too, and a
/// panicking subscriber changes neither (ADR-0281).
fn refused_spawn() {
    let dead = {
        let scheduler = UpdateScheduler::new();
        OwnerFrame::try_new(&scheduler)
            .expect("the scheduler has no live owner frame")
            .async_driver()
    };
    let drops = Arc::new(AtomicUsize::new(0));
    let observed = Rc::new(RefCell::new(None));
    tracing::subscriber::with_default(PanickingSubscriber, || {
        assert_panic(
            catch_unwind(AssertUnwindSafe(|| {
                let _spawn = SpawnOnDrop {
                    driver: dead.clone(),
                    future: Some(probe(Outcome::Pending, 2, &drops, &observed, None)),
                };
                panic!("outer failure");
            })),
            "outer failure",
        );
        assert_eq!(
            drops.load(Ordering::Relaxed),
            2,
            "destroyed under containment during the unwind"
        );

        let late = Arc::new(AtomicUsize::new(0));
        let capture = Counted(Arc::clone(&late));
        let token = dead.spawn_local(Box::pin(async move {
            let _capture = capture;
        }));
        assert!(token.is_cancelled());
        assert_eq!(late.load(Ordering::Relaxed), 1, "dropped once, at once");
    });
}

#[test]
fn async_driver_unwind_matrix() {
    let cases: &[(&str, fn())] = &[
        ("lazy_poll", lazy_poll),
        ("lazy_poll_one_drop", lazy_poll_one_drop),
        ("lazy_poll_two_drops", lazy_poll_two_drops),
        ("eager_poll", eager_poll),
        ("eager_poll_one_drop", eager_poll_one_drop),
        ("eager_poll_two_drops", eager_poll_two_drops),
        ("token_during_unwind", token_during_unwind),
        ("ready_retirement", ready_retirement),
        ("cancelled_retirement", cancelled_retirement),
        ("nested_retirement", nested_retirement),
        ("lazy_spawn_hook", lazy_spawn_hook),
        ("eager_spawn_hook", eager_spawn_hook),
        ("hook_retirement", hook_retirement),
        (
            "independent_owner_turn_preserves_pending_demand",
            independent_owner_turn_preserves_pending_demand,
        ),
        (
            "callback_retirement_closes_task_admission",
            callback_retirement_closes_task_admission,
        ),
        (
            "task_retirement_disarms_sibling_wakers",
            task_retirement_disarms_sibling_wakers,
        ),
        (
            "eager_poll_cannot_reopen_retired_owner",
            eager_poll_cannot_reopen_retired_owner,
        ),
        (
            "hook_retirement_during_unwind",
            hook_retirement_during_unwind,
        ),
        ("refused_spawn", refused_spawn),
    ];
    crate::run_table("async driver unwind", cases);
}
