//! What stands at one place of a tuple of children, and the mark that place leaves on a child.

use std::any::TypeId;
use std::hash::{DefaultHasher, Hash, Hasher};

use crate::view::{BoxedView, View};

/// The place of a tuple of children that a child came from.
///
/// It names a keyless child among its siblings where the index cannot: an `Option` or a `Vec` in
/// the tuple moves the index of everything after it, and leaves every place as it was. A child
/// that came from no tuple has [`TuplePlace::NONE`], and is matched by its index alone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TuplePlace(u8);

impl TuplePlace {
    /// The place of a child that stands in no tuple.
    pub(crate) const NONE: Self = Self(0);

    /// How many bits a place takes: a tuple has at most 16 places.
    pub(crate) const BITS: u32 = 5;

    /// The place at `index` of the tuple.
    pub(crate) const fn at(index: u8) -> Self {
        assert!(index < 16, "BUG: a tuple of children has at most 16 places");
        Self(index + 1)
    }

    pub(crate) const fn to_bits(self) -> u32 {
        self.0 as u32
    }

    pub(crate) const fn from_bits(bits: u32) -> Self {
        Self((bits & ((1 << Self::BITS) - 1)) as u8)
    }

    /// The hash under which a keyless child of `view_type` at this place is looked up, or `None`
    /// where the child stands in no tuple.
    pub(crate) fn child_hash(self, view_type: TypeId) -> Option<u64> {
        if self == Self::NONE {
            return None;
        }
        let mut hasher = DefaultHasher::new();
        (self.0, view_type).hash(&mut hasher);
        Some(hasher.finish())
    }
}

/// What one place of a tuple of children may hold: a view, or a run of views whose length changes
/// from build to build.
///
/// - a view: one child;
/// - `Option` of a view or of a list: there while it is `Some`;
/// - `Vec<V>` and `[V; N]`: a list of children.
///
/// ```rust,ignore
/// Column::new((
///     Header::new(),
///     error.map(|error| Banner::new(error)),
///     rows.iter().map(Row::new).collect::<Vec<_>>(),
///     Footer::new(),
/// ))
/// ```
///
/// A child keeps its state while its place in the tuple holds it, whatever the other places come
/// to hold. Within a list children without a key are matched in order; a list whose items move
/// gives each of them a key, unlike those of its siblings in the same tuple. A list that builds its
/// rows as they scroll in (`ListView`, `GridView`) matches rows without a key by their index, so there
/// a row that keeps state has a key.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a child, nor a run of children",
    label = "a place among children holds a view, an `Option`, a `Vec` or an array of views",
    note = "where a branch picks one of two types, give both arms one type with `.boxed()`"
)]
pub trait TuplePart: Clone {
    /// How many children stand at this place now.
    #[doc(hidden)]
    fn child_count(&self) -> usize;

    /// Hands each child on, shared where it already is a [`BoxedView`].
    #[doc(hidden)]
    fn for_each_child<F: FnMut(BoxedView)>(&self, f: F);

    /// Hands each child on and consumes the part.
    #[doc(hidden)]
    fn into_children<F: FnMut(BoxedView)>(self, f: F);
}

impl<V: View + Clone> TuplePart for V {
    #[inline]
    fn child_count(&self) -> usize {
        1
    }

    #[inline]
    fn for_each_child<F: FnMut(BoxedView)>(&self, mut f: F) {
        f(BoxedView::new(self.clone()));
    }

    #[inline]
    fn into_children<F: FnMut(BoxedView)>(self, mut f: F) {
        f(BoxedView::new(self));
    }
}

impl<P: TuplePart> TuplePart for Option<P> {
    #[inline]
    fn child_count(&self) -> usize {
        self.as_ref().map_or(0, P::child_count)
    }

    #[inline]
    fn for_each_child<F: FnMut(BoxedView)>(&self, f: F) {
        if let Some(part) = self {
            part.for_each_child(f);
        }
    }

    #[inline]
    fn into_children<F: FnMut(BoxedView)>(self, f: F) {
        if let Some(part) = self {
            part.into_children(f);
        }
    }
}

/// The lists of views differ only in the type that holds them.
macro_rules! impl_tuple_part_for_list {
    ($(<$view:ident $(, const $len:ident: usize)?> $run:ty;)*) => {$(
        impl<$view: View + Clone $(, const $len: usize)?> TuplePart for $run {
            #[inline]
            fn child_count(&self) -> usize {
                self.iter().len()
            }

            #[inline]
            fn for_each_child<F: FnMut(BoxedView)>(&self, f: F) {
                self.iter().cloned().map(BoxedView::new).for_each(f);
            }

            #[inline]
            fn into_children<F: FnMut(BoxedView)>(self, f: F) {
                self.into_iter().map(BoxedView::new).for_each(f);
            }
        }
    )*};
}

impl_tuple_part_for_list! {
    <V> Vec<V>;
    <V, const N: usize> [V; N];
}
