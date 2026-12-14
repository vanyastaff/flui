//! [`PaintValue`]: a value a render object paints, fixed by its view or read
//! at paint from a source its owner writes (ADR-0423 §1, §3).

use std::any::Any;
use std::fmt;
use std::rc::Rc;

use flui_foundation::Listenable;

/// One value a render object can read at paint from its owner's source: the
/// source's type, and how the value is read from it.
///
/// A source holds every value one owner paints behind one notifier, so a
/// render object that reads several of them subscribes once, and a source
/// may paint any number of values of one type. A source that holds its
/// listener list in a [`HostedNotifier`](flui_foundation::HostedNotifier)
/// is one allocation with its listeners. The field is a type rather
/// than a closure, so a [`PaintValue`] that reads it is two pointers and asks
/// the heap for nothing.
///
/// ```
/// use std::{cell::Cell, rc::Rc};
///
/// use flui_foundation::{
///     HostedNotifier, Listenable, ListenerCallback, ListenerObserver, NotifierHost, Subscription,
/// };
/// use flui_painting::{PaintField, PaintValue};
///
/// /// The fill and the shadow a control paints, written as one record
/// /// beside the notifier that tells its readers.
/// #[derive(Clone, Copy, PartialEq)]
/// struct Painted {
///     fill: f64,
///     shadow: f64,
/// }
///
/// struct Control {
///     notifier: HostedNotifier,
///     painted: Cell<Painted>,
/// }
///
/// impl NotifierHost for Control {
///     fn notifier(&self) -> &HostedNotifier {
///         &self.notifier
///     }
/// }
///
/// impl Listenable for Control {
///     fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
///         self.notifier.listen_with_recovery(relay)
///     }
///     fn listen(&self, listener: ListenerCallback) -> Subscription {
///         self.notifier.listen(listener)
///     }
/// }
///
/// struct Fill;
/// impl PaintField<f64> for Fill {
///     type Source = Control;
///     fn read(source: &Control) -> f64 {
///         source.painted.get().fill
///     }
/// }
///
/// let control = HostedNotifier::host(|notifier| Control {
///     notifier,
///     painted: Cell::new(Painted { fill: 1.0, shadow: 0.0 }),
/// });
/// let fill = PaintValue::live::<Fill>(Rc::clone(&control));
/// control.painted.set(Painted { fill: 3.0, shadow: 0.0 });
/// control.notifier.notify();
/// assert_eq!(fill.get(), 3.0);
/// ```
pub trait PaintField<T>: 'static {
    /// What the value is read from: it notifies its listeners when the value
    /// may have changed.
    type Source: Listenable + 'static;

    /// The value to paint now. It runs at paint, so it reads what the owner
    /// stored and runs no application code.
    fn read(source: &Self::Source) -> T;
}

/// A value a render object reads when it paints: fixed when its view is
/// built, or read from its owner's source, which the owner writes between
/// builds.
///
/// A render object that takes one subscribes the source of a
/// [`Live`](Self::Live) value while it is attached and repaints when the
/// source notifies, so the owner changes what is painted without a build.
/// Values that read one source share its subscription. No code of the owner
/// runs at paint but the field's [`read`](PaintField::read).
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

/// Reads `F` from `source`, which [`PaintValue::live`] made from an
/// `Rc<F::Source>`.
#[expect(
    clippy::expect_used,
    reason = "`PaintValue::live` pairs this function with an `Rc<F::Source>` and nothing else builds a `LiveValue`, so the downcast always finds its type"
)]
fn read_field<T, F: PaintField<T>>(source: &dyn LiveSource) -> T {
    let source: &dyn Any = source;
    F::read(
        source
            .downcast_ref::<F::Source>()
            .expect("BUG: a live value reads the source it was made with"),
    )
}

impl<T> Clone for LiveValue<T> {
    fn clone(&self) -> Self {
        Self {
            source: Rc::clone(&self.source),
            read: self.read,
        }
    }
}

impl<T> PaintValue<T> {
    /// The field `F` read from `source` at each paint.
    #[must_use]
    pub fn live<F: PaintField<T>>(source: Rc<F::Source>) -> Self {
        Self::Live(LiveValue {
            source,
            read: read_field::<T, F>,
        })
    }

    /// The source to subscribe to while attached, for a [`Live`](Self::Live)
    /// value. Values whose sources are the same `Rc`
    /// ([`Rc::ptr_eq`]) read one source.
    #[must_use]
    pub fn listenable(&self) -> Option<Rc<dyn Listenable>> {
        match self {
            Self::Fixed(_) => None,
            Self::Live(live) => Some(Rc::clone(&live.source) as Rc<dyn Listenable>),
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
            Self::Live(live) => (live.read)(&*live.source),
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
            (Self::Live(a), Self::Live(b)) => {
                Rc::ptr_eq(&a.source, &b.source) && std::ptr::fn_addr_eq(a.read, b.read)
            }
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
