//! The owner-thread state of a COM object the host implements.
//!
//! COM hands an object's interface to whoever asks for it, and the last
//! `Release` may come from any thread, so an object is `Send + Sync` whatever
//! its apartment: withholding `IAgileObject` makes COM marshal a call from
//! another apartment, but nothing stops a client of the multithreaded
//! apartment from calling or releasing on its own thread. A [`ComState`] is
//! what such an object holds of the owner thread's `Rc`, `Cell` and `RefCell`
//! state: a key any thread may carry, whose value stays in the owner thread's
//! table ([`OwnerSlot`]). A method reaches the state on the owner thread and
//! answers `RPC_E_WRONG_THREAD` anywhere else, and an object released on
//! another thread leaves its state for the owner thread to drop.
//!
//! This is the one place `OwnerSlot` is for: a host's own structures are
//! `!Send` and hold their state directly (ADR-0327 §5).

use std::rc::Rc;

use windows::Win32::Foundation::RPC_E_WRONG_THREAD;

use crate::owner::slot::OwnerSlot;

/// State of type `T` that a COM object's methods reach on the thread that
/// made the object, and on no other.
pub(crate) struct ComState<T: 'static>(OwnerSlot<Rc<T>>);

impl<T: 'static> ComState<T> {
    /// `state`, held for the calling thread.
    pub(crate) fn new(state: Rc<T>) -> Self {
        let slot = OwnerSlot::new();
        if slot.replace(state).is_err() {
            tracing::error!("a COM object holds no state: owner slots are exhausted");
        }
        Self(slot)
    }

    /// The state, on the thread that made the object.
    ///
    /// # Errors
    ///
    /// `RPC_E_WRONG_THREAD` on any other thread, and on the owner thread once
    /// the process ran out of slot keys.
    pub(crate) fn get(&self) -> windows_core::Result<Rc<T>> {
        self.0.cloned().ok_or_else(|| RPC_E_WRONG_THREAD.into())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use windows::Win32::Foundation::RPC_E_WRONG_THREAD;

    use super::ComState;

    /// Owner-thread state that says when it was dropped.
    struct Watched {
        calls: Cell<u32>,
        dropped: Arc<AtomicBool>,
    }

    impl Drop for Watched {
        fn drop(&mut self) {
            self.dropped.store(true, Ordering::SeqCst);
        }
    }

    static_assertions::assert_impl_all!(ComState<Watched>: Send, Sync);
    static_assertions::assert_not_impl_any!(Watched: Sync);

    #[test]
    fn a_com_objects_state_answers_its_own_thread_and_refuses_another() {
        let dropped = Arc::new(AtomicBool::new(false));
        let state = ComState::new(Rc::new(Watched {
            calls: Cell::new(0),
            dropped: Arc::clone(&dropped),
        }));
        let own = state.get().expect("the owner thread reaches its state");
        own.calls.set(own.calls.get() + 1);
        drop(own);

        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let refused = state
                        .get()
                        .map(|_| ())
                        .expect_err("another thread is refused");
                    assert_eq!(refused.code(), RPC_E_WRONG_THREAD);
                })
                .join()
                .expect("the foreign thread ran");
        });
        assert_eq!(
            state.get().expect("still the owner's").calls.get(),
            1,
            "the refused call changed nothing"
        );
        assert!(!dropped.load(Ordering::SeqCst));
    }

    #[test]
    fn state_released_on_another_thread_is_dropped_by_its_owner() {
        let dropped = Arc::new(AtomicBool::new(false));
        let state = ComState::new(Rc::new(Watched {
            calls: Cell::new(0),
            dropped: Arc::clone(&dropped),
        }));
        std::thread::spawn(move || drop(state))
            .join()
            .expect("the foreign thread ran");
        assert!(
            !dropped.load(Ordering::SeqCst),
            "the foreign thread dropped a key, not the state"
        );
        // The owner thread's next use of its table drops what was left there.
        drop(ComState::new(Rc::new(())));
        assert!(dropped.load(Ordering::SeqCst));
    }
}
