//! A configuration as the render tree holds it.

use flui_foundation::RenderId;
use flui_foundation::inspect::{Fields, Inspect};

use super::{Children, Hooks, RenderConfig, SubtreeAnchor};
use crate::RenderUpdateImpact;

/// A render object, written as the struct it is configured with.
///
/// The tree holds it in a [`Mounted`], which is the
/// [`RenderObject`](crate::traits::RenderObject) of each protocol its kind of children allows.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a render configuration with children",
    note = "implement `flui_rendering::layout::Render` for it, beside `#[derive(RenderConfig, Inspect)]`"
)]
pub trait Render: RenderConfig + Inspect + Sized + 'static {
    /// The kind of children the node has.
    type Children: Children;

    /// The optional behaviour the node adds.
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE;
}

/// The node of a [`Render`] in the render tree.
///
/// Its configuration is read through [`configuration`](Self::configuration) and changes by
/// [`update`](Self::update) alone, so a change cannot leave out the mark it needs.
#[derive(Debug)]
pub struct Mounted<T> {
    configuration: T,
    /// The node, from its insertion to its removal.
    id: Option<RenderId>,
}

impl<T: Render> Mounted<T> {
    /// A node of `configuration`, to be inserted into a render tree.
    #[must_use]
    pub const fn new(configuration: T) -> Self {
        Self {
            configuration,
            id: None,
        }
    }

    /// The configuration the node shows.
    #[must_use]
    pub const fn configuration(&self) -> &T {
        &self.configuration
    }

    /// Takes over what differs in `next`, and answers the work the change needs.
    ///
    /// The replaced values are left in `next`. Their `Drop` is user code: drop `next` once the
    /// render tree is no longer borrowed and the impact is applied.
    pub fn update(&mut self, next: &mut T) -> RenderUpdateImpact {
        // A comparison is user code. Where one panics after the anchor was replaced, the node is
        // still named in the anchor its configuration holds by then.
        let update = Renaming {
            from: self.id.and_then(|_| self.anchor().cloned()),
            node: self,
        };
        update.node.configuration.update(next)
    }

    /// Names the inserted node to whoever its configuration says.
    pub(super) fn mount(&mut self, id: RenderId) {
        self.id = Some(id);
        if let Some(anchor) = self.anchor() {
            anchor.publish(id);
        }
    }

    /// Takes back the name of the node that leaves the tree.
    pub(super) fn unmount(&mut self) {
        if let Some(id) = self.id.take()
            && let Some(anchor) = self.anchor()
        {
            anchor.withdraw(id);
        }
    }

    fn anchor(&self) -> Option<&SubtreeAnchor> {
        T::HOOKS
            .identity
            .and_then(|identity| identity(&self.configuration))
    }
}

/// An update of a node named in `from`, which its drop names in the anchor the update left.
struct Renaming<'a, T: Render> {
    from: Option<SubtreeAnchor>,
    node: &'a mut Mounted<T>,
}

impl<T: Render> Drop for Renaming<'_, T> {
    fn drop(&mut self) {
        if let Some(id) = self.node.id {
            SubtreeAnchor::hand_over(self.from.as_ref(), self.node.anchor(), id);
        }
    }
}

impl<T: Render> Inspect for Mounted<T> {
    fn kind(&self) -> &'static str {
        self.configuration.kind()
    }

    fn kind_args(&self, args: &mut dyn FnMut(&'static str)) {
        self.configuration.kind_args(args);
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        self.configuration.inspect(out);
    }
}
