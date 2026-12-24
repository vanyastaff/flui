//! What pressing a control does: a callback of its own, or an intent the actions above it perform.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::Subscription;
use flui_semantics::arguments::{ArgumentForms, ArgumentValues, WrongArguments};
use flui_view::handler::{EventCallback, event_callback};
use flui_view::prelude::*;
use flui_view::{
    BoxedView, EventContext, EventOutcome, LifecycleContext, RebuildHandle, RebuildReason,
};

use super::actions::{ActionChain, ActionOutcome, EnclosingActions, Intent};
use super::operation::{Availability, Operation};

/// What pressing a control does: calls back, or performs an [`Intent`] through the [`Actions`](crate::Actions)
/// above the control (ADR-0526 §5).
///
/// A control keeps one, set by its `on_pressed` or its `performs`, and builds itself through [`host`](Self::host),
/// which gives it the press ready to run, or none while the operation cannot be performed. So what a button looks
/// like, whether it takes focus and what it says of itself follow the one answer of the action, and the button
/// needs no condition beside it.
#[derive(Clone)]
pub struct Press(Does);

#[derive(Clone)]
enum Does {
    Calls(EventCallback),
    Performs(Operation),
}

impl Press {
    /// A press that calls `callback` with the dispatch's `&mut EventContext<'_>`.
    #[must_use]
    #[track_caller]
    pub fn calls<F, R>(callback: F) -> Self
    where
        F: Fn(&mut EventContext<'_>) -> R + 'static,
        R: EventOutcome,
    {
        Self(Does::Calls(event_callback(callback)))
    }

    /// A press that performs `intent` through the actions above the control. An agent that presses the control
    /// may set the fields the intent opens.
    #[must_use]
    pub fn performs<I: Intent>(intent: I) -> Self {
        Self(Does::Performs(Operation::new(None, intent)))
    }

    /// `view` as `build` makes it with what `press` does, where `ctx` stands.
    ///
    /// A callback is given as it is. An intent is given bound to the action above it, or not given where a field
    /// it is filled with lies out of its own bounds, its action is disabled or it has none, and `build` runs
    /// again when that changes: with the action, or when its
    /// [`enablement_changes`](crate::Action::enablement_changes) tells.
    ///
    /// A control that performs an intent stands one element deeper than one with a callback or with nothing, so its
    /// state does not outlive a change between them. To turn it off, disable the action.
    pub fn host<V: Clone + 'static>(
        press: Option<&Self>,
        view: &V,
        ctx: &dyn BuildContext,
        build: fn(&V, Option<BoundPress>, &dyn BuildContext) -> BoxedView,
    ) -> BoxedView {
        Self::host_with(press, view, &build, ctx, |view, build, press, ctx| {
            build(view, press, ctx)
        })
    }

    /// As [`host`](Self::host), for a control that keeps a state above its press: `build` is given it beside the
    /// view, so the control takes no element more for the press.
    pub fn host_with<V: Clone + 'static, S: Clone + 'static>(
        press: Option<&Self>,
        view: &V,
        state: &S,
        ctx: &dyn BuildContext,
        build: fn(&V, &S, Option<BoundPress>, &dyn BuildContext) -> BoxedView,
    ) -> BoxedView {
        match press.map(|press| &press.0) {
            None => build(view, state, None, ctx),
            Some(Does::Calls(callback)) => {
                let press = BoundPress::from(Rc::clone(callback));
                build(view, state, Some(press), ctx)
            }
            Some(Does::Performs(operation)) => {
                let (view, state) = (view.clone(), state.clone());
                PressHost {
                    operation: operation.clone(),
                    build: Rc::new(move |press, ctx| build(&view, &state, press, ctx)),
                }
                .boxed()
            }
        }
    }
}

impl fmt::Debug for Press {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Does::Calls(_) => f.write_str("Press::calls(..)"),
            Does::Performs(operation) => f.debug_tuple("Press::performs").field(operation).finish(),
        }
    }
}

/// A [`Press`] where its control stands, ready to run.
#[derive(Clone)]
pub struct BoundPress {
    tap: EventCallback,
    /// The operation `tap` performs. `None` for a callback, which takes no arguments and always does what it is
    /// asked for.
    operation: Option<Rc<BoundOperation>>,
}

struct BoundOperation {
    operation: Operation,
    chain: Option<ActionChain>,
}

impl BoundOperation {
    fn perform(&self, ctx: &mut EventContext<'_>) -> ActionOutcome {
        self.operation.perform(ctx, self.chain.as_ref())
    }
}

impl BoundPress {
    fn performing(operation: Operation, chain: Option<ActionChain>) -> Self {
        let operation = Rc::new(BoundOperation { operation, chain });
        let performed = Rc::clone(&operation);
        Self {
            tap: Rc::new(move |ctx| {
                let _ = performed.perform(ctx);
            }),
            operation: Some(operation),
        }
    }

    /// Do what the press does.
    pub fn press(&self, ctx: &mut EventContext<'_>) -> ActionOutcome {
        if let Some(operation) = &self.operation {
            return operation.perform(ctx);
        }
        (self.tap)(ctx);
        ActionOutcome::Performed
    }

    /// This press with the fields `given` of its intent set otherwise. A callback takes none.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] where the press does not take a value: nothing was done.
    pub fn with(&self, given: &ArgumentValues) -> Result<Self, WrongArguments> {
        match &self.operation {
            None => given.none_is_known().map(|_: Option<()>| self.clone()),
            Some(bound) => {
                let operation = bound.operation.with(given)?;
                Ok(Self::performing(operation, bound.chain.clone()))
            }
        }
    }

    /// What an agent reads that [`with`](Self::with) takes.
    #[must_use]
    pub fn arguments(&self) -> ArgumentForms {
        let operation = self.operation.as_ref();
        operation.map_or_default(|bound| bound.operation.arguments())
    }

    /// The press as a contact calls it.
    pub(super) const fn tap(&self) -> &EventCallback {
        &self.tap
    }
}

/// What a control does when it is pressed, as its node asks it for assistive technology and for an agent: the
/// [`BoundPress`] it was built with, and what the control does around it (a hold on its pressed state).
pub trait Pressable {
    /// Do what the press does, with the fields `given` of its intent set otherwise.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] where the press does not take a value: nothing was done.
    fn press(
        &self,
        ctx: &mut EventContext<'_>,
        given: &ArgumentValues,
    ) -> Result<ActionOutcome, WrongArguments>;

    /// What an agent reads that [`press`](Self::press) takes.
    fn arguments(&self) -> ArgumentForms;
}

/// Answers for the press a control was built with last, or for none: what a control with nothing around its press
/// is.
impl Pressable for Option<BoundPress> {
    fn press(
        &self,
        ctx: &mut EventContext<'_>,
        given: &ArgumentValues,
    ) -> Result<ActionOutcome, WrongArguments> {
        match self {
            Some(press) => Ok(press.with(given)?.press(ctx)),
            None => Ok(ActionOutcome::NotPerformed),
        }
    }

    fn arguments(&self) -> ArgumentForms {
        self.as_ref().map_or_default(BoundPress::arguments)
    }
}

impl From<EventCallback> for BoundPress {
    fn from(tap: EventCallback) -> Self {
        Self {
            tap,
            operation: None,
        }
    }
}

impl fmt::Debug for BoundPress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let operation = self.operation.as_ref().map(|bound| &bound.operation);
        f.debug_struct("BoundPress")
            .field("operation", &operation)
            .finish_non_exhaustive()
    }
}

/// The control around a press, or around none where nothing performs its operation now.
type BuildPressed = dyn Fn(Option<BoundPress>, &dyn BuildContext) -> BoxedView;

/// Builds a control with the press its operation gives, again whenever whether it can be performed changes.
#[derive(Clone, StatefulView)]
struct PressHost {
    operation: Operation,
    build: Rc<BuildPressed>,
}

/// Whether a host asks its action whether it is enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asked {
    No,
    Now,
    /// It is, and the action told of a change meanwhile.
    AndTold,
}

/// What a host watches, shared with the listener on its action.
struct Watched {
    operation: RefCell<Operation>,
    chain: RefCell<Option<ActionChain>>,
    /// What the control was built with last; none while a build asks, and after the action failed to answer one.
    built_as: Cell<Option<Availability>>,
    /// Whether the action is being asked.
    asked: Cell<Asked>,
}

impl Watched {
    /// The operation and the chain, taken out of their cells: the action asked with them is the application's code.
    fn bound(&self) -> (Operation, Option<ActionChain>) {
        (self.operation.borrow().clone(), self.chain.borrow().clone())
    }

    /// What the action answers now, or none where it is being asked already. An action may tell of a change from
    /// within its answer, and give the answer from before it: it is asked once more then, and no third time, for one
    /// that tells each time it is asked would be asked without end.
    fn ask(&self) -> Option<Availability> {
        /// Asked for as long as it lives, also where the action panics.
        struct Asking<'a>(&'a Cell<Asked>);
        impl Drop for Asking<'_> {
            fn drop(&mut self) {
                self.0.set(Asked::No);
            }
        }

        if self.asked.get() != Asked::No {
            self.asked.set(Asked::AndTold);
            return None;
        }
        let _asking = Asking(&self.asked);
        let answer = || {
            self.asked.set(Asked::Now);
            let (operation, chain) = self.bound();
            operation.availability_in(chain.as_ref())
        };
        let first = answer();
        Some(match self.asked.get() {
            Asked::AndTold => answer(),
            Asked::Now | Asked::No => first,
        })
    }
}

struct PressHostState {
    watched: Rc<Watched>,
    rebuild: RebuildHandle,
    /// The listener on the action's signal.
    changes: Option<Subscription>,
    /// Whether the missing action of this kind of intent was reported.
    told_unbound: Cell<bool>,
}

impl PressHostState {
    /// Listen to the action now above the control, in place of the one before it.
    fn watch(&mut self) {
        let (operation, chain) = self.watched.bound();
        let changes = operation.changes_in(chain.as_ref()).map(|changes| {
            let watched = Rc::downgrade(&self.watched);
            let rebuild = self.rebuild.clone();
            changes.listen(Rc::new(move || {
                let Some(watched) = watched.upgrade() else {
                    return;
                };
                let now = watched.ask();
                if now.is_some() && now != watched.built_as.get() {
                    rebuild.schedule(RebuildReason::StateChange);
                }
            }))
        });
        drop(std::mem::replace(&mut self.changes, changes));
    }

    fn read_chain(&mut self, ctx: &dyn LifecycleContext) {
        let outgoing = self.watched.chain.replace(EnclosingActions::depend_on(ctx));
        self.watch();
        drop(outgoing);
    }
}

impl StatefulView for PressHost {
    type State = PressHostState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        PressHostState {
            watched: Rc::new(Watched {
                operation: RefCell::new(self.operation.clone()),
                chain: RefCell::new(None),
                built_as: Cell::new(None),
                asked: Cell::new(Asked::No),
            }),
            rebuild: ctx.rebuild_handle(),
            changes: None,
            told_unbound: Cell::new(false),
        }
    }
}

impl ViewState<PressHost> for PressHostState {
    fn init_state(&mut self, ctx: &dyn LifecycleContext) {
        self.read_chain(ctx);
    }

    fn did_change_dependencies(&mut self, ctx: &dyn LifecycleContext) {
        self.read_chain(ctx);
    }

    fn did_update_view(&mut self, _old: &PressHost, new: &PressHost) {
        let outgoing = self.watched.operation.replace(new.operation.clone());
        // Another intent may be bound to another action.
        if outgoing.as_any().type_id() != new.operation.as_any().type_id() {
            self.told_unbound.set(false);
            self.watch();
        }
    }

    fn build(&self, view: &PressHost, ctx: &dyn BuildContext) -> impl IntoView {
        let (operation, chain) = self.watched.bound();
        // Kept once the control stands: a build that fails, in the action or in the control, leaves no answer to
        // compare the next one with.
        self.watched.built_as.set(None);
        let availability = self.watched.ask();
        if cfg!(debug_assertions)
            && availability == Some(Availability::Unbound)
            && !self.told_unbound.replace(true)
        {
            operation.report_unbound();
        }
        let is_on = availability == Some(Availability::On);
        let press = is_on.then(|| BoundPress::performing(operation, chain));
        let built = (view.build)(press, ctx);
        self.watched.built_as.set(availability);
        built
    }

    fn dispose(&mut self) {
        self.changes.take();
    }
}
