//! The kinds of children a render object has.

mod sealed {
    pub trait Sealed {}
}

/// The kind of children a [`Render`](super::Render) has, which decides who lays them out and what
/// a question about the node's size asks. The kinds are a closed set.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a kind of children",
    note = "`Render::Children` is `flui_rendering::layout::Through`: one child, laid out in the node's own constraints at its origin"
)]
pub trait Children: sealed::Sealed + 'static {}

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
