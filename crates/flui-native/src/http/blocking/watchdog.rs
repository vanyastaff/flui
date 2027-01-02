//! The time limits of a client's requests, kept by one thread.

use std::collections::BTreeSet;
use std::sync::{Arc, Weak};
use std::time::Instant;

use flui_foundation::panic::{catch, discard_payload};
use flui_foundation::sync::{CrossThreadCondvar, CrossThreadMutex, CrossThreadMutexGuard};
use flui_platform::http::HttpError;
use rustc_hash::FxHashMap;

use super::exchange::Exchange;

/// Looks at each exchange of a client when one of its limits may have passed
/// ([`Exchange::look`]), on one thread that starts with the first request and
/// leaves once the client is gone and no exchange is left.
///
/// An exchange is looked at when its next limit would fall, not told of each
/// time its server speaks: a chunk that arrives costs the watchdog nothing.
#[derive(Default)]
pub(super) struct Watchdog {
    state: CrossThreadMutex<WatchList>,
    changed: CrossThreadCondvar,
    #[cfg(test)]
    pub(super) fail_next_spawn: std::sync::atomic::AtomicBool,
}

#[derive(Default)]
struct WatchList {
    /// When each exchange is looked at next, the soonest first.
    looks: BTreeSet<(Instant, u64)>,
    exchanges: FxHashMap<u64, (Instant, Weak<Exchange>)>,
    /// The next exchange's number. One is taken per request a client starts,
    /// so 2^64 is not reached.
    next: u64,
    running: bool,
    closed: bool,
}

impl WatchList {
    /// Has exchange `id` looked at at `next`, or never again.
    fn set(&mut self, id: u64, next: Option<Instant>) {
        let Some((at, _)) = self.exchanges.get_mut(&id) else {
            // It ended meanwhile.
            return;
        };
        self.looks.remove(&(*at, id));
        if let Some(next) = next {
            *at = next;
            self.looks.insert((next, id));
        } else {
            self.exchanges.remove(&id);
        }
    }
}

/// The watchdog's hold of one exchange: given up when it drops, so a request
/// that ended leaves nothing behind.
pub(super) struct Watch {
    watchdog: Weak<Watchdog>,
    id: u64,
}

impl Drop for Watch {
    fn drop(&mut self) {
        let Some(watchdog) = self.watchdog.upgrade() else {
            return;
        };
        let leave = {
            let mut watch_list = watchdog.lock();
            watch_list.set(self.id, None);
            watch_list.closed && watch_list.looks.is_empty()
        };
        if leave {
            watchdog.changed.notify_all();
        }
    }
}

impl Watchdog {
    fn lock(&self) -> CrossThreadMutexGuard<'_, WatchList> {
        self.state.lock()
    }

    /// Stop `exchange` once a limit of its passed, unless it drops first.
    ///
    /// # Errors
    ///
    /// [`HttpError::Host`] when the watchdog's thread cannot start.
    pub(super) fn watch(self: &Arc<Self>, exchange: &Arc<Exchange>) -> Result<(), HttpError> {
        let Some(at) = exchange.look(Instant::now()) else {
            // Without a limit, or past one already.
            return Ok(());
        };
        let (id, soonest) = {
            let mut watch_list = self.lock();
            if !watch_list.running {
                #[cfg(test)]
                if self
                    .fail_next_spawn
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    return Err(HttpError::Host {
                        detail: "starting the watchdog's thread: injected failure".to_owned(),
                    });
                }
                let watchdog = Arc::clone(self);
                std::thread::Builder::new()
                    .name("flui-http-watchdog".to_owned())
                    .spawn(move || watchdog.keep())
                    .map_err(|error| HttpError::Host {
                        detail: format!("starting the watchdog's thread: {error}"),
                    })?;
                watch_list.running = true;
            }
            let id = watch_list.next;
            watch_list.next = watch_list.next.saturating_add(1);
            watch_list.looks.insert((at, id));
            watch_list
                .exchanges
                .insert(id, (at, Arc::downgrade(exchange)));
            (id, watch_list.looks.first() == Some(&(at, id)))
        };
        let watch = Watch {
            watchdog: Arc::downgrade(self),
            id,
        };
        assert!(
            exchange.watch.set(watch).is_ok(),
            "BUG: an exchange is watched once"
        );
        if soonest {
            self.changed.notify_all();
        }
        Ok(())
    }

    /// The client is gone: the thread leaves with the last exchange.
    pub(super) fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    #[cfg(test)]
    pub(super) fn is_running(&self) -> bool {
        self.lock().running
    }

    /// How many exchanges are watched.
    #[cfg(test)]
    pub(super) fn kept(&self) -> usize {
        self.lock().exchanges.len()
    }

    /// The watchdog's thread.
    fn keep(&self) {
        let mut watch_list = self.lock();
        loop {
            let Some(&(at, id)) = watch_list.looks.first() else {
                if watch_list.closed {
                    watch_list.running = false;
                    return;
                }
                self.changed.wait(&mut watch_list);
                continue;
            };
            let now = Instant::now();
            if at > now {
                let _woken_or_due = self.changed.wait_until(&mut watch_list, at);
                continue;
            }
            let exchange = watch_list
                .exchanges
                .get(&id)
                .map(|(_, exchange)| exchange.clone());
            drop(watch_list);
            // Outside the lock: a stop aborts into the stack and wakes the
            // caller, whose waker may panic, and an exchange that ends here
            // gives up its watch; the other exchanges still count.
            let next = catch(|| exchange?.upgrade()?.look(now)).unwrap_or_else(|panic| {
                discard_payload(panic.into_payload());
                None
            });
            watch_list = self.lock();
            watch_list.set(id, next);
        }
    }
}
