//! The windows the host handed the service, and the conversations to wake when one opens or an
//! event of the application is queued.
//!
//! Locked only to insert, prune, look up or clone a handle out. Nothing that is not this
//! module's runs under the lock: a window let go and a waker woken are dropped and woken after
//! it is released.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use flui_foundation::sync::CrossThreadMutex;
use flui_foundation::trail::Trail;
use flui_protocol::tree::WindowId;
use flui_protocol::window::Windows;
use flui_view::__runtime::WakeSlot;
use flui_view::dev_agent::AgentWindow;

/// What the registry knows of a window id.
pub(super) enum Lookup {
    /// Handed over and not yet seen closed.
    Open(AgentWindow),
    /// Handed over, and closed since.
    Closed,
    /// Never handed over.
    Unknown,
}

#[derive(Default)]
pub(super) struct Registry {
    inner: CrossThreadMutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// Each in an `Arc` of its own, so [`Registry::list`] tells the entry it found closed from
    /// one handed over under the same id since.
    open: BTreeMap<WindowId, Arc<AgentWindow>>,
    /// Ids seen closed, so a request naming one answers `gone` rather than `unknown_handle`.
    /// Grows by one per window the application opened.
    closed: BTreeSet<WindowId>,
    /// The application's trail, which every window of its host names; `None` before the first.
    trail: Option<Trail>,
    /// Each live conversation's wake, by conversation.
    watchers: BTreeMap<u64, Arc<WakeSlot>>,
}

impl Registry {
    /// Serve `window`. The wakes of the conversations to tell, for the caller to wake once
    /// this returns.
    #[must_use]
    pub(super) fn insert(&self, window: AgentWindow) -> Vec<Arc<WakeSlot>> {
        let mut inner = self.inner.lock();
        let trail = inner.trail.replace(window.trail().clone());
        inner.closed.remove(&window.id());
        let displaced = inner.open.insert(window.id(), Arc::new(window));
        let watchers = inner.watchers.values().map(Arc::clone).collect();
        drop(inner);
        drop((displaced, trail));
        watchers
    }

    pub(super) fn lookup(&self, id: WindowId) -> Lookup {
        let inner = self.inner.lock();
        match inner.open.get(&id) {
            Some(window) => Lookup::Open(AgentWindow::clone(window)),
            None if inner.closed.contains(&id) => Lookup::Closed,
            None => Lookup::Unknown,
        }
    }

    /// The application's trail, once a window was handed over: it stays when the window closes.
    pub(super) fn trail(&self) -> Option<Trail> {
        self.inner.lock().trail.clone()
    }

    /// The open windows, in id order, and whether none was handed over yet; the closed ones move out.
    pub(super) fn list(&self) -> Windows {
        // Asked with the lock let go: the port a window reads its state from may drop its
        // last reference in the asking, and with it the wake closure the port holds.
        let mut closed: Vec<(WindowId, Arc<AgentWindow>)> = self
            .inner
            .lock()
            .open
            .iter()
            .map(|(id, window)| (*id, Arc::clone(window)))
            .collect();
        closed.retain(|(_, window)| !window.is_open());
        let mut inner = self.inner.lock();
        let mut gone = Vec::with_capacity(closed.len());
        for (id, seen) in &closed {
            // A window handed over under this id since the asking is not the one seen closed.
            if inner
                .open
                .get(id)
                .is_some_and(|window| Arc::ptr_eq(window, seen))
            {
                gone.extend(inner.open.remove(id));
                inner.closed.insert(*id);
            }
        }
        // The trail comes with the first window and stays when that closes.
        let listed = if inner.trail.is_none() {
            Windows::starting()
        } else {
            Windows::new(inner.open.keys().copied().collect())
        };
        drop(inner);
        drop(gone);
        listed
    }

    /// The wakes of the live conversations, for the caller to wake once this returns.
    #[must_use]
    pub(super) fn watchers(&self) -> Vec<Arc<WakeSlot>> {
        self.inner
            .lock()
            .watchers
            .values()
            .map(Arc::clone)
            .collect()
    }

    /// Wake `wake` whenever a window is handed over or the application's event is queued
    /// ([`Self::watchers`]), until [`Self::unwatch`].
    pub(super) fn watch(&self, conversation: u64, wake: Arc<WakeSlot>) {
        self.inner.lock().watchers.insert(conversation, wake);
    }

    pub(super) fn unwatch(&self, conversation: u64) {
        let removed = self.inner.lock().watchers.remove(&conversation);
        drop(removed);
    }

    /// Let go of every window. The wakes of the live conversations, for the caller to wake
    /// once this returns.
    #[must_use]
    pub(super) fn clear(&self) -> Vec<Arc<WakeSlot>> {
        let mut inner = self.inner.lock();
        let open = (std::mem::take(&mut inner.open), inner.trail.take());
        inner.closed.clear();
        let watchers = inner.watchers.values().map(Arc::clone).collect();
        drop(inner);
        drop(open);
        watchers
    }
}

/// Wakes each of `wakes`. A waker that panics is contained by its slot.
pub(super) fn wake_all(wakes: Vec<Arc<WakeSlot>>) {
    for wake in wakes {
        wake.wake();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use flui_foundation::sync::CrossThreadMutex;
    use flui_foundation::trail::Trail;
    use flui_protocol::error::ErrorObject;
    use flui_protocol::session::ClientRole;
    use flui_protocol::tree::WindowId;
    use flui_protocol::window::Windows;
    use flui_view::__runtime::{AgentPort, LeaseId, Reply, WindowCall};
    use flui_view::dev_agent::WindowLease;

    use flui_view::dev_agent::AgentWindow;

    use super::{Lookup, Registry};

    /// A closed window's port whose only strong reference outside the registry's asking is
    /// let go in that asking, so the asking's upgrade is the last; its drop records whether the
    /// registry's lock was free, as a wake closure the port held would find it.
    struct LastReferenceInTheAsking {
        registry: Arc<Registry>,
        itself: CrossThreadMutex<Option<Arc<dyn AgentPort>>>,
        lock_free_at_drop: Arc<AtomicBool>,
    }

    impl AgentPort for LastReferenceInTheAsking {
        fn is_open(&self) -> bool {
            let itself = self.itself.lock().take();
            drop(itself);
            false
        }

        fn open_lease(&self, _: ClientRole, _: Reply<WindowLease>) -> Result<(), ErrorObject> {
            unreachable!("the registry opens no lease")
        }

        fn call(&self, _: LeaseId, _: WindowCall) -> Result<(), ErrorObject> {
            unreachable!("the registry makes no call")
        }
    }

    impl Drop for LastReferenceInTheAsking {
        fn drop(&mut self) {
            let free = self.registry.inner.try_lock().is_some();
            self.lock_free_at_drop.store(free, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_closed_windows_last_port_reference_drops_with_the_registry_unlocked() {
        let registry = Arc::new(Registry::default());
        let lock_free_at_drop = Arc::new(AtomicBool::new(false));
        let port = Arc::new(LastReferenceInTheAsking {
            registry: Arc::clone(&registry),
            itself: CrossThreadMutex::new(None),
            lock_free_at_drop: Arc::clone(&lock_free_at_drop),
        });
        let as_port: Arc<dyn AgentPort> = Arc::<LastReferenceInTheAsking>::clone(&port);
        *port.itself.lock() = Some(Arc::clone(&as_port));
        let id = WindowId::nth(7).expect("non-zero");
        let window = flui_view::__runtime::agent_window(
            id,
            Arc::downgrade(&as_port),
            Arc::new(()),
            Trail::new(),
        );
        drop(as_port);
        drop(port);
        assert_eq!(registry.list(), Windows::starting());
        drop(registry.insert(window));

        assert_eq!(
            registry.list(),
            Windows::new(Vec::new()),
            "the closed window moves out, and the app is past its start"
        );
        assert!(
            matches!(registry.lookup(id), Lookup::Closed),
            "a request naming it answers gone"
        );
        assert!(
            lock_free_at_drop.load(Ordering::SeqCst),
            "the port's last reference dropped while the registry was locked"
        );
    }

    /// A port that answers its window's asking by handing over a new window under the same id
    /// (the host handing the window over again), then reports the old one closed.
    struct HandedOverAgain {
        registry: Arc<Registry>,
        replacement: CrossThreadMutex<Option<AgentWindow>>,
        open: bool,
    }

    impl AgentPort for HandedOverAgain {
        fn is_open(&self) -> bool {
            let replacement = self.replacement.lock().take();
            if let Some(window) = replacement {
                drop(self.registry.insert(window));
            }
            self.open
        }

        fn open_lease(&self, _: ClientRole, _: Reply<WindowLease>) -> Result<(), ErrorObject> {
            unreachable!("the registry opens no lease")
        }

        fn call(&self, _: LeaseId, _: WindowCall) -> Result<(), ErrorObject> {
            unreachable!("the registry makes no call")
        }
    }

    #[test]
    fn a_window_handed_over_again_while_listed_stays_open() {
        let registry = Arc::new(Registry::default());
        let id = WindowId::nth(9).expect("non-zero");
        let open_port: Arc<dyn AgentPort> = Arc::new(HandedOverAgain {
            registry: Arc::clone(&registry),
            replacement: CrossThreadMutex::new(None),
            open: true,
        });
        let replacement = flui_view::__runtime::agent_window(
            id,
            Arc::downgrade(&open_port),
            Arc::new(()),
            Trail::new(),
        );
        let closing_port: Arc<dyn AgentPort> = Arc::new(HandedOverAgain {
            registry: Arc::clone(&registry),
            replacement: CrossThreadMutex::new(Some(replacement)),
            open: false,
        });
        let first = flui_view::__runtime::agent_window(
            id,
            Arc::downgrade(&closing_port),
            Arc::new(()),
            Trail::new(),
        );
        drop(registry.insert(first));

        assert_eq!(
            registry.list(),
            Windows::new(vec![id]),
            "the window handed over again is listed"
        );
        assert!(
            matches!(registry.lookup(id), Lookup::Open(_)),
            "the window handed over again is open"
        );
    }
}
