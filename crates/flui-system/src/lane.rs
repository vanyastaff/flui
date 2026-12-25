//! One line of a UI runtime's requests to a service that blocks or waits for
//! the user, answered in the order they were asked.
//!
//! The requests run off the owner thread, one at a time. The thread holds one
//! of the runtime's off-owner places ([`crate::off_owner`]) and ends with the
//! last request.

use std::collections::VecDeque;
use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;

/// The most requests that wait in one line; one more is refused. A user makes
/// a handful at once, so a longer line is a loop.
pub(crate) const MAX_WAITING: usize = 64;

/// A request that waits in a [`Lane`].
pub(crate) trait Request: Send + 'static {
    /// Answer that it was not carried out and may be asked again.
    fn refuse(self);
}

struct Line<R: Send> {
    waiting: VecDeque<R>,
    /// Whether a thread serves the line: it takes what is added meanwhile.
    served: bool,
}

/// A runtime's requests of one kind, answered one after another. Kept with
/// the runtime, so every handle of it shares the order.
pub(crate) struct Lane<R: Send> {
    line: Arc<CrossThreadMutex<Line<R>>>,
}

impl<R: Send> Default for Lane<R> {
    fn default() -> Self {
        Self {
            line: Arc::new(CrossThreadMutex::new(Line {
                waiting: VecDeque::new(),
                served: false,
            })),
        }
    }
}

impl<R: Send> Clone for Lane<R> {
    fn clone(&self) -> Self {
        Self {
            line: Arc::clone(&self.line),
        }
    }
}

impl<R: Request> Lane<R> {
    /// Add `request` to the line, and have `start` give it a thread unless one
    /// serves it already.
    pub(crate) fn ask(&self, start: &dyn Fn(Service<R>), request: R) {
        let mut line = self.line.lock();
        if line.waiting.len() >= MAX_WAITING {
            drop(line);
            request.refuse();
            return;
        }
        line.waiting.push_back(request);
        if std::mem::replace(&mut line.served, true) {
            return;
        }
        drop(line);
        start(Service {
            line: Arc::clone(&self.line),
            ended: false,
        });
    }

    /// Whether every request asked so far was taken to be served.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.line.lock().waiting.is_empty()
    }
}

/// One turn of serving a line, off the owner thread. Where it ends early (a
/// service that panics, a thread that never starts), what waits in the line is
/// refused and the next request starts another.
pub(crate) struct Service<R: Request> {
    line: Arc<CrossThreadMutex<Line<R>>>,
    /// Whether the line was found empty and given up.
    ended: bool,
}

impl<R: Request> Service<R> {
    /// The next request. `None` gives the line up in the same step, so a
    /// request added after it starts a service of its own.
    pub(crate) fn next(&mut self) -> Option<R> {
        let mut line = self.line.lock();
        let next = line.waiting.pop_front();
        self.ended = next.is_none();
        line.served = !self.ended;
        next
    }
}

impl<R: Request> Drop for Service<R> {
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        let waiting = {
            let mut line = self.line.lock();
            line.served = false;
            std::mem::take(&mut line.waiting)
        };
        waiting.into_iter().for_each(Request::refuse);
    }
}

/// How to serve a line whose requests block: on a thread named `name` that
/// holds one of `places`, where `serve` runs them. `serve` answers a future
/// that never waits, so it is ready at its first poll.
#[cfg(any(test, not(target_os = "linux")))]
pub(crate) fn blocking<R: Request, Served: Future<Output = ()>>(
    places: crate::off_owner::OffOwner,
    name: &'static str,
    serve: impl Fn(Service<R>) -> Served + Send + Sync + 'static,
) -> impl Fn(Service<R>) + 'static {
    let serve = Arc::new(serve);
    move |service| {
        let serve = Arc::clone(&serve);
        // No thread takes it: the service drops unserved, which refuses the
        // line.
        let _ = places.spawn(name, move || {
            let served = std::pin::pin!(serve(service));
            let mut now = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(
                served.poll(&mut now).is_ready(),
                "BUG: a request that blocks answers at the first poll"
            );
        });
    }
}
