//! Where the keyboard focus is while a drawer is open: inside it, and after it back where it was.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};

use flui_sdk::interaction::{FocusNode, FocusScopeNode};
use flui_sdk::view::prelude::*;
use flui_sdk::widgets::{ActionOutcome, Actions, CallbackAction, DismissIntent, FocusScope};

/// The focus of one drawer. A closed drawer takes none, so the panel that slides out is no stop of
/// Tab.
pub(crate) struct DrawerFocus {
    scope: Rc<FocusScopeNode>,
    /// What has the focus in the window.
    primary: Box<dyn Fn() -> Option<Rc<FocusNode>>>,
    is_open: Cell<bool>,
    /// What had the focus as the drawer opened.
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
            self.scope.set_provisional_first_focus();
            return;
        }
        let before = self.before.take().and_then(|before| before.upgrade());
        // A focus the application moved out of the drawer stays where it is.
        if node.has_focus()
            && let Some(before) = before
        {
            let _ = before.request_focus();
        }
        node.set_can_request_focus(false);
    }

    /// `panel` with the focus of the drawer inside it. Escape runs `dismiss`, if there is one.
    pub(crate) fn host(
        &self,
        panel: impl IntoView,
        dismiss: Option<impl Fn() + 'static>,
    ) -> impl IntoView + use<> {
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
        actions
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
