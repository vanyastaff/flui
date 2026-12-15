//! Whether a subtree is hidden: kept mounted but not shown, as `Offstage`
//! and `Visibility` keep a child they hide.
//!
//! A `Router` below a hidden scope takes no Back (ADR-0443 §3), as Flutter's
//! `IndexedStack` wraps each child it does not show in a `_VisibilityScope`
//! that `Visibility.of` reads.

use std::fmt;

use flui_view::impl_inherited_view;
use flui_view::prelude::*;

/// Marks its child hidden while `hidden`, and while any scope above it is.
#[derive(Clone)]
pub(crate) struct HiddenScope {
    hidden: bool,
    child: BoxedView,
}

impl HiddenScope {
    pub(crate) fn new(hidden: bool, child: BoxedView) -> Self {
        Self { hidden, child }
    }

    /// Whether a hidden scope covers `ctx`. Registers a dependency, so a
    /// reader in `did_change_dependencies` hears the scope change.
    pub(crate) fn is_hidden(ctx: &dyn BuildContext) -> bool {
        ctx.depend_on::<HiddenFlag, _>(|flag| flag.hidden)
            .unwrap_or(false)
    }
}

impl fmt::Debug for HiddenScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HiddenScope")
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

impl View for HiddenScope {
    fn create_element(self: std::rc::Rc<Self>) -> flui_view::element::ElementKind {
        flui_view::element::ElementKind::stateless(self)
    }

    // The scope stands where its child stood among siblings, so a sibling
    // list reconciles by the child's local key. A global key stays on the
    // child alone: the registry holds one element per global key.
    fn key(&self) -> Option<&dyn flui_foundation::ViewKey> {
        self.child.key().filter(|key| !key.is_global_key())
    }
}

impl StatelessView for HiddenScope {
    fn build(&self, ctx: &dyn BuildContext) -> impl IntoView {
        // A shown scope inside a hidden one stays hidden.
        HiddenFlag {
            hidden: self.hidden || HiddenScope::is_hidden(ctx),
            child: self.child.clone(),
        }
    }
}

/// What [`HiddenScope`] provides: the scope's own flag joined with every
/// scope above it.
#[derive(Clone)]
struct HiddenFlag {
    hidden: bool,
    child: BoxedView,
}

impl fmt::Debug for HiddenFlag {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HiddenFlag")
            .field("hidden", &self.hidden)
            .finish_non_exhaustive()
    }
}

impl InheritedView for HiddenFlag {
    type Data = bool;

    fn data(&self) -> &Self::Data {
        &self.hidden
    }

    fn child(&self) -> &BoxedView {
        &self.child
    }

    fn update_should_notify(&self, old: &Self) -> bool {
        self.hidden != old.hidden
    }
}

impl_inherited_view!(HiddenFlag);
