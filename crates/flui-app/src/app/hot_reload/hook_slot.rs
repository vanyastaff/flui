//! Where an event loop keeps a development hook it built, and how it calls it (ADR-0311 §5).

use std::cell::RefCell;

use flui_foundation::panic::catch;

use super::{HookCallOutcome, contain, disable};

/// A hook an event loop built on its owner thread. Empty while a call has the hook lent out, and
/// for good once a call panicked or the slot was [destroyed](Self::destroy).
///
/// The hook is user code: a call runs with it out of the slot and nothing borrowed, so a hook
/// that re-enters the host finds the slot empty. Dropping the slot, as the loop ends, destroys
/// the hook contained, since its `Drop` may panic too.
pub(super) struct HookSlot<H: ?Sized>(RefCell<Option<Box<H>>>);

impl<H: ?Sized> HookSlot<H> {
    /// A slot holding what `make` gives, if anything. A `make` that panics is logged, and the slot stays
    /// empty: the loop runs without the hook.
    pub(super) fn build(make: impl FnOnce() -> Option<Box<H>>) -> Self {
        let hook = catch(make).unwrap_or_else(|payload| {
            drop(payload);
            contain(|| {
                tracing::error!(
                    hook = core::any::type_name::<H>(),
                    "the factory of a development hook panicked; this loop runs without the hook"
                );
            });
            None
        });
        Self(RefCell::new(hook))
    }

    /// Run `call` on the hook, with the hook out of the slot. A call that panics retires the
    /// hook; `what` names it in the log.
    pub(super) fn lend<R>(
        &self,
        what: &'static str,
        call: impl FnOnce(&mut H) -> R,
    ) -> HookCallOutcome<R> {
        let Some(mut hook) = self.0.borrow_mut().take() else {
            return HookCallOutcome::Absent;
        };
        if let Ok(value) = catch(|| call(hook.as_mut())) {
            self.0.replace(Some(hook));
            HookCallOutcome::Returned(value)
        } else {
            disable(what, hook);
            HookCallOutcome::Panicked
        }
    }

    /// Destroy the hook, contained. One lent to a call returns to the slot after it, so an owner
    /// that ends inside a call destroys it again when the call returns (`LoopHook::lend`).
    pub(super) fn destroy(&self) {
        let hook = self.0.borrow_mut().take();
        contain(|| drop(hook));
    }
}

impl<H: ?Sized> Drop for HookSlot<H> {
    fn drop(&mut self) {
        self.destroy();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hook that re-enters the host finds the slot empty, and is back in it once its call
    /// returned.
    #[test]
    fn a_call_inside_a_hooks_own_call_finds_no_hook() {
        let slot: HookSlot<u32> = HookSlot::build(|| Some(Box::new(1)));
        let outer = slot.lend("outer", |hook| {
            *hook += 1;
            matches!(
                slot.lend("inner", |hook| *hook += 10),
                HookCallOutcome::Absent
            )
        });
        assert!(matches!(outer, HookCallOutcome::Returned(true)));
        assert!(matches!(
            slot.lend("after", |hook| *hook),
            HookCallOutcome::Returned(2)
        ));
    }
}
