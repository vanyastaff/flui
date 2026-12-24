//! The one lane a UI runtime's requests to its store go through.
//!
//! A store answers when it will: a Keychain or a Keystore call takes
//! milliseconds, a locked Secret Service waits for the user. So the calls run
//! off the owner thread, on one thread at a time and in the order they were
//! asked, which is what makes a read after a write read the written value on
//! every system. The thread holds one of the runtime's off-owner places
//! ([`crate::off_owner`]) and ends with the last request.

use std::collections::VecDeque;
use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_platform::capability::{ProviderContext, Resolver};
use flui_platform::{Unsupported, UnsupportedReason};

use super::{SecretBackend, SecretBytes, SecretChange, SecretError, SecretName, SecretRead};

/// The most requests that wait for the store at once; one more is refused. An
/// application holds a handful of secrets, so a longer line is a loop.
pub(crate) const MAX_WAITING: usize = 64;

/// A system's store, asked one request at a time and off the owner thread.
///
/// A system whose calls block answers a future that is ready at its first
/// poll, which `blocking` runs; the Secret Service's waits on the portal's
/// executor.
pub(crate) trait SecretStore: Send + Sync + 'static {
    fn read(&self, name: &SecretName) -> impl Future<Output = SecretRead> + Send;
    /// Replace what is stored under `name`, or leave it as it was.
    fn write(
        &self,
        name: &SecretName,
        secret: &SecretBytes,
    ) -> impl Future<Output = SecretChange> + Send;
    fn remove(&self, name: &SecretName) -> impl Future<Output = SecretChange> + Send;
}

enum Request {
    Read(SecretName, Resolver<SecretRead>),
    Write(SecretName, SecretBytes, Resolver<SecretChange>),
    Remove(SecretName, Resolver<SecretChange>),
}

impl Request {
    /// Ask `store` and answer. The owner retiring first leaves nothing waiting
    /// for the answer; what the store does without asking the user is done all
    /// the same.
    async fn run(self, store: &impl SecretStore) {
        match self {
            Self::Read(name, answer) => {
                let _ = answer.resolve(store.read(&name).await);
            }
            Self::Write(name, secret, answer) => {
                let _ = answer.resolve(store.write(&name, &secret).await);
            }
            Self::Remove(name, answer) => {
                let _ = answer.resolve(store.remove(&name).await);
            }
        }
    }

    fn refuse(self) {
        let refusal = SecretError::Unsupported(Unsupported::new(UnsupportedReason::Unavailable));
        match self {
            Self::Read(_, answer) => {
                let _ = answer.resolve(Err(refusal));
            }
            Self::Write(_, _, answer) | Self::Remove(_, answer) => {
                let _ = answer.resolve(Err(refusal));
            }
        }
    }
}

#[derive(Default)]
struct Line {
    waiting: VecDeque<Request>,
    /// Whether a thread serves the line: it takes what is added meanwhile.
    served: bool,
}

/// A runtime's requests to its store, answered one after another. Kept with
/// the runtime, so every handle of it shares the order.
#[derive(Clone, Default)]
pub(crate) struct Lane {
    line: Arc<CrossThreadMutex<Line>>,
}

impl Lane {
    /// Add `request` to the line, and have `start` give it a thread unless one
    /// serves it already.
    fn ask(&self, start: &dyn Fn(Service), request: Request) {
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
}

/// One turn of serving a line, off the owner thread. Where it ends early (a
/// store that panics, a thread that never starts), what waits in the line is
/// refused and the next request starts another.
pub(crate) struct Service {
    line: Arc<CrossThreadMutex<Line>>,
    /// Whether the line was found empty and given up.
    ended: bool,
}

impl Service {
    /// Ask `store` for each request of the line, until none is left.
    pub(crate) async fn serve(mut self, store: impl SecretStore) {
        while let Some(request) = self.next() {
            request.run(&store).await;
        }
    }

    /// The next request. `None` gives the line up in the same step, so a
    /// request added after it starts a service of its own.
    fn next(&mut self) -> Option<Request> {
        let mut line = self.line.lock();
        let next = line.waiting.pop_front();
        self.ended = next.is_none();
        line.served = !self.ended;
        next
    }
}

impl Drop for Service {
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

/// How to serve a store whose calls block: on a thread of the runtime
/// acquiring in `ctx`, one place of its off-owner places held. `reach` makes
/// the store there, once a service.
#[cfg(any(test, not(target_os = "linux")))]
pub(crate) fn blocking<S: SecretStore>(
    places: crate::off_owner::OffOwner,
    reach: impl Fn() -> S + Send + Sync + 'static,
) -> impl Fn(Service) + 'static {
    let reach = Arc::new(reach);
    move |service| {
        let reach = Arc::clone(&reach);
        // No thread takes it: the service drops unserved, which refuses the
        // line.
        let _ = places.spawn("flui-secrets", move || {
            let served = std::pin::pin!(service.serve(reach()));
            let mut now = std::task::Context::from_waker(std::task::Waker::noop());
            assert!(
                served.poll(&mut now).is_ready(),
                "BUG: a store whose calls block answers at the first poll"
            );
        });
    }
}

/// [`SecretBackend`] over a [`SecretStore`], asked through the runtime's lane.
pub(crate) struct LaneSecrets {
    lane: Lane,
    start: Box<dyn Fn(Service)>,
}

impl LaneSecrets {
    /// The lane of the runtime acquiring in `ctx`, each turn of it served as
    /// `start` says.
    pub(crate) fn new(ctx: &ProviderContext<'_>, start: impl Fn(Service) + 'static) -> Self {
        Self {
            lane: Lane::clone(&ctx.runtime_local::<Lane>()),
            start: Box::new(start),
        }
    }

    fn ask(&self, request: Request) {
        self.lane.ask(&*self.start, request);
    }
}

impl SecretBackend for LaneSecrets {
    fn read(&self, name: SecretName, answer: Resolver<SecretRead>) {
        self.ask(Request::Read(name, answer));
    }

    fn write(&self, name: SecretName, secret: SecretBytes, answer: Resolver<SecretChange>) {
        self.ask(Request::Write(name, secret, answer));
    }

    fn remove(&self, name: SecretName, answer: Resolver<SecretChange>) {
        self.ask(Request::Remove(name, answer));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;

    use flui_foundation::sync::CrossThreadMutex;

    use flui_platform::capability::{Abandoned, Completion};

    use super::{Lane, LaneSecrets, MAX_WAITING, SecretStore, blocking};
    use crate::off_owner::OffOwner;
    use crate::secrets::{
        SecretBackend as _, SecretBytes, SecretChange, SecretError, SecretName, SecretRead,
    };
    use crate::testing::owner::TestOwner;

    const NAME: SecretName = SecretName::from_static("session");
    const BROKEN: SecretName = SecretName::from_static("broken");

    /// One value in memory, each call waiting for a word on `go`.
    #[derive(Clone)]
    struct Slow {
        go: Arc<CrossThreadMutex<mpsc::Receiver<()>>>,
        kept: Arc<CrossThreadMutex<Option<SecretBytes>>>,
    }

    impl SecretStore for Slow {
        async fn read(&self, name: &SecretName) -> SecretRead {
            self.go.lock().recv().ok();
            assert_ne!(*name, BROKEN, "the store panics");
            Ok(self.kept.lock().clone())
        }

        async fn write(&self, _: &SecretName, secret: &SecretBytes) -> SecretChange {
            self.go.lock().recv().ok();
            *self.kept.lock() = Some(secret.clone());
            Ok(())
        }

        async fn remove(&self, _: &SecretName) -> SecretChange {
            self.go.lock().recv().ok();
            *self.kept.lock() = None;
            Ok(())
        }
    }

    fn slow() -> (LaneSecrets, OffOwner, mpsc::Sender<()>) {
        let (go, waits) = mpsc::channel();
        let store = Slow {
            go: Arc::new(CrossThreadMutex::new(waits)),
            kept: Arc::default(),
        };
        let places = OffOwner::default();
        let secrets = LaneSecrets {
            lane: Lane::default(),
            start: Box::new(blocking(places.clone(), move || store.clone())),
        };
        (secrets, places, go)
    }

    fn read(owner: &TestOwner, secrets: &LaneSecrets, name: SecretName) -> Completion<SecretRead> {
        let (completion, answer) = owner.completions().pending();
        secrets.read(name, answer);
        completion
    }

    fn text(read: Result<SecretRead, Abandoned>) -> Option<String> {
        let secret = read.expect("answered").expect("read")?;
        secret.expose_str().map(str::to_owned)
    }

    /// Requests are answered in the order they were asked, on one thread: the
    /// others of the runtime stay free for its other work.
    #[test]
    fn a_read_after_a_write_reads_what_was_written() {
        let owner = TestOwner::new();
        let (secrets, places, go) = slow();
        let before = read(&owner, &secrets, NAME);
        let (kept, answer) = owner.completions().pending();
        secrets.write(NAME, SecretBytes::from("token".to_owned()), answer);
        let after = read(&owner, &secrets, NAME);
        let (removed, answer) = owner.completions().pending();
        secrets.remove(NAME, answer);
        let last = read(&owner, &secrets, NAME);
        let mut free = Vec::new();
        while let Some(place) = places.place() {
            free.push(place);
        }
        assert_eq!(free.len(), crate::off_owner::MAX_IN_FLIGHT - 1);
        for _ in 0..5 {
            go.send(()).expect("the lane waits");
        }
        assert_eq!(text(owner.settle(before)), None);
        assert_eq!(owner.settle(kept), Ok(Ok(())));
        assert_eq!(text(owner.settle(after)).as_deref(), Some("token"));
        assert_eq!(owner.settle(removed), Ok(Ok(())));
        assert_eq!(text(owner.settle(last)), None);
    }

    /// A line as long as it gets refuses one more, and a store that panics
    /// refuses what waited behind the request it died of and serves the next.
    #[test]
    fn a_full_line_and_a_store_that_panics_leave_no_request_unanswered() {
        let owner = TestOwner::new();
        let (secrets, _, go) = slow();
        let broken = read(&owner, &secrets, BROKEN);
        // The thread has taken that one once the line is empty.
        while !secrets.lane.line.lock().waiting.is_empty() {
            std::thread::yield_now();
        }
        let waiting: Vec<_> = (0..MAX_WAITING)
            .map(|_| read(&owner, &secrets, NAME))
            .collect();
        let refused = |answer: Result<SecretRead, Abandoned>| matches!(answer, Ok(Err(SecretError::Unsupported(why))) if why.is_retryable());
        assert!(refused(owner.settle(read(&owner, &secrets, NAME))));

        go.send(()).expect("the lane waits");
        assert!(matches!(
            owner.settle(broken),
            Err(Abandoned::ProviderDropped)
        ));
        for one in waiting {
            assert!(refused(owner.settle(one)));
        }
        go.send(()).expect("kept by the store");
        assert_eq!(text(owner.settle(read(&owner, &secrets, NAME))), None);
    }

    /// Where no thread is free the request is refused, and asked again once
    /// one is, it is served.
    #[test]
    fn a_request_no_thread_takes_is_refused() {
        let owner = TestOwner::new();
        let (secrets, places, go) = slow();
        let taken: Vec<_> = std::iter::from_fn(|| places.place()).collect();
        let refused = owner.settle(read(&owner, &secrets, NAME));
        assert!(matches!(refused, Ok(Err(SecretError::Unsupported(_)))));
        drop(taken);
        go.send(()).expect("kept by the store");
        assert_eq!(text(owner.settle(read(&owner, &secrets, NAME))), None);
    }
}
