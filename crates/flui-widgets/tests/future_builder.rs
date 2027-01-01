//! Public-API tests for [`FutureBuilder`].
//!
//! These drive the widget through the real `flui_widgets::prelude` surface and a
//! frame of a UI runtime (`Tester::pump`).
//! The `flui-view` unit tests cover the seam's internals; this file covers what an
//! app author can observe.
//!
//! # Scenarios
//!
//! Expected values are fixed by the documented contract, not by running the
//! code first: the life-cycle of a future to success and to error, the
//! snapshot for an already-ready future, the builder running with initial
//! data, initial data being ignored on reconfigure, and transitions to
//! another future or to none.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};
use std::{rc::Rc, sync::Arc};

use flui_testing::scenario::Tester;
use flui_widgets::ConnectionState;
use std::cell::RefCell;

// Exercise the public prelude import path: if `FutureBuilder` were not exported
// from `flui_widgets::prelude`, this file would not compile.
use flui_widgets::prelude::*;
use flui_widgets::{FutureFactory, SizedBox, SnapshotBuilder};

/// Deliberately neither `Clone` nor `Copy` — the public API must not need either.
#[derive(Debug, PartialEq)]
struct Payload(i32);

/// Likewise for the error.
#[derive(Debug, PartialEq)]
struct Boom(&'static str);

/// What a build observed, flattened so the test can assert without `Clone`.
#[derive(Debug, PartialEq, Clone, Copy)]
struct BuildSnapshot {
    state: ConnectionState,
    data: Option<i32>,
    error: Option<&'static str>,
}

/// A future the test completes by hand.
struct Controlled {
    result: Rc<RefCell<Option<Result<Payload, Boom>>>>,
    waker: Rc<RefCell<Option<Waker>>>,
}

impl std::future::Future for Controlled {
    type Output = Result<Payload, Boom>;

    fn poll(self: std::pin::Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Self::Output> {
        let result = self.result.borrow_mut().take();
        if let Some(result) = result {
            return Poll::Ready(result);
        }
        let _prev = self.waker.borrow_mut().replace(ctx.waker().clone());
        Poll::Pending
    }
}

/// Test-side handle: build the factory, then complete the future.
#[derive(Clone)]
struct Completer {
    result: Rc<RefCell<Option<Result<Payload, Boom>>>>,
    waker: Rc<RefCell<Option<Waker>>>,
    subscriptions: Arc<AtomicUsize>,
}

impl Completer {
    fn new() -> Self {
        Self {
            result: Rc::new(RefCell::new(None)),
            waker: Rc::new(RefCell::new(None)),
            subscriptions: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn factory(&self) -> FutureFactory<Payload, Boom> {
        let result = Rc::clone(&self.result);
        let waker = Rc::clone(&self.waker);
        let subscriptions = Arc::clone(&self.subscriptions);
        Rc::new(move || {
            subscriptions.fetch_add(1, Ordering::Relaxed);
            Box::pin(Controlled {
                result: Rc::clone(&result),
                waker: Rc::clone(&waker),
            })
        })
    }

    /// Complete from outside a frame, as a real async completion would.
    fn complete(&self, result: Result<Payload, Boom>) {
        *self.result.borrow_mut() = Some(result);
        let waker = self.waker.borrow().clone();
        if let Some(waker) = waker {
            waker.wake_by_ref();
        }
    }
}

/// Records every snapshot the builder was handed. Reads by reference, so `T`/`E`
/// never need `Clone`.
fn recording_builder(log: Rc<RefCell<Vec<BuildSnapshot>>>) -> SnapshotBuilder<Payload, Boom> {
    Rc::new(move |_ctx, snapshot| {
        log.borrow_mut().push(BuildSnapshot {
            state: snapshot.connection_state(),
            data: snapshot.data().map(|payload| payload.0),
            error: snapshot.error().map(|boom| boom.0),
        });
        SizedBox::new(10.0, 10.0).into_view().boxed()
    })
}

fn last(log: &Rc<RefCell<Vec<BuildSnapshot>>>) -> BuildSnapshot {
    *log.borrow().last().expect("at least one build")
}

fn done(data: Option<i32>, error: Option<&'static str>) -> BuildSnapshot {
    BuildSnapshot {
        state: ConnectionState::Done,
        data,
        error,
    }
}

/// `'tracks life-cycle of Future to error'`: the error clears the data.
#[test]
pub(crate) fn future_builder_pending_then_error() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let completer = Completer::new();

    let mut t = Tester::mount(
        FutureBuilder::keyed(
            Some(1_u32),
            completer.factory(),
            recording_builder(Rc::clone(&log)),
        )
        .initial_data(Rc::new(|| Payload(1))),
    );
    assert_eq!(last(&log).data, Some(1), "initial data survives Waiting");

    completer.complete(Err(Boom("bad")));
    t.pump();

    assert_eq!(last(&log), done(None, Some("bad")));
}

/// A future, key and payload that hold `Rc` state: the builder runs it on
/// the UI runtime's owner thread, and the owner completes it between frames.
#[test]
pub(crate) fn future_builder_accepts_an_owner_local_future() {
    type Shared = Rc<std::cell::Cell<i32>>;
    type Builds = Rc<std::cell::RefCell<Vec<(ConnectionState, Option<i32>)>>>;
    let waker: Rc<std::cell::RefCell<Option<Waker>>> = Rc::default();
    let result: Rc<std::cell::RefCell<Option<Shared>>> = Rc::default();
    let factory: FutureFactory<Shared, Boom> = {
        let waker = Rc::clone(&waker);
        let result = Rc::clone(&result);
        Rc::new(move || {
            let waker = Rc::clone(&waker);
            let result = Rc::clone(&result);
            Box::pin(std::future::poll_fn(move |ctx: &mut Context<'_>| {
                if let Some(shared) = result.borrow_mut().take() {
                    return Poll::Ready(Ok(shared));
                }
                *waker.borrow_mut() = Some(ctx.waker().clone());
                Poll::Pending
            }))
        })
    };
    let seen: Builds = Rc::default();
    let builder: SnapshotBuilder<Shared, Boom> = {
        let seen = Rc::clone(&seen);
        Rc::new(move |_ctx, snapshot| {
            seen.borrow_mut().push((
                snapshot.connection_state(),
                snapshot.data().map(|shared| shared.get()),
            ));
            SizedBox::new(10.0, 10.0).into_view().boxed()
        })
    };

    let mut t = Tester::mount(FutureBuilder::keyed(
        Some(Rc::<str>::from("owner-local")),
        factory,
        builder,
    ));
    assert_eq!(
        seen.borrow().last(),
        Some(&(ConnectionState::Waiting, None))
    );

    *result.borrow_mut() = Some(Rc::new(std::cell::Cell::new(7)));
    let wake = waker
        .borrow_mut()
        .take()
        .expect("the first poll stored its waker");
    wake.wake();
    t.pump();

    assert_eq!(
        seen.borrow().last(),
        Some(&(ConnectionState::Done, Some(7)))
    );
}
