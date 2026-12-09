//! Owner-thread-only storage for a COM object's state (`ADR-0419`).
//!
//! An [`OwnerSlot`] lives in a `Send + Sync` COM object, while the value it
//! holds lives in its owner thread's own table and is created, reached and
//! dropped on that thread only. A store from any other thread is refused and
//! the value handed back, so it is dropped where it was made; a read from
//! another thread sees nothing.
//!
//! A slot dropped on its owner drops its value there, under containment and
//! during an unwind too (`ADR-0281`). A slot dropped elsewhere cannot: it
//! leaves its key with the owner's table, which drops the value at its next
//! use on the owner thread. The table leaks rather than drops what it still
//! holds when the thread exits.

use flui_foundation::sync::CrossThreadMutex;
use rustc_hash::FxHashMap;
use std::any::Any;
use std::cell::RefCell;
use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread::{self, ThreadId};

thread_local! {
    /// The values of every live slot this thread owns, by slot key.
    static OWNER_VALUES: RefCell<OwnerValues> = RefCell::new(OwnerValues::default());
}

/// The table behind [`OWNER_VALUES`].
///
/// A value still in it when its thread exits is leaked, not dropped: its
/// destructor is host code that may reach thread-locals already destroyed, and
/// a panic there aborts the process. A slot dropped on its owner takes its
/// value out first, so only what a slot dropped on another thread, or never
/// dropped, left behind is leaked.
#[derive(Default)]
struct OwnerValues {
    values: FxHashMap<u64, Box<dyn Any>>,
    /// The keys of slots dropped on other threads, whose values this thread
    /// drops at its next use of the table ([`bury_orphans`]).
    orphans: Orphans,
}

/// Keys left by slots dropped off their owner thread.
type Orphans = std::sync::Arc<CrossThreadMutex<Vec<u64>>>;

impl std::ops::Deref for OwnerValues {
    type Target = FxHashMap<u64, Box<dyn Any>>;

    fn deref(&self) -> &Self::Target {
        &self.values
    }
}

impl std::ops::DerefMut for OwnerValues {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.values
    }
}

impl Drop for OwnerValues {
    fn drop(&mut self) {
        for (_, value) in self.values.drain() {
            #[expect(
                clippy::mem_forget,
                reason = "at thread exit a destructor may reach thread-locals already destroyed"
            )]
            std::mem::forget(value);
        }
    }
}

/// Drop, on the owner thread, the values whose slots were dropped on other
/// threads: outside the table's borrow, each in its own containment, since a
/// value's destructor is host code that may use slots again.
fn bury_orphans() {
    let orphaned: Vec<Box<dyn Any>> = OWNER_VALUES
        .try_with(|table| {
            let mut table = table.borrow_mut();
            let keys = std::mem::take(&mut *table.orphans.lock());
            keys.iter()
                .filter_map(|key| table.values.remove(key))
                .collect()
        })
        .unwrap_or_default();
    for value in orphaned {
        super::panic_boundary::contain_owner_callback(|| drop(value));
    }
}

/// Where a slot made on this thread leaves its key when it is dropped on
/// another one; `None` once the thread's table is gone.
fn orphans_of_this_thread() -> Option<Orphans> {
    OWNER_VALUES
        .try_with(|table| std::sync::Arc::clone(&table.borrow().orphans))
        .ok()
}

/// The last slot key issued; `u64::MAX` once exhausted.
static LAST_SLOT_KEY: AtomicU64 = AtomicU64::new(0);

/// Issue a slot key that was never issued before, or `None` once exhausted.
fn next_key(last: &AtomicU64) -> Option<u64> {
    last.try_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
        last.checked_add(1)
    })
    .ok()
    .map(|previous| previous + 1)
}

/// A value of type `T` held for the thread that made the slot.
pub(crate) struct OwnerSlot<T: 'static> {
    owner: ThreadId,
    /// `None` once the process issued every key: the slot refuses every store.
    key: Option<u64>,
    /// Where the slot leaves its key when it is dropped on another thread.
    orphans: Option<Orphans>,
    _value: PhantomData<fn() -> T>,
}

impl<T: 'static> OwnerSlot<T> {
    /// An empty slot owned by the calling thread.
    pub(crate) fn new() -> Self {
        bury_orphans();
        Self {
            owner: thread::current().id(),
            key: next_key(&LAST_SLOT_KEY),
            orphans: orphans_of_this_thread(),
            _value: PhantomData,
        }
    }

    /// Whether the caller is on the thread that made the slot.
    pub(crate) fn is_owner_thread(&self) -> bool {
        thread::current().id() == self.owner
    }

    /// The key, when the caller is on the owner thread, which first drops
    /// what slots dropped elsewhere left in its table.
    fn owned_key(&self) -> Option<u64> {
        let key = (thread::current().id() == self.owner)
            .then_some(self.key)
            .flatten()?;
        bury_orphans();
        Some(key)
    }

    /// Store `value`, returning what it replaced; the caller drops that
    /// outside any borrow.
    ///
    /// # Errors
    ///
    /// Hands `value` back from any thread but the owner, or once keys ran out.
    pub(crate) fn replace(&self, value: T) -> Result<Option<T>, T> {
        let Some(key) = self.owned_key() else {
            return Err(value);
        };
        let mut value = Some(value);
        let replaced = OWNER_VALUES
            .try_with(|values| {
                let value = value.take().expect("BUG: the value is stored once");
                values.borrow_mut().insert(key, Box::new(value))
            })
            .ok();
        match value {
            Some(value) => Err(value),
            None => Ok(replaced.flatten().map(downcast)),
        }
    }

    /// Take the value out; `None` when empty or off the owner thread.
    pub(crate) fn take(&self) -> Option<T> {
        let key = self.owned_key()?;
        OWNER_VALUES
            .try_with(|values| values.borrow_mut().remove(&key))
            .ok()
            .flatten()
            .map(downcast)
    }

    /// A clone of the value, left in place; `None` when empty or off the
    /// owner thread.
    pub(crate) fn cloned(&self) -> Option<T>
    where
        T: Clone,
    {
        let key = self.owned_key()?;
        OWNER_VALUES
            .try_with(|values| {
                values
                    .borrow()
                    .get(&key)
                    .map(|value| downcast_ref::<T>(value.as_ref()).clone())
            })
            .ok()
            .flatten()
    }

    /// Whether a value is stored; `None` off the owner thread, which cannot
    /// tell.
    #[cfg(test)]
    pub(crate) fn is_occupied(&self) -> Option<bool> {
        let key = self.owned_key()?;
        OWNER_VALUES
            .try_with(|values| values.borrow().contains_key(&key))
            .ok()
    }
}

impl<T: 'static> Drop for OwnerSlot<T> {
    fn drop(&mut self) {
        if !self.is_owner_thread() {
            // The value lives in the owner's table: the owner drops it at its
            // next use of the table.
            if let (Some(key), Some(orphans)) = (self.key, &self.orphans) {
                orphans.lock().push(key);
            }
            return;
        }
        let value = self.take();
        // Its destructor is user code: contained, during an unwind too
        // (ADR-0281).
        super::panic_boundary::contain_owner_callback(|| drop(value));
    }
}

fn downcast_ref<T: 'static>(value: &dyn Any) -> &T {
    value
        .downcast_ref::<T>()
        .expect("BUG: a slot key names values of one type")
}

fn downcast<T: 'static>(value: Box<dyn Any>) -> T {
    *value
        .downcast::<T>()
        .expect("BUG: a slot key names values of one type")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[test]
    fn exhausted_keys_refuse_permanently() {
        let last = AtomicU64::new(u64::MAX - 1);
        assert_eq!(next_key(&last), Some(u64::MAX));
        assert_eq!(next_key(&last), None);
        assert_eq!(next_key(&last), None);
    }

    #[test]
    fn only_the_owner_stores_and_reaches_the_value() {
        let slot = std::sync::Arc::new(OwnerSlot::<Rc<u8>>::new());
        assert!(slot.replace(Rc::new(1)).expect("owner stores").is_none());
        assert_eq!(slot.cloned().as_deref(), Some(&1));
        let foreign = std::sync::Arc::clone(&slot);
        std::thread::spawn(move || {
            assert_eq!(foreign.cloned(), None);
            assert_eq!(foreign.take(), None, "another thread reaches nothing");
            assert_eq!(foreign.is_occupied(), None);
        })
        .join()
        .expect("foreign thread");
        assert_eq!(slot.take().as_deref(), Some(&1));
        assert_eq!(slot.is_occupied(), Some(false));
    }

    /// A value that counts the times it was dropped.
    struct Counted(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    impl Drop for Counted {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn a_value_whose_slot_dropped_elsewhere_is_dropped_at_the_owners_next_use() {
        let drops = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let slot = OwnerSlot::<Rc<Counted>>::new();
        assert!(
            slot.replace(Rc::new(Counted(std::sync::Arc::clone(&drops))))
                .is_ok_and(|replaced| replaced.is_none())
        );
        std::thread::spawn(move || drop(slot))
            .join()
            .expect("foreign thread");
        assert_eq!(
            drops.load(Ordering::SeqCst),
            0,
            "another thread cannot drop the owner's value"
        );
        // The owner's next use of its table.
        let next = OwnerSlot::<u8>::new();
        assert_eq!(
            drops.load(Ordering::SeqCst),
            1,
            "the owner drops what a slot dropped elsewhere left behind"
        );
        drop(next);
    }
}
