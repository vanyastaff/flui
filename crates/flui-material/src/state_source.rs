//! [`StateSource`]: what a control paints, resolved from its states by the
//! control and read at paint (ADR-0423 §1, §2).
//!
//! A control's state shares one [`StateSource`] with the listener of its
//! [`WidgetStatesController`] and with the render objects that paint it. A
//! family says how its style resolves ([`StateStyle`]); when a resolution
//! runs, what it commits and when the control builds again is
//! [`FollowStates`]'s, the same for every family.
//!
//! The style resolves whole into locals, in the controller's listener and in
//! `build`, and only a whole resolution is committed. The listener asks for a
//! rebuild when a field the build reads resolved otherwise than at the last
//! build or no build is recorded, when a resolver panicked, when the states
//! moved under it, and when a control disposing wrote them. States that
//! `did_update_view` writes are left to the build that follows
//! ([`FollowStates::before_build`]).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_sdk::foundation::ListenerCallback;
use flui_sdk::foundation::panic::{FirstPanic, discard_payload};
use flui_sdk::painting::{PaintRecord, PaintSource};
use flui_sdk::widgets::{WidgetStates, WidgetStatesController};

/// How one control family resolves its style against a set of states.
pub(crate) trait StateStyle: 'static {
    /// What is read at paint: a tuple of `Copy` fields.
    type Painted: Copy + PartialEq + 'static;
    /// What the build reads.
    type Build;
    /// What is kept of a build for [`needs_build`](Self::needs_build).
    type Built: 'static;

    /// Resolves every painted and build field against `states`. Runs the
    /// style's resolvers, which are application code.
    fn resolve(&self, states: &WidgetStates) -> (Self::Painted, Self::Build);

    /// `build` as kept, reusing what `previous` allocated.
    fn record_build(&self, previous: Option<Self::Built>, build: &Self::Build) -> Self::Built;

    /// Whether `build` differs from the last build in a field `built` keeps:
    /// a state change that moves one rebuilds the control (ADR-0423 §6).
    fn needs_build(built: &Self::Built, build: &Self::Build) -> bool;
}

/// What one call of the controller's listener did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListenerOutcome {
    /// It resolved the controller's states, and committed the resolution or
    /// asked for a rebuild.
    Resolved,
    /// A resolve of the same source was running further up the stack: a
    /// resolver or a reader of the painted record wrote the controller. This
    /// call changed nothing; the running resolve reads the controller again
    /// after its resolve and after its commit.
    Busy,
    /// A control that writes the controller wrote it as it disposed
    /// ([`WidgetStatesController::is_disposing`]): no resolver ran, and the
    /// call asked for a rebuild, which runs if the control still builds.
    Deferred,
}

/// What resolving reads and the build it last composed, beside the painted
/// record in the control's [`StateSource`].
pub(crate) struct StyleOwner<S: StateStyle> {
    /// What the family resolves from.
    pub(crate) style: S,
    /// The build fields the last build composed with, as the listener
    /// compares them; `None` before the first build and after a build that
    /// failed to commit its resolution.
    built: RefCell<Option<S::Built>>,
    /// Whether a resolve and its commit are running, held by a
    /// [`Resolving`]: the listener a resolver or a reader of the painted
    /// record runs by writing the controller finds it set and returns
    /// [`ListenerOutcome::Busy`].
    resolving: Cell<bool>,
}

#[cfg(test)]
impl<S: StateStyle> StyleOwner<S> {
    /// The build fields the last build recorded.
    pub(crate) fn last_built(&self) -> std::cell::Ref<'_, Option<S::Built>> {
        self.built.borrow()
    }
}

/// What a control's state, its controller's listener and its render objects
/// share, in the one allocation the control makes for its painted state: the
/// painted record, the listener list that tells its readers once per commit
/// that changed a field, and the [`StyleOwner`].
pub(crate) type StateSource<S> = PaintSource<<S as StateStyle>::Painted, StyleOwner<S>>;

/// A source resolving `style`, painting `unresolved` until the first build
/// commits, with no build recorded.
pub(crate) fn state_source<S: StateStyle>(unresolved: S::Painted, style: S) -> Rc<StateSource<S>> {
    PaintRecord::source(
        unresolved,
        StyleOwner {
            style,
            built: RefCell::new(None),
            resolving: Cell::new(false),
        },
    )
}

/// The one resolve of a [`StateSource`] that is running; clears the mark when
/// it drops, on unwind included.
struct Resolving<'a>(&'a Cell<bool>);

impl Drop for Resolving<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// A style resolved against one set of states.
struct ResolvedStyle<S: StateStyle> {
    /// The states it was resolved for.
    states: WidgetStates,
    painted: S::Painted,
    build: S::Build,
}

/// How a control's state and its controller's listener resolve the style
/// into the [`StateSource`] they share.
pub(crate) trait FollowStates<S: StateStyle> {
    /// Runs `write`, the state writes of a `did_update_view`, with no
    /// resolve: the build that follows resolves the states it leaves, against
    /// what that build reads. The listener it runs finds the source busy.
    fn before_build(&self, write: impl FnOnce());
    /// The controller's listener.
    fn follow_states(
        &self,
        controller: &WidgetStatesController,
        rebuild: impl FnOnce(),
    ) -> ListenerOutcome;
    /// The build's resolve.
    fn compose(&self, controller: &WidgetStatesController) -> S::Build;
}

/// The steps [`FollowStates`] is made of, which a family does not reach.
trait ResolveSteps<S: StateStyle> {
    /// Marks a resolve as running, or `None` when one already is.
    fn begin(&self) -> Option<Resolving<'_>>;
    /// Stores `painted`, then notifies its readers once when a field changed.
    fn commit(&self, painted: S::Painted, failure: &mut FirstPanic);
    /// Resolves against the controller's states until they hold still.
    fn resolve_current(&self, controller: &WidgetStatesController) -> (ResolvedStyle<S>, bool);
}

impl<S: StateStyle> ResolveSteps<S> for StateSource<S> {
    fn begin(&self) -> Option<Resolving<'_>> {
        (!self.resolving.replace(true)).then(|| Resolving(&self.resolving))
    }

    /// Stores `painted` as one record, then notifies its readers once when a
    /// field changed. A reader's first panic is kept in `failure` for the
    /// caller to resume once its own work is done; the record is stored
    /// whatever its readers do.
    fn commit(&self, painted: S::Painted, failure: &mut FirstPanic) {
        if self.replace_record(painted) != painted {
            failure.contain(|| self.notify());
        }
    }

    /// Resolves the style against the controller's states, and again each
    /// time a resolver moved them while it ran, at most [`RESOLVE_ROUNDS`]
    /// times. Returns the last resolution and whether the controller still
    /// holds the states it was resolved for.
    ///
    /// The caller holds the source's [`Resolving`] mark: a
    /// resolver that writes the controller runs its listener, which finds
    /// the resolve running and returns [`ListenerOutcome::Busy`], so the states
    /// move under this loop and it reads them again.
    fn resolve_current(&self, controller: &WidgetStatesController) -> (ResolvedStyle<S>, bool) {
        let mut states = controller.value();
        let mut round = 1;
        loop {
            let (painted, build) = self.style.resolve(&states);
            let resolved_style = ResolvedStyle {
                states,
                painted,
                build,
            };
            let now = controller.value();
            if now == states {
                return (resolved_style, true);
            }
            if round == RESOLVE_ROUNDS {
                return (resolved_style, false);
            }
            states = now;
            round += 1;
        }
    }
}

impl<S: StateStyle> FollowStates<S> for StateSource<S> {
    fn before_build(&self, write: impl FnOnce()) {
        let _resolving = self
            .begin()
            .expect("BUG: a view is never updated inside its controller's listener");
        write();
    }

    /// The controller's listener: resolves the style for its states,
    /// commits the painted fields and calls `rebuild` when a build field
    /// differs from the last build's (ADR-0423 §2, §6).
    ///
    /// It holds the source's [`Resolving`] mark over the resolve
    /// and the commit, so a resolver or a reader of the painted record that
    /// writes the controller re-enters it as [`ListenerOutcome::Busy`]: nothing
    /// nests deeper than that one call, and the only readers that run are
    /// this call's own, outside the containment of the resolvers. Resolvers
    /// that keep moving the states past [`RESOLVE_ROUNDS`] commit nothing and
    /// ask for a rebuild, whose build commits its own last resolution; a
    /// reader that moves them during the commit asks for a rebuild too.
    ///
    /// `rebuild` runs before a reader's panic resumes, so a panicking reader
    /// cannot drop the rebuild. A resolver that panics changes no field and
    /// asks for a rebuild, whose build resolves again and raises the panic at
    /// the control. A write a control makes as it disposes
    /// ([`WidgetStatesController::is_disposing`]: the well's node tearing
    /// down, a cancelled contact and its last clear included) runs no
    /// resolver: it asks for a rebuild, which runs only if the control still
    /// builds.
    fn follow_states(
        &self,
        controller: &WidgetStatesController,
        rebuild: impl FnOnce(),
    ) -> ListenerOutcome {
        let Some(_resolving) = self.begin() else {
            return ListenerOutcome::Busy;
        };
        if controller.is_disposing() {
            rebuild();
            return ListenerOutcome::Deferred;
        }
        let mut failure = FirstPanic::new();
        let Some((resolved_style, settled)) = failure.contain(|| self.resolve_current(controller))
        else {
            if let Some(payload) = failure.into_payload() {
                discard_payload(payload);
            }
            rebuild();
            return ListenerOutcome::Resolved;
        };
        if !settled {
            rebuild();
            return ListenerOutcome::Resolved;
        }
        let differs = self
            .built
            .borrow()
            .as_ref()
            .is_none_or(|built| S::needs_build(built, &resolved_style.build));
        self.commit(resolved_style.painted, &mut failure);
        if differs || controller.value() != resolved_style.states {
            rebuild();
        }
        failure.resume();
        ListenerOutcome::Resolved
    }

    /// The build's resolve: resolves the style against the controller's
    /// states, commits the painted fields and records the build fields it
    /// returns. Uncontained, so a resolver's panic reaches the build and its
    /// error view.
    ///
    /// A reader of the record that writes the controller during the commit
    /// finds the listener [`ListenerOutcome::Busy`], so the build reads the states
    /// again after its commit and resolves and commits again when they
    /// moved, within [`RESOLVE_ROUNDS`] commits; the record then holds the
    /// colours of the states the controller holds. The build fields are
    /// recorded only when the resolution is committed whole: after a
    /// resolver's or a reader's panic the record stays empty, so the
    /// listener's next change rebuilds whatever it resolves and the error
    /// view goes. A build whose resolvers or readers keep moving the states
    /// composes its last resolution and asks for nothing: a rebuild asked
    /// during a build joins the same frame's drain, where a resolver that
    /// never settles would never let the frame end. The next change of the
    /// states resolves them again.
    fn compose(&self, controller: &WidgetStatesController) -> S::Build {
        let _resolving = self
            .begin()
            .expect("BUG: a build never runs inside its controller's listener");
        let previous = self.built.borrow_mut().take();
        let mut failure = FirstPanic::new();
        let mut commits = 1;
        let resolved_style = loop {
            let (resolved_style, settled) = self.resolve_current(controller);
            self.commit(resolved_style.painted, &mut failure);
            let moved = controller.value() != resolved_style.states;
            if !settled || !moved || failure.is_held() || commits == RESOLVE_ROUNDS {
                break resolved_style;
            }
            commits += 1;
        };
        if !failure.is_held() {
            *self.built.borrow_mut() =
                Some(self.style.record_build(previous, &resolved_style.build));
        }
        failure.resume();
        resolved_style.build
    }
}

/// How many times one resolution of a control's style runs when its
/// resolvers keep writing the states controller it resolves against.
pub(crate) const RESOLVE_ROUNDS: u32 = 4;

/// The controller's listener `create_state` subscribes: it follows the
/// controller's states into `source` and runs `rebuild` when the control has
/// to build again. It holds the controller and the source; dropping its
/// subscription with the state lets both go.
pub(crate) fn follow_listener<S: StateStyle>(
    states: &WidgetStatesController,
    source: &Rc<StateSource<S>>,
    rebuild: impl Fn() + 'static,
) -> ListenerCallback {
    let (states, source) = (states.clone(), Rc::clone(source));
    Rc::new(move || {
        // `Busy` and `Deferred` need nothing here: the running resolve reads
        // the controller again, and a deferred change asked for the rebuild.
        let _: ListenerOutcome = source.follow_states(&states, &rebuild);
    })
}
