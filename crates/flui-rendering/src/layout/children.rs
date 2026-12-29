//! The kinds of children a render object has.

use std::marker::PhantomData;

use super::box_layout::{Kid, Walk};
use super::shown::{ChildPlace, ChildRecord};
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
pub trait Children: sealed::Sealed + 'static {
    /// What the node keeps of where its layout placed the child.
    #[doc(hidden)]
    type Record: ChildRecord;

    /// Whether the hooks know where the child lies.
    #[doc(hidden)]
    const KNOWS_PLACE: bool;
}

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
impl Children for Through {
    type Record = ();
    // At the origin of the node.
    const KNOWS_PLACE: bool = true;
}
impl InBox for Through {
    type Kids<'p> = Option<Kid<'p>>;
    const PASSES_QUESTIONS_ON: bool = true;

    #[expect(private_interfaces, reason = "as in the trait")]
    fn lend<'p>(walk: &'p (dyn Walk + 'p), count: usize) -> Option<Kid<'p>> {
        (count > 0).then(|| Kid::new(walk, 0))
    }
}

/// At most one child of the protocol `P`, which the node's layout lays out and places.
///
/// With [`Kept`] the node keeps where it placed the child, and its hooks read it
/// ([`Shown::child_rect`](super::Shown::child_rect)): for a box that cuts a child that leaves it, or
/// shows it through a matrix that depends on its size. Every other box keeps nothing.
#[derive(Debug)]
pub struct One<P, K = Forgotten>(PhantomData<(P, K)>);

/// The hooks of a box of [`One`] child do not ask where it lies.
#[derive(Debug)]
#[non_exhaustive]
pub enum Forgotten {}

/// The hooks of a box of [`One`] child read where it lies.
#[derive(Debug)]
#[non_exhaustive]
pub enum Kept {}

impl<P: Protocol> sealed::Sealed for One<P, Forgotten> {}
impl<P: Protocol> Children for One<P, Forgotten> {
    type Record = ();
    const KNOWS_PLACE: bool = false;
}

impl<P: Protocol> sealed::Sealed for One<P, Kept> {}
impl<P: Protocol> Children for One<P, Kept> {
    type Record = ChildPlace;
    const KNOWS_PLACE: bool = true;
}

impl<K> InBox for One<BoxProtocol, K>
where
    Self: Children,
{
    type Kids<'p> = Option<Kid<'p>>;
    const PASSES_QUESTIONS_ON: bool = false;

    #[expect(private_interfaces, reason = "as in the trait")]
    fn lend<'p>(walk: &'p (dyn Walk + 'p), count: usize) -> Option<Kid<'p>> {
        (count > 0).then(|| Kid::new(walk, 0))
    }
}
