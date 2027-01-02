//! Macro-generated tuple [`ViewSeq`] impls for arities `0..=16`.
//!
//! The arity cap matches Rust stdlib's standard tuple-trait cap
//! (every trait that ships impls for tuples — `Debug`, `Hash`,
//! `PartialEq`, etc. — stops at 12 or 16, with 16 being the larger
//! cap). Authors who need >16 statically-known heterogeneous
//! children fall back to the `Vec<BoxedView>` dynamic path with one
//! `.boxed()` per child; `ViewSeq`'s `on_unimplemented` note
//! directs
//! the author to this fallback.
//!
//! Tuple impls are macro-generated so the 17 arities (`()` through
//! `(A,B,…,P)`) share a single source of truth — bumping the cap
//! later is a one-line `impl_view_seq_for_tuple!` change rather
//! than a 17-line copy-paste.

use super::ViewSeq;
use super::part::{TuplePart, TuplePlace};
use crate::view::BoxedView;

// Special-cased — the macro below assumes at least one
// place, so the 0-arity case lives outside it.
impl ViewSeq for () {
    #[inline]
    fn len(&self) -> usize {
        0
    }

    #[inline]
    fn is_empty(&self) -> bool {
        true
    }

    #[inline]
    fn for_each<F: FnMut(usize, &BoxedView)>(&self, _f: F) {}

    #[inline]
    fn into_boxed_vec(self) -> Vec<BoxedView> {
        Vec::new()
    }
}

/// Emits `impl ViewSeq for (A, B, …)` for one arity, from the index and the type name of each
/// place. Every place holds a [`TuplePart`], whose children are marked with the place.
macro_rules! impl_view_seq_for_tuple {
    ($( ($idx:tt, $name:ident) ),+ $(,)?) => {
        impl<$($name: TuplePart),+> ViewSeq for ($($name,)+) {
            #[inline]
            fn len(&self) -> usize {
                0 $( + self.$idx.child_count() )+
            }

            // `__Visitor`, as the letters of a tuple of six and more take `F`.
            #[inline]
            fn for_each<__Visitor: FnMut(usize, &BoxedView)>(&self, mut visitor: __Visitor) {
                let mut index = 0;
                $(
                    self.$idx.for_each_child(|child| {
                        visitor(index, &child.at_place(TuplePlace::at($idx)));
                        index += 1;
                    });
                )+
            }

            #[inline]
            fn into_boxed_vec(self) -> Vec<BoxedView> {
                let mut children = Vec::with_capacity(self.len());
                $(
                    self.$idx
                        .into_children(|child| children.push(child.at_place(TuplePlace::at($idx))));
                )+
                children
            }
        }
    };
}

impl_view_seq_for_tuple! { (0, A) }
impl_view_seq_for_tuple! { (0, A), (1, B) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H), (8, I) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H), (8, I), (9, J) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H), (8, I), (9, J), (10, K) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H), (8, I), (9, J), (10, K), (11, L) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H), (8, I), (9, J), (10, K), (11, L), (12, M) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H), (8, I), (9, J), (10, K), (11, L), (12, M), (13, N) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H), (8, I), (9, J), (10, K), (11, L), (12, M), (13, N), (14, O) }
impl_view_seq_for_tuple! { (0, A), (1, B), (2, C), (3, D), (4, E), (5, F), (6, G), (7, H), (8, I), (9, J), (10, K), (11, L), (12, M), (13, N), (14, O), (15, P) }
