//! What an object the application holds has in common with another whose work an engine of the
//! system does: a page, a video. The engine's own object in it, and the turn at which what an
//! engine reports is told.

use std::cell::Cell;
use std::rc::{Rc, Weak};

use flui_foundation::panic::{catch, discard_payload, drop_contained};

use crate::capability::CompletionSource;

/// What an engine made for one object of the application's.
pub(crate) struct EngineObject<T: ?Sized> {
    /// `None` once it ends, which is code of the engine's: what it panics with is contained,
    /// whoever held it last.
    made: Option<Box<T>>,
    /// Which engine of the object's it is of.
    serial: u64,
}

impl<T: ?Sized> EngineObject<T> {
    pub(crate) fn new(made: Box<T>, serial: u64) -> Rc<Self> {
        Rc::new(Self {
            made: Some(made),
            serial,
        })
    }

    pub(crate) const fn serial(&self) -> u64 {
        self.serial
    }

    /// Runs a call of the engine's; `None` where it panicked, which is contained.
    pub(crate) fn call<R>(&self, call: impl FnOnce(&T) -> R) -> Option<R> {
        let made = self.made.as_deref()?;
        catch(|| call(made))
            .map_err(|panic| discard_payload(panic.into_payload()))
            .ok()
    }
}

impl<T: ?Sized> Drop for EngineObject<T> {
    fn drop(&mut self) {
        drop_contained(self.made.take());
    }
}

/// The turn of the owner an object is owed, once however often it is asked for.
#[derive(Debug, Default)]
pub(crate) struct OwedTurn(Cell<bool>);

impl OwedTurn {
    /// Has the owner of `completions` run `turn` at its next turn, if `core` is still there.
    pub(crate) fn owe<C: 'static>(
        &self,
        completions: &CompletionSource,
        core: &Rc<C>,
        turn: fn(&Rc<C>),
    ) {
        if self.0.replace(true) {
            return;
        }
        let (at_the_turn, owed) = completions.pending::<()>();
        let core = Rc::downgrade(core);
        at_the_turn.on_complete(move |outcome| {
            if let (Ok(()), Some(core)) = (outcome, Weak::upgrade(&core)) {
                turn(&core);
            }
        });
        // An owner that has retired runs nothing more, and nobody is there to be told.
        let _ = owed.resolve(());
    }

    /// The turn began, and what is owed from now on is the next one's.
    pub(crate) fn begin_turn(&self) {
        self.0.set(false);
    }
}
