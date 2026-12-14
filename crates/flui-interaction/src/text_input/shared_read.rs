//! One host read that every reader asking while it is in flight shares
//! (ADR-0152 §5), so a burst of pastes holds one copy of the text and asks
//! the host once.

use std::{cell::RefCell, rc::Rc};

use flui_foundation::panic::FirstPanic;

use flui_platform::{
    ClipboardRead,
    capability::{Abandoned, Completion, CompletionSource, Resolver},
};

/// The readers one host read answers.
type Readers = Rc<RefCell<Vec<Resolver<ClipboardRead>>>>;

/// The read in flight of every handle of one UI runtime, if one is.
#[derive(Clone, Default)]
pub(crate) struct SharedRead {
    in_flight: Rc<RefCell<Option<Readers>>>,
}

impl SharedRead {
    /// The clipboard changes under this runtime's own write or claim: a read
    /// asked after it must not join a read asked before, whose answer may be
    /// the old text. The read in flight keeps answering its own readers.
    pub(crate) fn changed(&self) {
        let ended = self.in_flight.borrow_mut().take();
        drop(ended);
    }
    /// A completion for one more reader. It joins the read in flight, which
    /// it shares until that read's answer is handed out; otherwise `start`
    /// asks the host, answering a resolver that settles through
    /// `completions`.
    pub(crate) fn read(
        &self,
        completions: &CompletionSource,
        start: impl FnOnce(Resolver<ClipboardRead>),
    ) -> Completion<ClipboardRead> {
        let (completion, answer) = completions.pending();
        let readers = {
            let mut in_flight = self.in_flight.borrow_mut();
            if let Some(readers) = in_flight.as_ref() {
                readers.borrow_mut().push(answer);
                return completion;
            }
            let readers: Readers = Rc::new(RefCell::new(vec![answer]));
            *in_flight = Some(Rc::clone(&readers));
            readers
        };
        let (host, resolver) = completions.pending();
        let fan_out = FanOut {
            in_flight: Rc::clone(&self.in_flight),
            readers,
        };
        host.on_complete(move |outcome| fan_out.answer(outcome));
        // The backend may be an application's: no borrow is held while it
        // runs, and a panic in it drops the resolver, which abandons the
        // read and its readers.
        start(resolver);
        completion
    }
}

/// Hands one host read's answer to its readers.
struct FanOut {
    in_flight: Rc<RefCell<Option<Readers>>>,
    readers: Readers,
}

impl FanOut {
    /// Ends this read: the next reader starts another. Only this read's own
    /// entry is cleared, never a later one.
    fn take_readers(&self) -> Vec<Resolver<ClipboardRead>> {
        {
            let mut in_flight = self.in_flight.borrow_mut();
            if in_flight
                .as_ref()
                .is_some_and(|current| Rc::ptr_eq(current, &self.readers))
            {
                *in_flight = None;
            }
        }
        std::mem::take(&mut *self.readers.borrow_mut())
    }

    /// Every reader gets the same answer. An abandoned read abandons its
    /// readers: each resolver dropped here unresolved answers
    /// [`Abandoned::ProviderDropped`]. Each delivery is contained (it wakes
    /// the owner, whose hook may panic), so the readers after a failed one
    /// still get the answer, and the first failure goes on after them.
    fn answer(&self, outcome: Result<ClipboardRead, Abandoned>) {
        let readers = self.take_readers();
        let mut failure = FirstPanic::new();
        for reader in readers {
            match &outcome {
                // A retired owner has nobody left to answer.
                Ok(read) => failure.contain(|| {
                    let _ = reader.resolve(read.clone());
                }),
                Err(_) => failure.contain(|| drop(reader)),
            };
        }
        failure.resume();
    }
}

impl Drop for FanOut {
    /// The owner retired before the host answered, dropping the waiting
    /// closure unrun: the readers go with it, each drop contained, and the
    /// next read starts afresh. While the thread already unwinds, the first
    /// failure is discarded rather than raised into a second panic.
    fn drop(&mut self) {
        let incoming_failure = std::thread::panicking();
        let readers = self.take_readers();
        let mut failure = FirstPanic::new();
        for reader in readers {
            failure.contain(|| drop(reader));
        }
        if !incoming_failure {
            failure.resume();
        }
    }
}

/// Readers sharing one host read for a specific key `K` (ADR-0312 §7).
type KeyedReaders<T> = Rc<RefCell<Vec<Resolver<T>>>>;

/// In-flight table mapping each active ask key to its waiting readers.
type KeyedInFlight<K, T> = Rc<RefCell<Vec<(K, KeyedReaders<T>)>>>;

/// In-flight reads keyed by `K` (e.g. `ClipboardAsk`), so only readers asking
/// the exact same formats and limits share one host read (ADR-0312 §7).
pub(crate) struct SharedKeyedRead<K, T> {
    in_flight: KeyedInFlight<K, T>,
}

impl<K, T> Default for SharedKeyedRead<K, T> {
    fn default() -> Self {
        Self {
            in_flight: Rc::new(RefCell::new(Vec::new())),
        }
    }
}

impl<K, T> Clone for SharedKeyedRead<K, T> {
    fn clone(&self) -> Self {
        Self {
            in_flight: Rc::clone(&self.in_flight),
        }
    }
}

impl<K: Clone + PartialEq + 'static, T: Clone + 'static> SharedKeyedRead<K, T> {
    /// Ends sharing for every in-flight key (e.g. after a clipboard write).
    pub(crate) fn changed(&self) {
        let ended = std::mem::take(&mut *self.in_flight.borrow_mut());
        drop(ended);
    }

    /// Joins an in-flight read matching `key`, or starts a new host read.
    pub(crate) fn read(
        &self,
        key: K,
        completions: &CompletionSource,
        start: impl FnOnce(K, Resolver<T>),
    ) -> Completion<T> {
        let (completion, answer) = completions.pending();
        let readers = {
            let mut in_flight = self.in_flight.borrow_mut();
            if let Some((_, readers)) = in_flight.iter().find(|(k, _)| k == &key) {
                readers.borrow_mut().push(answer);
                return completion;
            }
            let readers: KeyedReaders<T> = Rc::new(RefCell::new(vec![answer]));
            in_flight.push((key.clone(), Rc::clone(&readers)));
            readers
        };
        let (host, resolver) = completions.pending();
        let fan_out = KeyedFanOut {
            in_flight: Rc::clone(&self.in_flight),
            readers,
        };
        host.on_complete(move |outcome| fan_out.answer(outcome));
        start(key, resolver);
        completion
    }
}

struct KeyedFanOut<K, T> {
    in_flight: KeyedInFlight<K, T>,
    readers: KeyedReaders<T>,
}

impl<K, T: Clone + 'static> KeyedFanOut<K, T> {
    fn take_readers(&self) -> Vec<Resolver<T>> {
        {
            let mut in_flight = self.in_flight.borrow_mut();
            if let Some(idx) = in_flight
                .iter()
                .position(|(_, current)| Rc::ptr_eq(current, &self.readers))
            {
                let _ = in_flight.swap_remove(idx);
            }
        }
        std::mem::take(&mut *self.readers.borrow_mut())
    }

    fn answer(&self, outcome: Result<T, Abandoned>) {
        let readers = self.take_readers();
        let mut failure = FirstPanic::new();
        for reader in readers {
            match &outcome {
                Ok(read) => failure.contain(|| {
                    let _ = reader.resolve(read.clone());
                }),
                Err(_) => failure.contain(|| drop(reader)),
            };
        }
        failure.resume();
    }
}

impl<K, T> Drop for KeyedFanOut<K, T> {
    fn drop(&mut self) {
        let incoming_failure = std::thread::panicking();
        let readers = {
            let mut in_flight = self.in_flight.borrow_mut();
            if let Some(idx) = in_flight
                .iter()
                .position(|(_, current)| Rc::ptr_eq(current, &self.readers))
            {
                let _ = in_flight.swap_remove(idx);
            }
            drop(in_flight);
            std::mem::take(&mut *self.readers.borrow_mut())
        };
        let mut failure = FirstPanic::new();
        for reader in readers {
            failure.contain(|| drop(reader));
        }
        if !incoming_failure {
            failure.resume();
        }
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::sync::CrossThreadMutex as Mutex;
    use std::cell::Cell;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use flui_platform::capability::{OwnerJob, OwnerPoster, OwnerScope, PendingCompletions};

    use super::*;

    /// Where a test keeps what a reader settled with.
    type Settled = Rc<RefCell<Option<Result<ClipboardRead, Abandoned>>>>;

    /// A wake hook that panics once, after queueing the job it woke for, as
    /// a faulty owner hook does: the readers after it still get the answer.
    #[test]
    fn a_wake_that_panics_mid_fan_out_leaves_the_other_readers_answered() {
        let queue: Arc<Mutex<Vec<OwnerJob>>> = Arc::default();
        let posts = Arc::new(AtomicUsize::new(0));
        let poster = OwnerPoster::new({
            let (queue, posts) = (Arc::clone(&queue), Arc::clone(&posts));
            move |job| {
                queue.lock().push(job);
                // The host's answer is the first post; the first reader's
                // delivery is the second.
                assert_ne!(
                    posts.fetch_add(1, Ordering::SeqCst),
                    1,
                    "the wake hook fails"
                );
                Ok(())
            }
        });
        let pending = PendingCompletions::new();
        let completions = CompletionSource::new(poster, pending.clone());
        let turn = || {
            let jobs = std::mem::take(&mut *queue.lock());
            let scope = OwnerScope::new(&pending);
            for job in jobs {
                job.run(&scope);
            }
        };

        let shared = SharedRead::default();
        let host = Cell::new(None);
        let settled: Vec<Settled> = (0..3)
            .map(|_| {
                let completion = shared.read(&completions, |answer| host.set(Some(answer)));
                let sink = Rc::new(RefCell::new(None));
                let into = Rc::clone(&sink);
                completion.on_complete(move |outcome| {
                    into.replace(Some(outcome));
                });
                sink
            })
            .collect();
        let text: Arc<str> = Arc::from("shared");
        let _ = host
            .take()
            .expect("one host read")
            .resolve(Ok(Some(Arc::clone(&text))));
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(turn));
        assert!(failed.is_err(), "the first failure goes on");
        turn();
        for reader in &settled {
            assert_eq!(*reader.borrow(), Some(Ok(Ok(Some(Arc::clone(&text))))));
        }
    }

    /// Ask-keyed rich reads share a single host call only when the asks
    /// (formats and limits) match, and a write ends sharing (ADR-0312 §7).
    #[test]
    fn keyed_reads_share_only_identical_asks_and_end_on_write() {
        use flui_platform::transfer::data::{TransferLimits, TransferPayload};
        use flui_platform::{ClipboardAsk, ClipboardFormat, ClipboardPayloadRead};

        let queue: Arc<Mutex<Vec<OwnerJob>>> = Arc::default();
        let poster = OwnerPoster::new({
            let queue = Arc::clone(&queue);
            move |job| {
                queue.lock().push(job);
                Ok(())
            }
        });
        let pending = PendingCompletions::new();
        let completions = CompletionSource::new(poster, pending.clone());
        let turn = || {
            let jobs = std::mem::take(&mut *queue.lock());
            let scope = OwnerScope::new(&pending);
            for job in jobs {
                job.run(&scope);
            }
        };

        let shared: SharedKeyedRead<ClipboardAsk, ClipboardPayloadRead> =
            SharedKeyedRead::default();
        let started = Rc::new(RefCell::new(Vec::new()));

        let ask_html = ClipboardAsk::new(
            vec![ClipboardFormat::Html],
            TransferLimits::default().with_max_bytes(1024),
        );
        let ask_other_limit = ClipboardAsk::new(
            vec![ClipboardFormat::Html],
            TransferLimits::default().with_max_bytes(512),
        );

        let attach = |completion: Completion<ClipboardPayloadRead>| {
            let sink: Rc<RefCell<Option<Result<ClipboardPayloadRead, Abandoned>>>> =
                Rc::new(RefCell::new(None));
            let into = Rc::clone(&sink);
            completion.on_complete(move |outcome| {
                into.replace(Some(outcome));
            });
            sink
        };

        let s1 = attach(shared.read(ask_html.clone(), &completions, |_, r| {
            started.borrow_mut().push(r);
        }));
        let s2 = attach(shared.read(ask_html.clone(), &completions, |_, r| {
            started.borrow_mut().push(r);
        }));
        let s3 = attach(shared.read(ask_other_limit, &completions, |_, r| {
            started.borrow_mut().push(r);
        }));
        assert_eq!(
            started.borrow().len(),
            2,
            "identical asks share one host read; different limits start a second"
        );

        // A write ends sharing for subsequent reads with the same ask.
        shared.changed();
        let s4 = attach(shared.read(ask_html, &completions, |_, r| {
            started.borrow_mut().push(r);
        }));
        assert_eq!(started.borrow().len(), 3, "write breaks sharing");

        let mut resolvers = std::mem::take(&mut *started.borrow_mut());
        let r3 = resolvers.pop().unwrap();
        let r2 = resolvers.pop().unwrap();
        let r1 = resolvers.pop().unwrap();
        let _ = r1.resolve(Ok(Some(TransferPayload::Html("<b>one</b>".into()))));
        let _ = r2.resolve(Ok(Some(TransferPayload::Html("<b>two</b>".into()))));
        let _ = r3.resolve(Ok(Some(TransferPayload::Html("<b>three</b>".into()))));
        turn();
        turn();

        assert_eq!(
            *s1.borrow(),
            Some(Ok(Ok(Some(TransferPayload::Html("<b>one</b>".into())))))
        );
        assert_eq!(
            *s2.borrow(),
            Some(Ok(Ok(Some(TransferPayload::Html("<b>one</b>".into())))))
        );
        assert_eq!(
            *s3.borrow(),
            Some(Ok(Ok(Some(TransferPayload::Html("<b>two</b>".into())))))
        );
        assert_eq!(
            *s4.borrow(),
            Some(Ok(Ok(Some(TransferPayload::Html("<b>three</b>".into())))))
        );
    }
}
