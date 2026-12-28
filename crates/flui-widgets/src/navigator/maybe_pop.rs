//! Asking a page to leave: what a system Back, a back button and
//! `PageHandle::maybe_pop_with` do, and what the one who asks learns
//! (ADR-0443 §6).

use flui_foundation::panic::{CaughtPanic, FirstPanic};

use super::awaited_result::{AwaitedResult, LeavingResult};
use super::modal_route::ModalHandle;
use super::navigator::{NavigatorHandle, complete};
use super::page_stack::OfEntry;
use super::pop_scope::PopOutcome;
use super::result::ResultType;
use super::route::{AnyResult, RouteId};

/// What [`PageHandle::maybe_pop_with`](super::PageHandle::maybe_pop_with) did.
/// Every answer but [`Popped`](Self::Popped) hands the value back.
#[must_use = "a page that did not leave with the value hands it back"]
#[non_exhaustive]
#[derive(Debug)]
pub enum MaybePopped<T> {
    /// The page left, and the value went to whoever awaits its result.
    Popped,
    /// A scope refused, and the page is still there.
    Refused(RefusedPop<T>),
    /// A scope refused, and a callback that heard the refusal took the page
    /// off itself. This value was not delivered: the page's result completed
    /// with what the callback popped with, if anything.
    PoppedByScope(RefusedPop<T>),
    /// None of the page's scopes was asked, and nothing left with the value:
    ///
    /// - the page is covered, or it is a Router's last page and no scope of it
    ///   refuses;
    /// - the Router's guard is deciding an edit;
    /// - an entry of the page's own history, such as an open drawer, went in
    ///   its place;
    /// - the page moved as it was asked: its route's `result_type` navigated,
    ///   or the Router had taken it off its stack already. A handle of a page
    ///   that left answers [`PageError::Gone`] from then on.
    ///
    /// [`PageError::Gone`]: super::PageError::Gone
    NotAsked(T),
    /// The page's scopes are hearing of a pop already, and one of their
    /// callbacks asks again; nothing was asked of them.
    Busy(T),
}

/// The value of a refused pop, with the first panic of the callbacks that heard
/// the refusal.
#[must_use = "a refused pop hands back its value and the first panic of its scopes"]
pub struct RefusedPop<T> {
    value: T,
    panic: Option<CaughtPanic>,
}

impl<T> RefusedPop<T> {
    /// The value, and the panic for the caller to raise once it has stored the
    /// value.
    #[must_use = "a refused pop hands back its value and the first panic of its scopes"]
    pub fn into_parts(self) -> (T, Option<CaughtPanic>) {
        (self.value, self.panic)
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for RefusedPop<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefusedPop")
            .field("value", &self.value)
            .field("panicked", &self.panic.is_some())
            .finish()
    }
}

/// A pop asked of the page on top, with the value it would leave with.
#[derive(Default)]
pub(crate) struct PopRequest {
    /// Taken by the page that leaves; lent to the scopes that refuse.
    pub(crate) value: Option<AnyResult>,
    /// The first panic of the callbacks that heard a refusal.
    pub(crate) failure: FirstPanic,
}

/// What a page answered to a [`PopRequest`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PopAnswer {
    /// The page left.
    Popped,
    /// A scope refused; `left` when a callback took the page off meanwhile.
    Refused { left: bool },
    /// The request was dealt with and no page left: an entry of the page's own
    /// history did.
    Stayed,
    /// Nobody here dealt with it: an enclosing navigator, or the system, may.
    Unhandled,
    /// The page's scopes are hearing of a pop.
    Busy,
}

impl PopAnswer {
    /// The answer of `maybe_pop`.
    pub(crate) fn is_handled(self) -> bool {
        !matches!(self, Self::Unhandled | Self::Busy)
    }
}

impl PopRequest {
    pub(crate) fn with<T: 'static>(value: T) -> Self {
        Self {
            value: Some(AnyResult::new(value)),
            failure: FirstPanic::new(),
        }
    }

    /// Ask with no value, and resume what a callback raised.
    pub(crate) fn ask(asked: impl FnOnce(&mut Self) -> PopAnswer) -> PopAnswer {
        let mut request = Self::default();
        let answer = asked(&mut request);
        request.failure.resume();
        answer
    }

    /// What the caller learns: `answer`, with the value nobody took.
    pub(super) fn into_answer<T: 'static>(self, answer: PopAnswer) -> MaybePopped<T> {
        if answer == PopAnswer::Popped {
            self.failure.resume();
            return MaybePopped::Popped;
        }
        let value = self
            .value
            .and_then(|value| value.downcast::<T>().ok())
            .expect("BUG: a page that did not leave took no value");
        let panic = self.failure.into_caught();
        match answer {
            PopAnswer::Refused { left: false } => MaybePopped::Refused(RefusedPop { value, panic }),
            PopAnswer::Refused { left: true } => {
                MaybePopped::PoppedByScope(RefusedPop { value, panic })
            }
            PopAnswer::Busy => MaybePopped::Busy(value),
            PopAnswer::Popped | PopAnswer::Stayed | PopAnswer::Unhandled => {
                MaybePopped::NotAsked(value)
            }
        }
    }
}

/// Tell `outcome` to the scopes of `pages`, in order, with the value lent.
/// Each runs though an earlier one panicked: `failure` holds the first panic.
/// A pop one of them made of a page here is told once all have returned.
pub(super) fn tell(
    pages: &[ModalHandle],
    outcome: PopOutcome,
    value: Option<&AnyResult>,
    failure: &mut FirstPanic,
) {
    {
        let _hearing: Vec<_> = pages.iter().map(|page| page.scopes().hear()).collect();
        for page in pages {
            page.scopes()
                .notify_pop_invoked(outcome, value.map(AnyResult::as_any), failure);
        }
    }
    for page in pages {
        while let Some(owed) = page.scopes().take_owed() {
            owed(failure);
        }
    }
}

/// Tell the scopes of `pages` that they left with `left`'s value. Hands it back
/// for the navigator to complete once it has settled; `None` when a scope of
/// one of them popped it from its own callback: then they hear it, and the
/// result completes, after that callback's delivery ends.
pub(super) fn tell_left(
    pages: Vec<ModalHandle>,
    left: LeavingResult,
    operation: &'static str,
    failure: &mut FirstPanic,
) -> Option<LeavingResult> {
    let Some(busy) = pages.iter().find(|page| page.scopes().is_hearing()) else {
        tell(&pages, PopOutcome::Popped, left.value.as_ref(), failure);
        failure.retire(pages);
        return Some(left);
    };
    let busy = busy.clone();
    busy.scopes().owe(Box::new(move |failure| {
        if let Some(left) = tell_left(pages, left, operation, failure) {
            complete(operation, left, failure);
        }
    }));
    None
}

/// Tell the scopes of `pages`, innermost first, that the entry of a Router they
/// showed left with `value`, and complete `awaited`, its result. For an entry no
/// navigator popped, inside the shell `route`: its pages are mounted until the
/// next build.
pub(crate) fn tell_entry_left(
    route: RouteId,
    pages: &[(NavigatorHandle, RouteId)],
    awaited: Option<Box<dyn AwaitedResult>>,
    value: Option<AnyResult>,
    failure: &mut FirstPanic,
) {
    let left = LeavingResult {
        route,
        expected: ResultType::of::<OfEntry>(),
        awaited,
        value,
    };
    let pages = pages
        .iter()
        .filter_map(|(navigator, page)| navigator.route_modal(*page))
        .collect();
    if let Some(left) = tell_left(pages, left, "pop", failure) {
        complete("pop", left, failure);
    }
}
