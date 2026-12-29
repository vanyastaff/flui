//! The presses UIKit lifted for a drag of the application, from the answer to its session to the
//! session's end, as plain state.

use std::rc::Rc;

use flui_platform::transfer::drag::OsDragBeginHook;

use super::session::OwnDrag;

/// A drag UIKit was given the items of. What it captures is the application's too, so it is dropped with no
/// borrow held.
pub(super) struct Lift<S> {
    session: S,
    pub(super) drag: Rc<OwnDrag>,
    on_begin: Option<OsDragBeginHook>,
    /// The item went with the finger: only the session's end ends the drag from then on.
    begun: bool,
}

/// The lifts of one window, by the session `S` each is of. An iPad carries several drags at once. A
/// method hands out what is to be told, which is the application's code, for its caller to tell with
/// no borrow of this held.
pub(super) struct Lifts<S>(Vec<Lift<S>>);

impl<S> Default for Lifts<S> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<S: PartialEq> Lifts<S> {
    /// `session` lifts the item of `drag`. Returned are the lifts it takes the place of,
    /// whose drags are to be [abandoned](OwnDrag::abandon): UIKit lifts one item at a time, and says nothing of a
    /// lift it dropped without an animation.
    #[must_use]
    pub(super) fn lifted(
        &mut self,
        session: S,
        drag: Rc<OwnDrag>,
        on_begin: Option<OsDragBeginHook>,
    ) -> Vec<Lift<S>> {
        let replaced = self.take(|lift| !lift.begun || lift.session == session);
        self.0.push(Lift {
            session,
            drag,
            on_begin,
            begun: false,
        });
        replaced
    }

    /// UIKit carries the item of `session` away: who hears of it.
    #[must_use]
    pub(super) fn begins(&mut self, session: &S) -> Option<OsDragBeginHook> {
        let lift = self.0.iter_mut().find(|lift| lift.session == *session)?;
        lift.begun = true;
        lift.on_begin.take()
    }

    /// The lifted item of `session` came back to its place: the drag to be abandoned, unless it
    /// began, which its end concludes.
    #[must_use]
    pub(super) fn returned(&mut self, session: &S) -> Option<Lift<S>> {
        self.take(|lift| !lift.begun && lift.session == *session)
            .pop()
    }

    /// `session` ended: its drag, to be told of the end.
    #[must_use]
    pub(super) fn ended(&mut self, session: &S) -> Option<Lift<S>> {
        self.take(|lift| lift.session == *session).pop()
    }

    /// The window goes: every drag left, to be abandoned.
    #[must_use]
    pub(super) fn retire(&mut self) -> Vec<Lift<S>> {
        self.take(|_| true)
    }

    fn take(&mut self, which: impl Fn(&Lift<S>) -> bool) -> Vec<Lift<S>> {
        self.0.extract_if(.., |lift| which(lift)).collect()
    }
}

#[cfg(test)]
mod tests;
