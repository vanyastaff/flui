//! Gestures a recognizer has completed whose contests are still undecided.

use std::cell::RefCell;

use super::callback_containment::withdraw_cancelled;
use crate::{
    containment::{FirstPanic, caught, keep_first},
    gesture::{
        arena::{GestureArena, GestureArenaEntry},
        observer::GestureContest,
    },
};

/// How the contests of a claim that will not be delivered are left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClaimEnd {
    /// Another member won one of them.
    Lost,
    /// The recognizer was cancelled.
    Cancelled,
}

/// A completed gesture and the contests it has to win before it is announced.
pub(crate) struct Claim<T> {
    contests: Vec<(GestureArenaEntry, bool)>,
    gesture: T,
    /// The recognizer is still asking its contests: a win met now is announced by
    /// [`Claims::asked`], after every contest was asked.
    asking: bool,
}

impl<T> Claim<T> {
    /// Whether the claim waits for `contest`.
    pub(crate) fn holds(&self, contest: GestureContest) -> bool {
        self.contests
            .iter()
            .any(|(entry, _)| entry.contest() == contest)
    }

    fn is_won(&self) -> bool {
        self.contests.iter().all(|(_, won)| *won)
    }

    /// Leave every contest of the claim, and return the gesture that will not be announced.
    pub(crate) fn leave(self, end: ClaimEnd, arena: &GestureArena, first: &mut FirstPanic) -> T {
        for (entry, _) in &self.contests {
            keep_first(
                first,
                caught(|| match end {
                    ClaimEnd::Lost => entry.reject_without_self(),
                    ClaimEnd::Cancelled => withdraw_cancelled(entry, arena),
                }),
                "completed gesture withdrawal",
            );
        }
        self.gesture
    }
}

/// The completed gestures of one recognizer that wait for their contests.
///
/// Asking for a contest does not win it: a `RequireFailure` fallback waits for its preferred branch
/// to fail, which may take longer than the contact is down. The gesture is kept here and handed
/// back once every contest it needs was won. Dropping the claims leaves their contests silently.
pub(crate) struct Claims<T>(RefCell<Vec<Claim<T>>>);

impl<T> Default for Claims<T> {
    fn default() -> Self {
        Self(RefCell::default())
    }
}

impl<T> Claims<T> {
    /// Keep `gesture` while its recognizer asks `contests`, each with whether it is won already.
    pub(crate) fn ask(&self, contests: Vec<(GestureArenaEntry, bool)>, gesture: T) {
        self.0.borrow_mut().push(Claim {
            contests,
            gesture,
            asking: true,
        });
    }

    /// The recognizer asked every contest of the claim that holds `contest`. Returns the gesture
    /// if all of them are won; otherwise a later [`Self::won`] returns it.
    pub(crate) fn asked(&self, contest: GestureContest) -> Option<T> {
        self.settle(contest, |claim| claim.asking = false)
    }

    /// `contest` was won. Returns the gesture if that was the last one it waited for.
    pub(crate) fn won(&self, contest: GestureContest) -> Option<T> {
        self.settle(contest, |claim| {
            for (entry, won) in &mut claim.contests {
                *won |= entry.contest() == contest;
            }
        })
    }

    fn settle(&self, contest: GestureContest, change: impl FnOnce(&mut Claim<T>)) -> Option<T> {
        let mut claims = self.0.borrow_mut();
        let index = claims.iter().position(|claim| claim.holds(contest))?;
        change(&mut claims[index]);
        if claims[index].asking || !claims[index].is_won() {
            return None;
        }
        let claim = claims.remove(index);
        drop(claims);
        Some(claim.gesture)
    }

    /// Take the claim that holds `contest`, which it lost.
    pub(crate) fn lost(&self, contest: GestureContest) -> Option<Claim<T>> {
        let mut claims = self.0.borrow_mut();
        let index = claims.iter().position(|claim| claim.holds(contest))?;
        Some(claims.remove(index))
    }

    /// Take every claim.
    pub(crate) fn take(&self) -> Vec<Claim<T>> {
        std::mem::take(&mut *self.0.borrow_mut())
    }
}

impl<T> Drop for Claims<T> {
    fn drop(&mut self) {
        for (entry, _) in self.0.get_mut().iter().flat_map(|claim| &claim.contests) {
            entry.withdraw_deferred();
        }
    }
}
