//! Public-API tests for [`StreamBuilder`].
//!
//! Driven through the real `flui_widgets::prelude` surface and a real
//! frame of a UI runtime (`Tester::pump`).
//!
//! # Scenarios
//!
//! Tracking events and errors of a stream until completion, the builder
//! running with initial data, initial data being ignored on reconfigure, and
//! transitions to another stream or to none.

use std::collections::VecDeque;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll, Waker};

use flui_testing::scenario::Tester;
use flui_widgets::ConnectionState;
use flui_widgets::Stream;
use std::cell::RefCell;

// Exercise the public prelude import path.
use flui_widgets::prelude::*;
use flui_widgets::{SizedBox, SnapshotBuilder, StreamFactory};

/// Deliberately neither `Clone` nor `Copy`.
#[derive(Debug, PartialEq)]
struct Payload(i32);

/// Likewise for the error.
#[derive(Debug, PartialEq)]
struct Boom(&'static str);

/// One queued stream event; `None` ends the stream.
type Event = Option<Result<Payload, Boom>>;

/// What a build observed, flattened so the test can assert without `Clone`.
#[derive(Debug, PartialEq, Clone, Copy)]
struct BuildSnapshot {
    state: ConnectionState,
    data: Option<i32>,
    error: Option<&'static str>,
}

#[derive(Default)]
struct Channel {
    events: RefCell<VecDeque<Event>>,
    waker: RefCell<Option<Waker>>,
    subscriptions: AtomicUsize,
}

struct Controlled {
    channel: Rc<Channel>,
}

impl Stream for Controlled {
    type Item = Result<Payload, Boom>;

    fn poll_next(self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let event = self.channel.events.borrow_mut().pop_front();
        if let Some(event) = event {
            return Poll::Ready(event);
        }
        let _prev = self.channel.waker.borrow_mut().replace(ctx.waker().clone());
        Poll::Pending
    }
}

/// Test-side producer.
#[derive(Clone)]
struct Sender {
    channel: Rc<Channel>,
}

impl Sender {
    fn new() -> Self {
        Self {
            channel: Rc::new(Channel::default()),
        }
    }

    fn factory(&self) -> StreamFactory<Payload, Boom> {
        let channel = Rc::clone(&self.channel);
        Rc::new(move || {
            channel.subscriptions.fetch_add(1, Ordering::Relaxed);
            Box::pin(Controlled {
                channel: Rc::clone(&channel),
            })
        })
    }

    fn push(&self, event: Event) {
        self.channel.events.borrow_mut().push_back(event);
        let waker = self.channel.waker.borrow().clone();
        if let Some(waker) = waker {
            waker.wake_by_ref();
        }
    }

    fn data(&self, value: i32) {
        self.push(Some(Ok(Payload(value))));
    }

    fn error(&self, message: &'static str) {
        self.push(Some(Err(Boom(message))));
    }

    fn end(&self) {
        self.push(None);
    }
}

/// Records every snapshot the builder was handed, by reference.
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

fn active(data: Option<i32>, error: Option<&'static str>) -> BuildSnapshot {
    BuildSnapshot {
        state: ConnectionState::Active,
        data,
        error,
    }
}

fn waiting(data: Option<i32>, error: Option<&'static str>) -> BuildSnapshot {
    BuildSnapshot {
        state: ConnectionState::Waiting,
        data,
        error,
    }
}

/// `'tracks events and errors of stream until completion'`:
/// `Waiting` → `Active(d)` → `Active(err)` → `Active(d)` → `Done`.
#[test]
pub(crate) fn stream_builder_data_error_data_then_done() {
    let log = Rc::new(RefCell::new(Vec::new()));
    let sender = Sender::new();

    let mut t = Tester::mount(StreamBuilder::keyed(
        Some(1_u32),
        sender.factory(),
        recording_builder(Rc::clone(&log)),
    ));
    assert_eq!(last(&log), waiting(None, None));

    sender.data(1);
    t.pump();
    assert_eq!(last(&log), active(Some(1), None));

    sender.error("mid");
    t.pump();
    assert_eq!(
        last(&log),
        active(None, Some("mid")),
        "after_error clears the stale value"
    );

    sender.data(2);
    t.pump();
    assert_eq!(
        last(&log),
        active(Some(2), None),
        "after_data clears the stale error"
    );

    sender.end();
    t.pump();
    assert_eq!(
        last(&log),
        BuildSnapshot {
            state: ConnectionState::Done,
            data: Some(2),
            error: None
        },
        "after_done preserves the last value"
    );
}
