//! The kinds of children a render object has.

use std::marker::PhantomData;
use std::ops::{Deref, Range};

use flui_foundation::{Arity, Leaf, Single, Variable};

use super::box_layout::{Kid, Walk};
use super::hit::Hit;
use super::hooks::Line;
use super::shown::{ChildPlace, ChildRecord, Holds, SliverLaid};
use crate::parent_data::{BoxParentData, ParentData};
use crate::protocol::{BoxProtocol, Protocol};
use flui_interaction::pointer::HitTestBehavior;

mod sealed {
    pub trait Sealed {}
}

/// The kind of children a [`Render`](super::Render) has, which decides who lays them out and what
/// a question about the node's size asks. The kinds are a closed set.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a kind of children",
    note = "`Render::Children` is `flui_rendering::layout::Through`, for one child laid out in the \
            node's own constraints at its origin, or `One<BoxProtocol>`, for one the node's \
            `BoxLayout` lays out, or `Many<BoxProtocol>`, for any number of them, or `()`, for none"
)]
pub trait Children: sealed::Sealed + 'static {
    /// What the node keeps of its last layout for its hooks.
    #[doc(hidden)]
    type Record: ChildRecord;

    /// How many children there may be, as [`Hooks::paint`](super::Hooks::paint) is lent them.
    #[doc(hidden)]
    type Arity: Arity;

    /// Whether the hooks know where the child lies.
    #[doc(hidden)]
    const KNOWS_PLACE: bool;

    /// Whether the node keeps something of where its layout placed the children.
    #[doc(hidden)]
    const KEEPS_PLACE: bool = Self::KNOWS_PLACE;

    /// Where the line of a box is that says nothing of it.
    #[doc(hidden)]
    const LINE: Line;

    /// What a position in the area of a node meets that says nothing of it.
    #[doc(hidden)]
    const HIT: Hit = Hit::CHILD;

    /// Whether there may be a child.
    #[doc(hidden)]
    const MAY_HAVE_CHILD: bool = true;
}

/// The kinds of children a box may have.
#[diagnostic::on_unimplemented(message = "a box has no children of the kind `{Self}`")]
pub trait InBox: Children {
    /// The children as one run of a [`BoxLayout`](super::BoxLayout) is lent them.
    type Kids<'p>;

    /// What the box is told of each child.
    #[doc(hidden)]
    type Data: ParentData;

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

/// The kinds of children a sliver may have.
#[diagnostic::on_unimplemented(message = "a sliver has no children of the kind `{Self}`")]
pub trait InSliver: Children<Arity = Single> {
    /// Whether the hooks read what the layout was given and gave.
    #[doc(hidden)]
    const KEEPS_LAYOUT: bool;
}

/// At most one child, laid out in the node's own constraints at its origin.
///
/// The node has the size, the baselines and, in a sliver tree, the geometry of its child, and is
/// hit where the child is. Without a child it takes the least size of its constraints, the largest
/// with [`Hooks::fills_without_child`](super::Hooks::fills_without_child), or no
/// extent as a sliver. A type of this kind writes no layout and serves both trees.
///
/// With [`Kept`] it serves a sliver tree alone, and the node keeps the constraints and the
/// geometry of its last layout, which its hooks read
/// ([`LaidOutNode::laid`](super::LaidOutNode::laid)): for a sliver that is cut to, or draws, a
/// shape that follows from them. While no layout has ended since one began, such a node is neither
/// painted, hit nor presented with its child.
///
/// ```
/// use flui_foundation::geometry::{Point, Rect, Size};
/// use flui_foundation::inspect::Inspect;
/// use flui_painting::paint::Paint;
/// use flui_rendering::layout::{Hooks, Kept, Render, RenderConfig, Through};
///
/// /// Draws a rule over what is seen of its sliver child.
/// #[derive(RenderConfig, Inspect)]
/// struct RenderRuled {}
///
/// impl Render for RenderRuled {
///     type Children = Through<Kept>;
///     const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|shown, ctx| {
///         ctx.paint_child();
///         if let Some(laid) = shown.laid() {
///             let seen = Size::new(laid.constraints.cross_axis_extent, laid.geometry.paint_extent);
///             let rule = Rect::from_origin_size(Point::ZERO, seen);
///             ctx.canvas().draw_rect(rule, &Paint::default());
///         }
///     });
/// }
/// ```
#[derive(Debug)]
pub struct Through<K = Forgotten>(PhantomData<K>);

impl sealed::Sealed for Through {}
impl Children for Through {
    type Record = ();
    type Arity = Single;
    // At the origin of the node.
    const KNOWS_PLACE: bool = true;
    const LINE: Line = Line::Child;
}
impl InBox for Through {
    type Kids<'p> = Option<Kid<'p>>;
    type Data = BoxParentData;
    const PASSES_QUESTIONS_ON: bool = true;

    #[expect(private_interfaces, reason = "as in the trait")]
    fn lend<'p>(walk: &'p (dyn Walk + 'p), count: usize) -> Option<Kid<'p>> {
        (count > 0).then(|| Kid::new(walk, 0))
    }
}
impl InSliver for Through {
    const KEEPS_LAYOUT: bool = false;
}

impl sealed::Sealed for Through<Kept> {}
impl Children for Through<Kept> {
    type Record = Option<SliverLaid>;
    type Arity = Single;
    const KNOWS_PLACE: bool = true;
    const LINE: Line = Line::Child;
}
impl InSliver for Through<Kept> {
    const KEEPS_LAYOUT: bool = true;
}

// Only a type that says `Kept` carries what is kept.
const _: () = assert!(size_of::<<Through as Children>::Record>() == 0);

/// At most one child of the protocol `P`, which the node's layout lays out and places.
///
/// With [`Kept`] the node keeps where it placed the child, and its hooks read it
/// ([`LaidOutNode::child_rect`](super::LaidOutNode::child_rect)): for a box that cuts a child that
/// leaves it, or shows it through a matrix that depends on its size. Every other box keeps nothing.
#[derive(Debug)]
pub struct One<P, K = Forgotten>(PhantomData<(P, K)>);

/// The hooks of a node of [`One`] child or [`Through`] it do not ask what its layout left.
#[derive(Debug)]
#[non_exhaustive]
pub enum Forgotten {}

/// The hooks of a box of [`One`] child read where it lies, those of a box of [`Many`] whether one of
/// them leaves it, and those of a sliver [`Through`] its
/// child what it was laid out in and to.
#[derive(Debug)]
#[non_exhaustive]
pub enum Kept {}

impl<P: Protocol> sealed::Sealed for One<P, Forgotten> {}
impl<P: Protocol> Children for One<P, Forgotten> {
    type Record = ();
    type Arity = Single;
    const KNOWS_PLACE: bool = false;
    const LINE: Line = Line::Child;
}

impl<P: Protocol> sealed::Sealed for One<P, Kept> {}
impl<P: Protocol> Children for One<P, Kept> {
    type Record = ChildPlace;
    type Arity = Single;
    const KNOWS_PLACE: bool = true;
    const LINE: Line = Line::Child;
}

impl<K> InBox for One<BoxProtocol, K>
where
    Self: Children,
{
    type Kids<'p> = Option<Kid<'p>>;
    type Data = BoxParentData;
    const PASSES_QUESTIONS_ON: bool = false;

    #[expect(private_interfaces, reason = "as in the trait")]
    fn lend<'p>(walk: &'p (dyn Walk + 'p), count: usize) -> Option<Kid<'p>> {
        (count > 0).then(|| Kid::new(walk, 0))
    }
}

/// No children: a box that is only what it draws, as large as its layout says.
///
/// It is hit in its whole size until its hit hooks say otherwise.
///
/// ```
/// use flui_foundation::geometry::Size;
/// use flui_foundation::inspect::Inspect;
/// use flui_rendering::RenderResult;
/// use flui_rendering::layout::{BoxLayout, LayoutContext, Render, RenderConfig, Room};
///
/// /// As wide as it may be, and one pixel high.
/// #[derive(RenderConfig, Inspect)]
/// struct RenderRule {}
///
/// impl Render for RenderRule {
///     type Children = ();
/// }
///
/// impl BoxLayout for RenderRule {
///     fn layout(
///         &self,
///         room: Room,
///         (): (),
///         _: &mut LayoutContext<'_, Self>,
///     ) -> RenderResult<Size> {
///         Ok(Size::new(room.fill(Size::ZERO).width, 1.0))
///     }
/// }
/// ```
impl Children for () {
    type Record = ();
    type Arity = Leaf;
    const KNOWS_PLACE: bool = false;
    const LINE: Line = Line::None;
    const HIT: Hit = Hit::behind_child(HitTestBehavior::Opaque);
    const MAY_HAVE_CHILD: bool = false;
}
impl sealed::Sealed for () {}
impl InBox for () {
    type Kids<'p> = ();
    type Data = BoxParentData;
    const PASSES_QUESTIONS_ON: bool = false;

    #[expect(private_interfaces, reason = "as in the trait")]
    fn lend<'p>(_: &'p (dyn Walk + 'p), _: usize) {}
}

/// Any number of children of the protocol `P`, which the node's layout lays out and places.
///
/// They are painted in their order and hit in the reverse of it, whatever order the layout placed
/// them in. A box of them has no baseline until its [`Hooks::line`](super::Hooks::line) says whose is
/// its own.
///
/// `D` is what the parent is told of each child, by a `flui_view::ParentDataView` around it for one:
/// [`Kid::data`] lends a copy of it, and `D::default()` for a child nothing is said of.
///
/// With [`Kept`] the node remembers whether a child it shows leaves it, which its hooks read
/// ([`LaidOutNode::overflows`](super::LaidOutNode::overflows)).
///
/// ```
/// use flui_foundation::geometry::{Offset, Size};
/// use flui_foundation::inspect::Inspect;
/// use flui_rendering::RenderResult;
/// use flui_rendering::layout::{
///     BoxLayout, KidsOf, LayoutContext, Many, Render, RenderConfig, Room,
/// };
/// use flui_rendering::parent_data::StackParentData;
/// use flui_rendering::protocol::BoxProtocol;
///
/// /// As large as it may be, with each child as far from its top as the child says.
/// #[derive(RenderConfig, Inspect)]
/// struct RenderPinboard {}
///
/// impl Render for RenderPinboard {
///     type Children = Many<BoxProtocol, StackParentData>;
/// }
///
/// impl BoxLayout for RenderPinboard {
///     fn layout(
///         &self,
///         room: Room,
///         children: KidsOf<'_, Self>,
///         _: &mut LayoutContext<'_, Self>,
///     ) -> RenderResult<Size> {
///         for child in children {
///             let top = child.data().top.unwrap_or(0.0);
///             child.overlay(room.loosen(), |_| Offset::new(0.0, top))?;
///         }
///         Ok(room.fill(Size::ZERO))
///     }
/// }
/// ```
#[derive(Debug)]
pub struct Many<P, D = BoxParentData, K = Forgotten>(PhantomData<(P, D, K)>);

impl<P: Protocol, D: ParentData> sealed::Sealed for Many<P, D, Forgotten> {}
impl<P: Protocol, D: ParentData> Children for Many<P, D, Forgotten> {
    type Record = ();
    type Arity = Variable;
    const KNOWS_PLACE: bool = false;
    const LINE: Line = Line::None;
}

impl<P: Protocol, D: ParentData> sealed::Sealed for Many<P, D, Kept> {}
impl<P: Protocol, D: ParentData> Children for Many<P, D, Kept> {
    type Record = Holds;
    type Arity = Variable;
    const KNOWS_PLACE: bool = false;
    const KEEPS_PLACE: bool = true;
    const LINE: Line = Line::None;
}

impl<D: ParentData + Clone + Default, K> InBox for Many<BoxProtocol, D, K>
where
    Self: Children,
{
    type Kids<'p> = Kids<'p, D>;
    type Data = D;
    const PASSES_QUESTIONS_ON: bool = false;

    #[expect(private_interfaces, reason = "as in the trait")]
    fn lend<'p>(walk: &'p (dyn Walk + 'p), count: usize) -> Kids<'p, D> {
        Kids {
            walk,
            slots: 0..count,
            _data: PhantomData,
        }
    }
}

/// The children of a [`Many`], in their order. Each is given once.
#[derive(Debug)]
pub struct Kids<'p, D = BoxParentData> {
    walk: &'p (dyn Walk + 'p),
    slots: Range<usize>,
    _data: PhantomData<fn() -> D>,
}

impl<D> Kids<'_, D> {
    /// The child `at` places after the next one, to be asked while it stays among them: for a box that
    /// sizes all its columns before it lays out a cell, without a list of the children.
    #[must_use]
    pub fn peek(&self, at: usize) -> Option<Peek<'_, D>> {
        let slot = self.slots.clone().nth(at)?;
        Some(Peek(Kid::new(self.walk, slot)))
    }
}

/// A child that is still among the [`Kids`]: it answers questions, and is laid out once they give it.
#[derive(Debug)]
pub struct Peek<'k, D = BoxParentData>(Kid<'k, D>);

impl<'k, D> Deref for Peek<'k, D> {
    type Target = Kid<'k, D>;

    fn deref(&self) -> &Kid<'k, D> {
        &self.0
    }
}

impl<'p, D> Iterator for Kids<'p, D> {
    type Item = Kid<'p, D>;

    fn next(&mut self) -> Option<Kid<'p, D>> {
        self.slots.next().map(|slot| Kid::new(self.walk, slot))
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.slots.size_hint()
    }
}

impl<D> DoubleEndedIterator for Kids<'_, D> {
    fn next_back(&mut self) -> Option<Self::Item> {
        self.slots.next_back().map(|slot| Kid::new(self.walk, slot))
    }
}

impl<D> ExactSizeIterator for Kids<'_, D> {}

/// The kinds of children that keep where the last layout of a box placed them.
#[diagnostic::on_unimplemented(
    message = "a box of the children `{Self}` does not keep where they lie",
    note = "`One<BoxProtocol, Kept>` and `Many<BoxProtocol, _, Kept>` do"
)]
pub trait KeepsPlace: InBox {}
impl KeepsPlace for One<BoxProtocol, Kept> {}
impl<D: ParentData + Clone + Default> KeepsPlace for Many<BoxProtocol, D, Kept> {}
