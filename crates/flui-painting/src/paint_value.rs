//! [`PaintValue`]: a value a render object paints, fixed by its view or read
//! at paint from a [`PaintSource`] its owner writes (ADR-0423 §1, §3).
//!
//! What runs at paint is this module's: a copy of the source's record out
//! of its `Cell` and a read of one of its tuple fields. The record is
//! `Copy`, so the copy runs no code of the owner, and a field is a
//! [`RecordField`] index whose [`PaintField`] impls are sealed here, so no
//! application code runs at paint whatever source a value reads.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::ops::Deref;
use std::rc::Rc;

use flui_foundation::{Hosted, Listenable};

/// The record a control paints and the state its owner keeps to resolve it,
/// shared through one `Rc` with the listener list that tells its readers.
///
/// Every value one owner paints is a field of the record `R`, a tuple of
/// `Copy` values, so a render object that reads several of them subscribes
/// once. The owner keeps whatever else it resolves from in `O`, in the same
/// allocation; a reader reaches only the record.
///
/// ```
/// use std::rc::Rc;
///
/// use flui_painting::{RecordField, PaintRecord, PaintValue};
///
/// /// The fill and the shadow a control paints.
/// let source = PaintRecord::source((1.0_f64, 0.0_f64), ());
/// let fill = PaintValue::live(Rc::clone(&source), RecordField::<0>);
/// source.replace_record((3.0, 0.0));
/// source.notify();
/// assert_eq!(fill.get(), 3.0);
/// ```
pub type PaintSource<R, O = ()> = Hosted<PaintRecord<R, O>>;

/// The value a [`PaintSource`] holds: the record its readers paint, in a
/// `Cell`, beside the owner's own state, which it dereferences to.
pub struct PaintRecord<R, O = ()> {
    record: Cell<R>,
    owner: O,
}

impl<R: Copy + 'static, O: 'static> PaintRecord<R, O> {
    /// A source painting `record` until its owner replaces it, beside
    /// `owner`.
    pub fn source(record: R, owner: O) -> Rc<PaintSource<R, O>> {
        Hosted::new(Self {
            record: Cell::new(record),
            owner,
        })
    }
}

impl<R: Copy, O> PaintRecord<R, O> {
    /// The record as last stored.
    #[must_use]
    #[inline]
    pub fn record(&self) -> R {
        self.record.get()
    }

    /// Stores `record` and returns the one it replaced. The owner notifies
    /// the source's readers after the store (ADR-0287 §1), when a field
    /// changed.
    pub fn replace_record(&self, record: R) -> R {
        self.record.replace(record)
    }
}

impl<R, O> Deref for PaintRecord<R, O> {
    type Target = O;

    fn deref(&self) -> &O {
        &self.owner
    }
}

impl<R: Copy + fmt::Debug, O> fmt::Debug for PaintRecord<R, O> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PaintRecord")
            .field("record", &self.record.get())
            .finish_non_exhaustive()
    }
}

/// The field at index `I` of a [`PaintRecord`]'s tuple, as a
/// [`PaintValue::live`] reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "the name of a field of a record, with no state"
)]
pub struct RecordField<const I: usize>;

mod sealed {
    /// Implemented only in this module: a field read is a tuple index.
    pub trait Sealed<R> {}
}

/// How a [`RecordField`] reads a record of type `R`: the tuple's field at the
/// field's index. Sealed: its impls are this crate's, for tuples of up to
/// eight `Copy` values, so reading a value at paint runs no code of the
/// value's owner.
pub trait PaintField<R>: sealed::Sealed<R> + 'static {
    /// The field's type.
    type Value: Copy;

    /// The field of `record`.
    fn read(record: &R) -> Self::Value;
}

/// The [`PaintField`] impls of one tuple type: `[A, B]` names its type
/// parameters, and each `index => type` pair one of its fields.
macro_rules! tuple_fields {
    ($params:tt $record:ty: $($index:tt => $value:ident),+) => {
        $(tuple_field!($params $record, $index, $value);)+
    };
}

macro_rules! tuple_field {
    ([$($param:ident),+] $record:ty, $index:tt, $value:ident) => {
        impl<$($param: Copy + 'static),+> sealed::Sealed<$record> for RecordField<$index> {}

        impl<$($param: Copy + 'static),+> PaintField<$record> for RecordField<$index> {
            type Value = $value;

            #[inline]
            fn read(record: &$record) -> $value {
                record.$index
            }
        }
    };
}

tuple_fields!([A] (A,): 0 => A);
tuple_fields!([A, B] (A, B): 0 => A, 1 => B);
tuple_fields!([A, B, C] (A, B, C): 0 => A, 1 => B, 2 => C);
tuple_fields!([A, B, C, D] (A, B, C, D): 0 => A, 1 => B, 2 => C, 3 => D);
tuple_fields!([A, B, C, D, E] (A, B, C, D, E): 0 => A, 1 => B, 2 => C, 3 => D, 4 => E);
tuple_fields!(
    [A, B, C, D, E, F] (A, B, C, D, E, F): 0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F
);
tuple_fields!(
    [A, B, C, D, E, F, G] (A, B, C, D, E, F, G):
    0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F, 6 => G
);
tuple_fields!(
    [A, B, C, D, E, F, G, H] (A, B, C, D, E, F, G, H):
    0 => A, 1 => B, 2 => C, 3 => D, 4 => E, 5 => F, 6 => G, 7 => H
);

/// A value a render object reads when it paints: fixed when its view is
/// built, or read from its owner's [`PaintSource`], which the owner writes
/// between builds.
///
/// A render object that takes one subscribes the source of a
/// [`Live`](Self::Live) value while it is attached and repaints when the
/// source notifies, so the owner changes what is painted without a build.
/// Values that read one source share its subscription. Reading a live value
/// copies the source's record and takes one of its fields; no code of the
/// owner runs.
///
/// ```
/// use flui_painting::PaintValue;
///
/// let fixed = PaintValue::from(2.0_f64);
/// assert_eq!(fixed.get(), 2.0);
/// ```
#[derive(Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a painted value is fixed or read from a source; a render object matches both (ADR-0423 §3)"
)]
pub enum PaintValue<T> {
    /// A value set by the view, replaced only by another build.
    Fixed(T),
    /// A value read from a source at each paint.
    Live(LiveValue<T>),
}

/// A [`PaintValue::Live`] value: a source and the field read from it, made
/// by [`PaintValue::live`].
pub struct LiveValue<T> {
    source: Rc<dyn LiveSource>,
    read: fn(&dyn LiveSource) -> T,
}

/// A source as a live value holds it: listened to while the value is
/// painted, and read through its field's type.
trait LiveSource: Listenable + Any {}

impl<S: Listenable + Any> LiveSource for S {}

/// Reads field `F` of the record `source` holds, which [`PaintValue::live`]
/// made from an `Rc<PaintSource<R, O>>`.
#[expect(
    clippy::expect_used,
    reason = "`PaintValue::live` pairs this function with an `Rc<PaintSource<R, O>>` and nothing else builds a `LiveValue`, so the downcast always finds its type"
)]
fn read_field<R, O, F>(source: &dyn LiveSource) -> F::Value
where
    R: Copy + 'static,
    O: 'static,
    F: PaintField<R>,
{
    let source: &dyn Any = source;
    let source = source
        .downcast_ref::<PaintSource<R, O>>()
        .expect("BUG: a live value reads the source it was made with");
    F::read(&source.record())
}

impl<T> Clone for LiveValue<T> {
    fn clone(&self) -> Self {
        Self {
            source: Rc::clone(&self.source),
            read: self.read,
        }
    }
}

impl<T> LiveValue<T> {
    /// The value to paint now, read from the source.
    #[must_use]
    #[inline]
    pub fn get(&self) -> T {
        (self.read)(&*self.source)
    }

    /// The source to subscribe to while the value is painted.
    #[must_use]
    pub fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::clone(&self.source) as Rc<dyn Listenable>
    }

    /// Whether `other` reads the same field of the same source, compared by its
    /// `Rc`.
    ///
    /// A field compared by its reading function may compare unequal to
    /// itself when the compiler made two copies of the function; that costs
    /// a repaint, and where each value is subscribed apart a subscription.
    #[must_use]
    pub fn reads_alike(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.source, &other.source) && std::ptr::fn_addr_eq(self.read, other.read)
    }
}

/// Two live values are equal when they [read alike](LiveValue::reads_alike), whatever they hold now.
impl<T> PartialEq for LiveValue<T> {
    fn eq(&self, other: &Self) -> bool {
        self.reads_alike(other)
    }
}

impl<T: Copy + 'static> PaintValue<T> {
    /// The field `field` of `source`'s record, read at each paint.
    #[must_use]
    pub fn live<const I: usize, R, O>(source: Rc<PaintSource<R, O>>, _field: RecordField<I>) -> Self
    where
        R: Copy + 'static,
        O: 'static,
        RecordField<I>: PaintField<R, Value = T>,
    {
        Self::Live(LiveValue {
            source,
            read: read_field::<R, O, RecordField<I>>,
        })
    }
}

impl<T> PaintValue<T> {
    /// The source to subscribe to while attached, for a [`Live`](Self::Live)
    /// value. Values whose sources are the same `Rc`
    /// ([`Rc::ptr_eq`]) read one source.
    #[must_use]
    pub fn listenable(&self) -> Option<Rc<dyn Listenable>> {
        match self {
            Self::Fixed(_) => None,
            Self::Live(live) => Some(live.listenable()),
        }
    }
}

impl<T: Copy + PartialEq> PaintValue<T> {
    /// The value to paint now: the fixed value, or the one read from the
    /// source.
    #[must_use]
    #[inline]
    pub fn get(&self) -> T {
        match self {
            Self::Fixed(value) => *value,
            Self::Live(live) => live.get(),
        }
    }

    /// Whether `other` paints the same: an equal fixed value, or the same
    /// field of the same source, compared by its `Rc`.
    ///
    /// A field compared by its reading function may compare unequal to
    /// itself when the compiler made two copies of the function; that costs
    /// a repaint and no subscription, since the source is the same.
    #[must_use]
    pub fn paints_alike(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Fixed(a), Self::Fixed(b)) => a == b,
            (Self::Live(a), Self::Live(b)) => a.reads_alike(b),
            _ => false,
        }
    }
}

impl<T: Copy + PartialEq + fmt::Debug> fmt::Debug for PaintValue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Fixed(value) => f.debug_tuple("Fixed").field(value).finish(),
            Self::Live(_) => f.debug_tuple("Live").field(&self.get()).finish(),
        }
    }
}

impl<T> fmt::Debug for LiveValue<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LiveValue").finish_non_exhaustive()
    }
}

impl<T> From<T> for PaintValue<T> {
    fn from(value: T) -> Self {
        Self::Fixed(value)
    }
}
