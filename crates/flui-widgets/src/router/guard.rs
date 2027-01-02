//! The guard of a [`Router`](super::Router): one function that decides each
//! entry an edit adds, before the edit moves the stack (ADR-0443 §5).

use std::borrow::Borrow;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_view::navigation::RoutePath;

use super::handle::RouterError;
use super::opening::{OpeningRoute, unrestored};
use super::parked::{of_one_branch, opening_of_one_branch};
use super::routable::Routable;
use super::router::{RouterRetiredValues, RouterShared, stack_of};
use super::run::RunKey;
use crate::navigator::lifecycle::RetiredValues;

/// What asks for the entry a guard decides.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NavigationCause {
    /// A push, through a handle or asked of the presentation.
    Push,
    /// A replacement of the top entry, through a handle or asked of the
    /// presentation.
    Replace,
    /// [`RouterHandle::go`](super::RouterHandle::go).
    Go,
    /// A URL the platform opened, the one that launched the application
    /// included, or a location asked of the presentation.
    Link,
    /// The stack the Router opens with, and those of the branches it does not
    /// show, given by
    /// [`Router::restore`](super::Router::restore) or
    /// [`Router::from_location`](super::Router::from_location).
    Restore,
    /// The Router's floor, opened with nothing else to open or in place of
    /// what the guard did not admit.
    Floor,
    /// An entry already on the stack, or one it redirects to:
    /// [`RouterHandle::recheck`](super::RouterHandle::recheck).
    Recheck,
}

/// One entry a guard decides, and where it comes from.
pub struct Navigation<'a, R> {
    from: Option<&'a R>,
    to: &'a R,
    cause: NavigationCause,
}

impl<'a, R> Navigation<'a, R> {
    /// The top entry before the edit; `None` when the Router opens, on its floor
    /// after a [`recheck`](super::RouterHandle::recheck) too, and when its stack
    /// is empty. Where a recheck redirects, the top of what stayed.
    #[must_use]
    pub fn from(&self) -> Option<&'a R> {
        self.from
    }

    /// The entry to decide.
    #[must_use]
    pub fn to(&self) -> &'a R {
        self.to
    }

    /// What asks for it. A redirect keeps the cause of the edit it restarts.
    #[must_use]
    pub fn cause(&self) -> NavigationCause {
        self.cause
    }
}

impl<R: Routable> fmt::Debug for Navigation<'_, R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let path = |route: &R| route.to_path().as_str().to_owned();
        f.debug_struct("Navigation")
            .field("from", &self.from.map(path))
            .field("to", &path(self.to))
            .field("cause", &self.cause)
            .finish()
    }
}

/// A guard's answer for one entry.
#[non_exhaustive]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Guard<R> {
    /// The entry joins the stack.
    Allow,
    /// The edit starts again at this route, and the guard decides what that
    /// adds: a push pushes it, a replacement puts it on top, and any other
    /// edit opens it with the pages below it that its path derives. The redirect
    /// of an edit a run's handle makes leaves the run: it is an edit of the whole
    /// stack. For the page at `/` under another entry it is as
    /// [`Refuse`](Self::Refuse).
    Redirect(R),
    /// The edit moves nothing. The page at `/` under another entry is left out
    /// instead: see [`Router::guard`](super::Router::guard).
    Refuse,
}

impl<R> Guard<R> {
    /// The answer of a child type's guard as its parent's: a redirect to `c`
    /// becomes one to `wrap(c)`.
    #[must_use]
    pub fn map<S>(self, wrap: impl FnOnce(R) -> S) -> Guard<S> {
        match self {
            Self::Allow => Guard::Allow,
            Self::Redirect(route) => Guard::Redirect(wrap(route)),
            Self::Refuse => Guard::Refuse,
        }
    }
}

/// The function [`Router::guard`](super::Router::guard) takes.
pub(super) type GuardFn<R> = Rc<dyn Fn(&Navigation<'_, R>) -> Guard<R>>;

/// The locations an edit was sent to, its own first; empty until the first
/// redirect.
#[derive(Default)]
pub(super) struct Redirects(Vec<RoutePath>);

impl Redirects {
    /// How many redirects one edit follows.
    const MOST: usize = 5;

    /// Follow a redirect of the edit at `from`, read for the first one alone,
    /// to `to`.
    ///
    /// # Errors
    ///
    /// [`RouterError::RedirectLoop`] when the edit was at `to` before, or after
    /// [`MOST`](Self::MOST) redirects.
    pub(super) fn follow(
        &mut self,
        from: impl FnOnce() -> RoutePath,
        to: RoutePath,
    ) -> Result<(), RouterError> {
        if self.0.is_empty() {
            self.0.push(from());
        }
        let ends = self.0.contains(&to) || self.0.len() > Self::MOST;
        self.0.push(to);
        if ends {
            return Err(RouterError::RedirectLoop {
                chain: std::mem::take(&mut self.0),
            });
        }
        Ok(())
    }
}

/// The first entry among those an edit adds that the guard does not admit.
pub(super) struct RefusedEntry<R> {
    /// Its place among them.
    pub(super) at: usize,
    /// Where the guard sends the edit; `None` when it refuses the entry.
    pub(super) redirect: Option<R>,
}

/// What a push or a replacement puts on the stack once the guard admits it.
pub(super) struct AdmittedEntry<R> {
    pub(super) route: Rc<R>,
    /// What is parked for the branch `route` is the root of, bottom to top: it
    /// comes back in place of `route`.
    pub(super) returning: RouterRetiredValues<Rc<R>>,
    /// The run the edit stays in.
    pub(super) within: Option<RunKey>,
}

/// Whether an edit to `stack` goes on without its bottom entry, which the
/// guard does not admit: the page at `/`, under another. Every location has
/// that page below it, so it says nothing of the ones above, and a sign-in
/// page opens where the root is protected.
pub(super) fn leaves_out_root<R: Routable>(stack: &[impl Borrow<R>]) -> bool {
    // Its query is not part of where it is.
    let is_root = |route: &R| route.to_path().segments().next().is_none();
    matches!(stack, [bottom, _, ..] if is_root(bottom.borrow()))
}

/// Marks a guard as running; it ends by an unwind too.
struct Deciding<'a>(&'a Cell<bool>);

impl<'a> Deciding<'a> {
    fn begin(deciding: &'a Cell<bool>) -> Self {
        deciding.set(true);
        Self(deciding)
    }
}

impl Drop for Deciding<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

impl<R: Routable> RouterShared<R> {
    /// The guard of this moment, if there is one.
    pub(super) fn guard(&self) -> Option<GuardFn<R>> {
        self.guard.borrow().clone()
    }

    /// Ask `guard` about `added`, bottom to top, up to the first it does not
    /// admit. It runs with nothing borrowed, and an edit it makes of this
    /// Router is refused.
    pub(super) fn decide<'a>(
        &self,
        guard: &GuardFn<R>,
        from: Option<&R>,
        added: impl IntoIterator<Item = &'a R>,
        cause: NavigationCause,
    ) -> Option<RefusedEntry<R>> {
        let _deciding = Deciding::begin(&self.deciding);
        for (at, to) in added.into_iter().enumerate() {
            match guard(&Navigation { from, to, cause }) {
                Guard::Allow => {}
                Guard::Redirect(route) => {
                    return Some(RefusedEntry {
                        at,
                        redirect: Some(route),
                    });
                }
                Guard::Refuse => return Some(RefusedEntry { at, redirect: None }),
            }
        }
        None
    }

    /// What a push or a replacement asked `within` a run puts on the stack:
    /// `route`, or what the guard redirects it to. A redirect is the Router's,
    /// so it leaves the run. The root of a branch the stack does not show
    /// brings back what is parked for it, unless a result is `awaited`, which
    /// an entry of its own answers.
    pub(super) fn admit(
        &self,
        mut route: Rc<R>,
        mut within: Option<RunKey>,
        cause: NavigationCause,
        awaited: bool,
    ) -> Result<AdmittedEntry<R>, RouterError> {
        let guard = self.guard();
        let from = self.top_entry().map(|top| top.route);
        let mut redirects = Redirects::default();
        loop {
            let returning = if awaited {
                RouterRetiredValues(Vec::new())
            } else {
                self.returning_at_top(&route, cause == NavigationCause::Replace)
            };
            let added = match &returning.0[..] {
                [] => std::slice::from_ref(&route),
                back => back,
            };
            let decided = guard.as_ref().and_then(|guard| {
                let added = added.iter().map(|to| &**to);
                self.decide(guard, from.as_deref(), added, cause)
            });
            match decided {
                None => {
                    return Ok(AdmittedEntry {
                        route,
                        returning,
                        within,
                    });
                }
                Some(RefusedEntry { at, redirect: None }) => {
                    return Err(RouterError::Refused {
                        to: added[at].to_path(),
                    });
                }
                Some(RefusedEntry {
                    redirect: Some(to), ..
                }) => {
                    redirects.follow(|| route.to_path(), to.to_path())?;
                    route = Rc::new(to);
                    within = None;
                }
            }
        }
    }

    /// What the Router opens with: `opening`, as far as the guard admits it,
    /// else what it admits of the floor, whose stack `floor` makes. Empty when
    /// it does not admit the floor either, which is reported.
    pub(super) fn admit_opening(
        &self,
        opening: Vec<OpeningRoute<R>>,
        cause: NavigationCause,
        floor: impl FnOnce() -> Vec<R>,
    ) -> Vec<OpeningRoute<R>> {
        let opening = opening_of_one_branch(opening);
        let Some(guard) = self.guard() else {
            return opening;
        };
        let mut floor = RetiredValues(if cause == NavigationCause::Floor {
            opening
        } else {
            match self.open_guarded(&guard, opening, cause) {
                Ok(admitted) => return admitted,
                Err(RouterError::RedirectLoop { chain }) => {
                    tracing::warn!(
                        ?cause,
                        ?chain,
                        "a Router's guard redirects the location it opens at in a loop; the \
                         Router opens on its floor"
                    );
                }
                Err(refused) => {
                    tracing::debug!(?cause, %refused, "a Router opens on its floor");
                }
            }
            unrestored(of_one_branch::<R, R>(floor()))
        });
        match self.open_guarded(&guard, std::mem::take(&mut floor.0), NavigationCause::Floor) {
            Ok(admitted) => admitted,
            Err(refused) => {
                tracing::error!(
                    floor = self.floor.to_path().as_str(),
                    %refused,
                    "a Router's guard does not admit its floor: the Router shows a blank page \
                     until a navigation is admitted"
                );
                Vec::new()
            }
        }
    }

    /// `opening` cut below the first entry the guard refuses, or the same of
    /// the stack it redirects to, either [without the root](leaves_out_root)
    /// when that is not admitted.
    ///
    /// # Errors
    ///
    /// [`RouterError::Refused`] when it refuses the bottom entry, and
    /// [`RouterError::RedirectLoop`].
    fn open_guarded(
        &self,
        guard: &GuardFn<R>,
        opening: Vec<OpeningRoute<R>>,
        cause: NavigationCause,
    ) -> Result<Vec<OpeningRoute<R>>, RouterError> {
        let mut stack = RetiredValues(opening);
        let mut redirects = Redirects::default();
        loop {
            let routes = stack.0.iter().map(|opening| &opening.route);
            let Some(refused_entry) = self.decide(guard, None, routes, cause) else {
                return Ok(std::mem::take(&mut stack.0));
            };
            if refused_entry.at == 0 && leaves_out_root::<R>(&stack.0) {
                drop(refused_entry);
                drop(stack.0.remove(0));
                continue;
            }
            match refused_entry {
                RefusedEntry {
                    at: 0,
                    redirect: None,
                } => {
                    return Err(RouterError::Refused {
                        to: stack.0[0].route.to_path(),
                    });
                }
                RefusedEntry { at, redirect: None } => {
                    let refused = RetiredValues(stack.0.split_off(at));
                    drop(refused);
                    return Ok(std::mem::take(&mut stack.0));
                }
                RefusedEntry {
                    redirect: Some(to), ..
                } => {
                    let top = stack.0.last();
                    let at = || top.map_or_else(RoutePath::root, |top| top.route.to_path());
                    redirects.follow(at, to.to_path())?;
                    stack = RetiredValues(unrestored(of_one_branch::<R, R>(stack_of(&to))));
                }
            }
        }
    }
}
