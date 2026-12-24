//! A configuration as the render tree holds it.

use flui_foundation::inspect::{Fields, Inspect};

use super::{Children, Hooks, RenderConfig};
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
}

impl<T: Render> Mounted<T> {
    /// A node of `configuration`, to be inserted into a render tree.
    #[must_use]
    pub const fn new(configuration: T) -> Self {
        Self { configuration }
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
        self.configuration.update(next)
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
