//! The kinds of children a render object has.

use std::marker::PhantomData;

use super::box_layout::{Kid, Walk};
use crate::protocol::{BoxProtocol, Protocol};

mod sealed {
    pub trait Sealed {}
}

/// The kind of children a [`Render`](super::Render) has, which decides who lays them out and what
/// a question about the node's size asks. The kinds are a closed set.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a kind of children",
    note = "`Render::Children` is `flui_rendering::layout::Through`, for one child laid out in the \
            node's own constraints at its origin, or `One<BoxProtocol>`, for one the node's \
            `BoxLayout` lays out"
)]
pub trait Children: sealed::Sealed + 'static {}

/// The kinds of children a box may have.
#[diagnostic::on_unimplemented(message = "a box has no children of the kind `{Self}`")]
pub trait InBox: Children {
    /// The children as one run of a [`BoxLayout`](super::BoxLayout) is lent them.
    type Kids<'p>;

    /// Whether the node answers a question with its child's answer to the same one.
    #[doc(hidden)]
    const PASSES_QUESTIONS_ON: bool;

    /// Lends the children of a node with `count` of them.
    #[doc(hidden)]
    #[expect(
        private_interfaces,
        reason = "the kinds are sealed: only the walk of this crate calls it"
    )]
    fn lend<'p>(walk: &'p (dyn Walk + 'p), count: usize) -> Self::Kids<'p>;
}

/// At most one child, laid out in the node's own constraints at its origin.
///
/// The node has the size, the baselines and, in a sliver tree, the geometry of its child, and is
/// hit where the child is. Without a child it takes the least size of its constraints, the largest
/// with [`Hooks::fills_without_child`](super::Hooks::fills_without_child), or no
/// extent as a sliver. A type of this kind writes no layout and serves both trees.
#[derive(Debug)]
#[non_exhaustive]
pub enum Through {}

impl sealed::Sealed for Through {}
impl Children for Through {}
impl InBox for Through {
    type Kids<'p> = Option<Kid<'p>>;
    const PASSES_QUESTIONS_ON: bool = true;

    #[expect(private_interfaces, reason = "as in the trait")]
    fn lend<'p>(walk: &'p (dyn Walk + 'p), count: usize) -> Option<Kid<'p>> {
        (count > 0).then(|| Kid::new(walk, 0))
    }
}

/// At most one child of the protocol `P`, which the node's layout lays out and places.
#[derive(Debug)]
pub struct One<P>(PhantomData<P>);

impl<P: Protocol> sealed::Sealed for One<P> {}
impl<P: Protocol> Children for One<P> {}
impl InBox for One<BoxProtocol> {
    type Kids<'p> = Option<Kid<'p>>;
    const PASSES_QUESTIONS_ON: bool = false;

    #[expect(private_interfaces, reason = "as in the trait")]
    fn lend<'p>(walk: &'p (dyn Walk + 'p), count: usize) -> Option<Kid<'p>> {
        (count > 0).then(|| Kid::new(walk, 0))
    }
}
