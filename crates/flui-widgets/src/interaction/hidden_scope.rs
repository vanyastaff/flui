//! Whether a subtree is out of sight though it stays mounted: hidden, as
//! `Offstage` and `Visibility` keep a child they hide, or covered, as an
//! `Overlay` keeps an entry under an opaque one.
//!
//! A `Router` below a hidden scope takes no Back (ADR-0443 §3), as Flutter's
//! `IndexedStack` wraps each child it does not show in a `_VisibilityScope`
//! that `Visibility.of` reads. A covered one is left alone: the Back descent
//! enters the top page only, and the page uncovered goes on where it was.

use std::fmt;

use flui_view::prelude::*;
use flui_view::{ProvidedSlot, ProvidedValue};

/// How much the user sees of a subtree, the less the later: of two scopes
/// around it, the greater counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Sight {
    Shown,
    /// Under something opaque, until that goes.
    Covered,
    /// Not shown, until its own widget shows it.
    Hidden,
}

impl ProvidedValue for Sight {
    fn update_should_notify(&self, old: &Self) -> bool {
        self != old
    }
}

/// Marks its child hidden or covered, or leaves it as the scopes above it do.
#[derive(Clone)]
pub(crate) struct HiddenScope {
    sight: Sight,
    child: BoxedView,
}

impl HiddenScope {
    /// Its child is hidden while `hidden`.
    pub(crate) fn new(hidden: bool, child: BoxedView) -> Self {
        let sight = if hidden { Sight::Hidden } else { Sight::Shown };
        Self { sight, child }
    }

    /// Its child is under something opaque while `covered`.
    pub(crate) fn covered(covered: bool, child: BoxedView) -> Self {
        let sight = if covered {
            Sight::Covered
        } else {
            Sight::Shown
        };
        Self { sight, child }
    }

    /// Whether a scope hides `ctx`. Registers a dependency, so a reader in
    /// `did_change_dependencies` hears the scope change.
    pub(crate) fn is_hidden(ctx: &dyn BuildContext) -> bool {
        Self::sight(ctx) == Sight::Hidden
    }

    /// Whether a scope hides or covers `ctx`; registers the same dependency.
    pub(crate) fn is_out_of_sight(ctx: &dyn BuildContext) -> bool {
        Self::sight(ctx) != Sight::Shown
    }

    fn sight(ctx: &dyn BuildContext) -> Sight {
        ctx.depend_on::<Sight, _>(|sight| *sight)
            .unwrap_or(Sight::Shown)
    }
}

impl fmt::Debug for HiddenScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HiddenScope")
            .field("sight", &self.sight)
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
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        self.child.clone()
    }

    /// The scope's own word joined with every scope above it: a shown scope
    /// inside a hidden one stays hidden.
    fn provide(&self, ctx: &dyn BuildContext, values: &mut ProvidedSlot<'_>) {
        values.value(self.sight.max(Self::sight(ctx)));
    }
}
