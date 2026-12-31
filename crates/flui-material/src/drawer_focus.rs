//! Where the keyboard focus is while a drawer is open: inside it, and after it back where it was.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use flui_sdk::foundation::panic::FirstPanic;
use flui_sdk::interaction::{FocusNode, FocusRequestOutcome, FocusScopeNode};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{ActionOutcome, Actions, CallbackAction, DismissIntent, FocusScope};

/// The focus of one drawer. A closed drawer takes none, so the panel that slides out is no stop of
/// Tab.
pub(crate) struct DrawerFocus {
    scope: Rc<FocusScopeNode>,
    /// What has the focus in the window.
    primary: Box<dyn Fn() -> Option<Rc<FocusNode>>>,
    is_open: Cell<bool>,
    /// What had the focus as the drawer opened: `None` where nothing did.
    before: RefCell<Option<Weak<FocusNode>>>,
}

impl DrawerFocus {
    pub(crate) fn new(ctx: &dyn LifecycleContext) -> Self {
        let scope = FocusScopeNode::with_debug_label("Drawer");
        scope.as_focus_node().set_can_request_focus(false);
        let manager = ctx.focus_manager();
        Self {
            scope,
            primary: Box::new(move || manager.primary_focus()),
            is_open: Cell::new(false),
            before: RefCell::new(None),
        }
    }

    /// Whether the focus follows the drawer as an open one.
    pub(crate) fn is_open(&self) -> bool {
        self.is_open.get()
    }

    /// Moves the focus into a drawer that opened, and out of one that closed. Listeners of the
    /// focus run here.
    pub(crate) fn follow(&self, is_open: bool) {
        if self.is_open.replace(is_open) == is_open {
            return;
        }
        let node = self.scope.as_focus_node();
        if is_open {
            let before = (self.primary)().as_ref().map(Rc::downgrade);
            self.before.replace(before);
            node.set_can_request_focus(true);
            if self.is_open.get() {
                self.scope.set_provisional_first_focus();
            }
            return;
        }
        let before = self.before.take();
        // One that a listener opened again keeps the focus.
        let close = || {
            if !self.is_open.get() {
                node.set_can_request_focus(false);
            }
        };
        // A listener that panics leaves no closed drawer that takes the focus.
        let mut failure = FirstPanic::new();
        failure.contain(|| {
            // A focus the application moved out of the drawer stays where it is.
            if !node.has_focus() {
                return;
            }
            let Some(before) = before else { return };
            let given_back = before.upgrade().is_some_and(|before| {
                before.is_attached() && before.request_focus() == FocusRequestOutcome::Focused
            });
            if given_back {
                return;
            }
            close();
            if !self.is_open.get()
                && let Some(page) = node.enclosing_scope()
            {
                page.set_first_focus();
            }
        });
        failure.contain(close);
        failure.resume();
    }

    /// `panel` with the focus of the drawer inside it. Escape runs `dismiss`, if there is one.
    pub(crate) fn host(&self, panel: BoxedView, dismiss: Option<impl Fn() + 'static>) -> BoxedView {
        // Above the scope, which has the focus itself while the panel has no control.
        let mut actions = Actions::new(FocusScope::with_external_node(
            Rc::clone(&self.scope),
            panel,
        ));
        if let Some(dismiss) = dismiss {
            actions = actions.action(CallbackAction::new(move |_ctx, _: &DismissIntent| {
                dismiss();
                ActionOutcome::Performed
            }));
        }
        actions.boxed()
    }
}

impl fmt::Debug for DrawerFocus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DrawerFocus")
            .field("scope", &self.scope)
            .field("is_open", &self.is_open)
            .finish_non_exhaustive()
    }
}
