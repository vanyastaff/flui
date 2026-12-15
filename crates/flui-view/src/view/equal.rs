//! Whether a derived view equals the one its element holds.
//!
//! `#[derive(StatelessView)]` and `#[derive(StatefulView)]` write
//! [`View::should_skip_rebuild`](crate::View::should_skip_rebuild) in two steps (ADR-0448):
//!
//! 1. `(&Pair(self, prev)).whole()`, with [`ByPartialEq`] and [`Uncompared`] in scope. Method
//!    lookup tries [`ByPartialEq`] first, which takes the pair by reference, and reaches
//!    [`Uncompared`], which takes a reference to that reference, only for a type without
//!    `PartialEq`. A view's own `PartialEq` is the author's statement and decides alone.
//! 2. Without one, each field is compared by `(&&Field(&self.f, &prev.f)).same()`, with
//!    [`ByViewValue`] and [`Opaque`] in scope. Lookup finds a [`ViewValue`] field first and
//!    answers `None` for any other, which makes the view rebuild. The view skips only when every
//!    field answers `Some(true)`. A `Copy + PartialEq` type is not trusted on its own: a
//!    `&Cell<T>` is both, and its `PartialEq` reads the cell.
//!
//! So `View` carries no bound, and a field type the comparison cannot trust (a shared cell, a
//! closure, a child view) takes the rebuild instead of a guess.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// A value two views can compare to decide that the second builds what the first built.
///
/// An implementation compares by value and the value has no interior mutability: two values
/// that compare equal stay equal, so a view holding one builds the same subtree from either
/// (ADR-0448). `Rc` and `Arc` compare by pointer, so the comparison costs no more than handing
/// the value on did; an owned collection compares element by element, which costs a tenth to a
/// quarter of building it (ADR-0448 §3).
///
/// `#[derive(ViewValue)]` implements it for a struct or enum whose every field is `ViewValue`,
/// so a type that holds a `RefCell`, a `Cell`, a lock or a closure does not compile with it.
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a `ViewValue`: two of its values are not known to build the same view",
    label = "compared by value here",
    note = "derive `ViewValue` for a type whose fields compare by value; a cell, a lock or a closure never does (ADR-0448)"
)]
pub trait ViewValue {
    /// Whether `self` and `other` are the same value for a view that holds them.
    fn same(&self, other: &Self) -> bool;
}

macro_rules! by_partial_eq {
    ($($ty:ty),* $(,)?) => {
        $(
            impl ViewValue for $ty {
                #[inline]
                fn same(&self, other: &Self) -> bool {
                    self == other
                }
            }
        )*
    };
}

by_partial_eq!(
    (),
    bool,
    char,
    u8,
    u16,
    u32,
    u64,
    u128,
    usize,
    i8,
    i16,
    i32,
    i64,
    i128,
    isize,
    f32,
    f64,
    str,
    String,
    Duration,
    flui_foundation::geometry::Axis,
    flui_foundation::geometry::RRect,
    flui_painting::Alignment,
    flui_painting::styling::Color,
);

/// The geometry values a view holds most, in every coordinate space they take.
macro_rules! by_partial_eq_in_space {
    ($($ty:ident),* $(,)?) => {
        $(
            impl<T: flui_foundation::geometry::CoordinateSpace> ViewValue
                for flui_foundation::geometry::$ty<T>
            where
                Self: PartialEq,
            {
                #[inline]
                fn same(&self, other: &Self) -> bool {
                    self == other
                }
            }
        )*
    };
}

by_partial_eq_in_space!(Offset, Point, Rect, Size, Radius);

impl<T: ViewValue> ViewValue for flui_foundation::geometry::Edges<T> {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        self.top.same(&other.top)
            && self.right.same(&other.right)
            && self.bottom.same(&other.bottom)
            && self.left.same(&other.left)
    }
}

impl<T: ViewValue + ?Sized> ViewValue for &T {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        T::same(self, other)
    }
}

impl<T: ViewValue + ?Sized> ViewValue for Box<T> {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        T::same(self, other)
    }
}

/// One allocation handed on: the same pointer is the same value, and two allocations are two
/// values, whatever they hold.
impl<T: ViewValue + ?Sized> ViewValue for Rc<T> {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(self, other)
    }
}

/// As for [`Rc`]: compared by pointer.
impl<T: ViewValue + ?Sized> ViewValue for Arc<T> {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(self, other)
    }
}

impl<T: ViewValue> ViewValue for [T] {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().zip(other).all(|(a, b)| a.same(b))
    }
}

impl<T: ViewValue, const N: usize> ViewValue for [T; N] {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        self.as_slice().same(other.as_slice())
    }
}

impl<T: ViewValue> ViewValue for Vec<T> {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        self.as_slice().same(other.as_slice())
    }
}

impl<T: ViewValue> ViewValue for Option<T> {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        match (self, other) {
            (Some(a), Some(b)) => a.same(b),
            (None, None) => true,
            _ => false,
        }
    }
}

macro_rules! tuple {
    ($($name:ident $index:tt),+) => {
        impl<$($name: ViewValue),+> ViewValue for ($($name,)+) {
            #[inline]
            fn same(&self, other: &Self) -> bool {
                $(self.$index.same(&other.$index))&&+
            }
        }
    };
}

tuple!(A 0);
tuple!(A 0, B 1);
tuple!(A 0, B 1, C 2);
tuple!(A 0, B 1, C 2, D 3);

/// A signal is the same signal by its slot; what it holds is read through the context, which
/// rebuilds its readers on a write.
impl<T: 'static> ViewValue for crate::Signal<T> {
    #[inline]
    fn same(&self, other: &Self) -> bool {
        self == other
    }
}

impl<T> ViewValue for flui_foundation::ValueKey<T>
where
    T: ViewValue + Clone + std::hash::Hash + Eq + 'static,
{
    #[inline]
    fn same(&self, other: &Self) -> bool {
        self.value().same(other.value())
    }
}

/// The offered view and the held one.
#[derive(Debug)]
pub struct Pair<'a, V>(pub &'a V, pub &'a V);

/// A view type with `PartialEq`: its comparison decides.
pub trait ByPartialEq {
    /// `Some` with whether the two views are equal.
    fn whole(&self) -> Option<bool>;
}

impl<V: PartialEq> ByPartialEq for Pair<'_, V> {
    #[inline]
    fn whole(&self) -> Option<bool> {
        Some(self.0 == self.1)
    }
}

/// A view type without `PartialEq`: its fields decide.
pub trait Uncompared {
    /// `None`: the type states no comparison of its own.
    fn whole(&self) -> Option<bool>;
}

impl<V> Uncompared for &Pair<'_, V> {
    #[inline]
    fn whole(&self) -> Option<bool> {
        None
    }
}

/// One field of the offered view and the same field of the held one.
#[derive(Debug)]
pub struct Field<'a, T: ?Sized>(pub &'a T, pub &'a T);

/// A [`ViewValue`] field, found first.
pub trait ByViewValue {
    /// `Some` with whether the two values are the same.
    fn same(&self) -> Option<bool>;
}

impl<T: ViewValue + ?Sized> ByViewValue for &Field<'_, T> {
    #[inline]
    fn same(&self) -> Option<bool> {
        Some(self.0.same(self.1))
    }
}

/// Any other field: nothing says two of its values build the same view.
pub trait Opaque {
    /// `None`: the view rebuilds.
    fn same(&self) -> Option<bool>;
}

impl<T: ?Sized> Opaque for Field<'_, T> {
    #[inline]
    fn same(&self) -> Option<bool> {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Duration;

    use flui_foundation::ValueKey;
    use flui_foundation::geometry::{Axis, EdgeInsets, Offset, RRect, Radius, Rect, Size};
    use flui_painting::Alignment;
    use flui_painting::styling::Color;

    use super::{
        ByPartialEq as _, ByViewValue as _, Field, Opaque as _, Pair, Uncompared as _, ViewValue,
    };

    #[derive(PartialEq)]
    struct Compared(u8);
    struct Opaque;

    #[derive(Clone, Copy, PartialEq)]
    struct Point {
        x: f32,
    }

    #[test]
    #[expect(
        clippy::needless_borrow,
        reason = "the borrow is the lookup the derives write"
    )]
    fn a_pair_compares_by_partial_eq_only_where_the_type_has_it() {
        assert_eq!((&Pair(&Compared(1), &Compared(1))).whole(), Some(true));
        assert_eq!((&Pair(&Compared(1), &Compared(2))).whole(), Some(false));
        assert_eq!((&Pair(&Opaque, &Opaque)).whole(), None);
    }

    /// Each kind of field and what the lookup the derives write answers for two equal values.
    #[test]
    #[expect(
        clippy::needless_borrow,
        reason = "the borrow is the lookup the derives write"
    )]
    fn a_field_compares_by_its_type() {
        let shared: Rc<[u32]> = Rc::from([1, 2, 3]);
        let cell = Rc::new(RefCell::new(1_u8));
        let callback: Rc<dyn Fn()> = Rc::new(|| {});
        let rows = vec![String::from("a"), String::from("b")];

        assert_eq!((&&Field(&7_u32, &7)).same(), Some(true), "a primitive");
        assert_eq!((&&Field(&7_u32, &8)).same(), Some(false));
        assert_eq!(
            (&&Field(&rows, &rows.clone())).same(),
            Some(true),
            "an owned Vec"
        );
        assert_eq!(
            (&&Field(&rows, &vec![String::from("a")])).same(),
            Some(false)
        );
        assert_eq!(
            (&&Field(&shared, &Rc::clone(&shared))).same(),
            Some(true),
            "one Rc handed on"
        );
        assert_eq!(
            (&&Field(&shared, &Rc::from([1, 2, 3]))).same(),
            Some(false),
            "two Rcs are two values"
        );
        assert_eq!(
            (&&Field(&Point { x: 1.0 }, &Point { x: 1.0 })).same(),
            None,
            "a Copy + PartialEq type of the application that does not derive ViewValue"
        );
        let leaked: &'static Cell<u8> = Box::leak(Box::new(Cell::new(1)));
        assert_eq!(
            (&&Field(&leaked, &leaked)).same(),
            None,
            "a reference to a cell is Copy + PartialEq and still never trusted"
        );
        assert_eq!((&&Field(&None::<u8>, &None)).same(), Some(true));
        assert_eq!((&&Field(&None, &Some(1_u8))).same(), Some(false));
        assert_eq!((&&Field(&Some(1_u8), &None)).same(), Some(false));
        assert_eq!((&&Field(&(1_u8, "a"), &(1, "a"))).same(), Some(true));
        assert_eq!((&&Field(&(1_u8, "a"), &(1, "b"))).same(), Some(false));
        assert_eq!((&&Field(&(1_u8, "a"), &(2, "a"))).same(), Some(false));
        assert_eq!((&&Field(&[1_u8, 2], &[1, 2])).same(), Some(true));
        assert_eq!((&&Field(&[1_u8, 2], &[1, 3])).same(), Some(false));
        assert_eq!((&&Field(&Box::new(1_u8), &Box::new(1))).same(), Some(true));
        assert_eq!((&&Field(&Box::new(1_u8), &Box::new(2))).same(), Some(false));
        let arc: Arc<str> = Arc::from("a");
        assert_eq!((&&Field(&arc, &Arc::clone(&arc))).same(), Some(true));
        assert_eq!(
            (&&Field(&arc, &Arc::from("a"))).same(),
            Some(false),
            "two Arcs are two values"
        );
        assert_eq!(
            (&&Field(&ValueKey::new(1_u32), &ValueKey::new(1))).same(),
            Some(true)
        );
        assert_eq!(
            (&&Field(&ValueKey::new(1_u32), &ValueKey::new(2))).same(),
            Some(false)
        );
        let second = Duration::from_secs(1);
        assert_eq!((&&Field(&second, &second)).same(), Some(true));
        assert_eq!((&&Field(&Color::RED, &Color::RED)).same(), Some(true));
        assert_eq!((&&Field(&Color::RED, &Color::BLUE)).same(), Some(false));
        let inset = EdgeInsets::all(8.0);
        assert_eq!((&&Field(&inset, &EdgeInsets::all(8.0))).same(), Some(true));
        assert_eq!((&&Field(&inset, &EdgeInsets::all(4.0))).same(), Some(false));
        for side in 0..4 {
            let mut other = inset;
            *[
                &mut other.top,
                &mut other.right,
                &mut other.bottom,
                &mut other.left,
            ][side] = 4.0;
            assert_eq!(
                (&&Field(&inset, &other)).same(),
                Some(false),
                "an inset that differs on side {side} alone"
            );
        }
        assert_eq!((&&Field(&Some(1_u8), &Some(2))).same(), Some(false));
        let size: Size = Size::new(1.0, 2.0);
        assert_eq!((&&Field(&size, &Size::new(1.0, 2.0))).same(), Some(true));
        assert_eq!((&&Field(&size, &Size::new(2.0, 2.0))).same(), Some(false));
        assert_eq!(
            (&&Field(&Axis::Vertical, &Axis::Vertical)).same(),
            Some(true)
        );
        assert_eq!(
            (&&Field(&Axis::Vertical, &Axis::Horizontal)).same(),
            Some(false)
        );
        assert_eq!(
            (&&Field(&Alignment::TOP_LEFT, &Alignment::TOP_LEFT)).same(),
            Some(true)
        );
        assert_eq!(
            (&&Field(&Alignment::TOP_LEFT, &Alignment::CENTER_LEFT)).same(),
            Some(false)
        );
        let graph = crate::reactive::Reactive::new();
        let tone = graph.signal(1_u8);
        assert_eq!(
            (&&Field(&tone, &tone)).same(),
            Some(true),
            "one signal handed on"
        );
        assert_eq!(
            (&&Field(&tone, &graph.signal(1_u8))).same(),
            Some(false),
            "two signals holding equal values are two slots"
        );
        fn is_view_value<T: ViewValue + ?Sized>() {}
        is_view_value::<flui_foundation::geometry::Point>();
        is_view_value::<Rect>();
        is_view_value::<Radius>();
        is_view_value::<RRect>();
        let at: Offset = Offset::new(1.0, 2.0);
        assert_eq!((&&Field(&at, &Offset::new(1.0, 2.0))).same(), Some(true));
        assert_eq!((&&Field(&at, &Offset::new(1.0, 3.0))).same(), Some(false));
        assert_eq!(
            (&&Field(&Some(String::from("a")), &Some(String::from("a")))).same(),
            Some(true)
        );
        assert_eq!(
            (&&Field(&cell, &Rc::clone(&cell))).same(),
            None,
            "a shared cell is never trusted"
        );
        assert_eq!(
            (&&Field(&Cell::new(1_u8), &Cell::new(1_u8))).same(),
            None,
            "a cell held by value is not Copy"
        );
        assert_eq!(
            (&&Field(&callback, &Rc::clone(&callback))).same(),
            None,
            "a closure"
        );
    }

    #[test]
    fn a_float_compares_as_partial_eq_does() {
        assert!(0.0_f64.same(&-0.0));
        assert!(!f64::NAN.same(&f64::NAN));
    }
}
