//! A simulated icon of the application: [`ScriptedQuickActions`] keeps its quick
//! actions in memory, and the test chooses them as the user would.

use std::cell::RefCell;
use std::rc::Rc;

use flui_platform::capability::{AppLinks, ProviderContext, Resolver};

use crate::quick_actions::{QuickAction, QuickActionBackend, QuickActionChange};

/// Quick actions whose system is a list in memory, which answers at the owner's next
/// turn, and whose user is the test. Cheap to clone; clones share the list.
#[derive(Clone, Debug, Default)]
pub struct ScriptedQuickActions(Rc<System>);

#[derive(Debug, Default)]
struct System {
    shown: RefCell<Vec<QuickAction>>,
    links: RefCell<Option<AppLinks>>,
}

impl ScriptedQuickActions {
    /// The list as it is now, in order.
    #[must_use]
    pub fn shown(&self) -> Vec<QuickAction> {
        self.0.shown.borrow().clone()
    }

    /// The user chooses the action titled `title`, which opens its link; whether the
    /// application took the link.
    pub fn choose(&self, title: &str) -> bool {
        let shown = self.shown();
        let chosen = shown.into_iter().find(|action| action.title == title);
        let links = self.0.links.borrow().clone();
        chosen
            .zip(links)
            .is_some_and(|(action, links)| links.open(action.link).is_ok())
    }

    /// These actions for the application of `ctx`, whose links a choice opens.
    pub(super) fn of(&self, ctx: &ProviderContext<'_>) -> Self {
        self.0.links.replace(ctx.app_links().ok());
        self.clone()
    }
}

impl QuickActionBackend for ScriptedQuickActions {
    fn set(&self, actions: Vec<QuickAction>, answer: Resolver<QuickActionChange>) {
        self.0.shown.replace(actions);
        // A retired owner has nobody left to answer.
        let _ = answer.resolve(Ok(()));
    }
}
