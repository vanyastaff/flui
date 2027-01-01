//! An operation a control performs: an [`Intent`] filled in by the application, performed through the actions
//! above the control, as it is or with some fields set by the call (ADR-0526).

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::ChangeNotifier;
use flui_semantics::arguments::{ArgumentForms, ArgumentValues, WrongArguments};
use flui_view::EventContext;

use super::actions::{ActionChain, ActionOutcome, Intent, resolve};

/// An intent as the application filled it in, which every path of a control performs: a contact, a key, a screen
/// reader and an agent.
#[derive(Clone)]
pub(super) struct Operation {
    intent: Rc<dyn Intent>,
    /// The type of the intent, by which a report names it.
    name: &'static str,
    /// What a person calls it, where the control has a label of its own.
    label: Option<Rc<str>>,
    /// What the intent takes. `None` where a field it is filled with lies out of its own bounds: such an
    /// operation does nothing, and nobody is offered it.
    arguments: Option<ArgumentForms>,
}

/// What the actions above a control make of its operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Availability {
    /// It is performed when asked for.
    On,
    /// A field is filled out of its own bounds, or the action is disabled.
    Off,
    /// No action is bound to the intent's type.
    Unbound,
}

/// Whether an action is being asked for its [`Availability`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum AvailabilityQuery {
    #[default]
    No,
    Now,
    /// It is, and the action told of a change meanwhile.
    AndTold,
}

/// Asks one action, for one that watches it. The action is the application's code, and may tell of a change from
/// within its own answer: the watcher that asks at each such word would ask without end.
#[derive(Debug, Default)]
pub(crate) struct Asker(Cell<AvailabilityQuery>);

impl Asker {
    /// What `answer` gives now, or none where it is being asked already. An action that tells of a change from
    /// within its answer may give the answer from before it: it is asked once more then, and no third time.
    pub(crate) fn ask<T>(&self, answer: impl Fn() -> T) -> Option<T> {
        /// Asked for as long as it lives, also where the action panics.
        struct Asking<'a>(&'a Cell<AvailabilityQuery>);
        impl Drop for Asking<'_> {
            fn drop(&mut self) {
                self.0.set(AvailabilityQuery::No);
            }
        }

        if self.0.get() != AvailabilityQuery::No {
            self.0.set(AvailabilityQuery::AndTold);
            return None;
        }
        let _asking = Asking(&self.0);
        self.0.set(AvailabilityQuery::Now);
        let first = answer();
        Some(match self.0.get() {
            AvailabilityQuery::AndTold => answer(),
            AvailabilityQuery::Now | AvailabilityQuery::No => first,
        })
    }
}

impl Operation {
    pub(super) fn new<I: Intent>(label: Option<Rc<str>>, intent: I) -> Self {
        let name = std::any::type_name::<I>();
        let arguments = intent.arguments().map(ArgumentForms::from);
        if let Err(filled) = &arguments {
            tracing::debug!(
                label = label.as_deref(),
                intent = name,
                %filled,
                "an operation filled out of its own bounds is offered to nobody"
            );
        }
        Self {
            intent: Rc::new(intent),
            name,
            label,
            arguments: arguments.ok(),
        }
    }

    pub(super) fn intent(&self) -> &Rc<dyn Intent> {
        &self.intent
    }

    /// The intent as the value its action reads.
    pub(super) fn as_any(&self) -> &dyn Any {
        &*self.intent
    }

    /// Whether every field it is filled with lies in its own bounds.
    pub(super) const fn is_in_bounds(&self) -> bool {
        self.arguments.is_some()
    }

    /// What an agent reads that it takes.
    pub(super) fn arguments(&self) -> ArgumentForms {
        self.arguments.clone().unwrap_or_default()
    }

    /// What the actions of `chain` make of it now. Asks the action, which is the application's code.
    pub(super) fn availability_in(&self, chain: Option<&ActionChain>) -> Availability {
        let intent = self.as_any();
        let action = chain.and_then(|chain| chain.get(intent.type_id()));
        match action {
            _ if !self.is_in_bounds() => Availability::Off,
            None => Availability::Unbound,
            Some(action) if action.is_enabled(intent) => Availability::On,
            Some(_) => Availability::Off,
        }
    }

    /// The signal that [`availability_in`](Self::availability_in) may answer otherwise, from the action bound
    /// to the intent in `chain`.
    pub(super) fn changes_in(&self, chain: Option<&ActionChain>) -> Option<ChangeNotifier> {
        chain
            .and_then(|chain| chain.get(self.as_any().type_id()))
            .and_then(|action| action.enablement_changes().cloned())
    }

    /// This operation with the fields `given` set otherwise.
    ///
    /// # Errors
    ///
    /// [`WrongArguments`] where the intent does not take a value: no action was asked anything.
    pub(super) fn with(&self, given: &ArgumentValues) -> Result<Self, WrongArguments> {
        let mut made = self.clone();
        if let Some(intent) = self.intent.with_arguments(given)? {
            made.intent = intent;
        }
        Ok(made)
    }

    /// Perform the intent through `chain`, as it is filled in.
    pub(super) fn perform(
        &self,
        ctx: &mut EventContext<'_>,
        chain: Option<&ActionChain>,
    ) -> ActionOutcome {
        if !self.is_in_bounds() {
            return ActionOutcome::NotPerformed;
        }
        let intent = self.as_any();
        let Some(action) = chain.and_then(|chain| resolve(chain, intent)) else {
            if chain.is_none_or(|chain| !chain.declares(intent.type_id())) {
                self.report_unbound();
            }
            return ActionOutcome::NotPerformed;
        };
        action.invoke(ctx, intent)
    }

    /// Say that no action above the control is bound to the intent.
    pub(super) fn report_unbound(&self) {
        tracing::warn!(
            target: "flui.a11y",
            intent = self.name,
            command = self.label.as_deref(),
            "an intent has no action above the control that performs it; bind it with Actions"
        );
    }
}

impl fmt::Debug for Operation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Operation")
            .field("intent", &self.name)
            .field("label", &self.label)
            .field("arguments", &self.arguments)
            .finish()
    }
}
