//! [`PaintValue`]: a value a render object paints, fixed by its view or read
//! from a cell its owner writes (ADR-0423 §3).

use std::rc::Rc;

use flui_foundation::{Listenable, NotifyingCell};

/// A value a render object reads when it paints: fixed when its view is
/// built, or read from a [`NotifyingCell`] whose owner writes it between
/// builds.
///
/// A render object that takes one subscribes a [`Live`](Self::Live) cell
/// while it is attached and repaints when the cell notifies, so the owner
/// changes what is painted without a build. No code of the owner runs at
/// paint: the render object reads the stored value.
///
/// ```
/// use std::rc::Rc;
///
/// use flui_foundation::NotifyingCell;
/// use flui_painting::PaintValue;
///
/// let fixed = PaintValue::from(2.0_f64);
/// assert_eq!(fixed.get(), 2.0);
///
/// let cell = Rc::new(NotifyingCell::new(1.0_f64));
/// let live = PaintValue::Live(Rc::clone(&cell));
/// cell.set(3.0);
/// assert_eq!(live.get(), 3.0);
/// ```
#[derive(Clone)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a painted value is fixed or read from a cell; a render object matches both (ADR-0423 §3)"
)]
pub enum PaintValue<T> {
    /// A value set by the view, replaced only by another build.
    Fixed(T),
    /// A value read from the cell at each paint.
    Live(Rc<NotifyingCell<T>>),
}

impl<T: Copy + PartialEq> PaintValue<T> {
    /// The value to paint now: the fixed value, or the cell's.
    #[must_use]
    #[inline]
    pub fn get(&self) -> T {
        match self {
            Self::Fixed(value) => *value,
            Self::Live(cell) => cell.get(),
        }
    }

    /// Whether `other` paints from the same source: an equal fixed value, or
    /// the same cell, compared by its `Rc`.
    #[must_use]
    pub fn same_source(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Fixed(a), Self::Fixed(b)) => a == b,
            (Self::Live(a), Self::Live(b)) => Rc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl<T: 'static> PaintValue<T> {
    /// The cell to subscribe to while attached, for a [`Live`](Self::Live)
    /// value.
    #[must_use]
    pub fn listenable(&self) -> Option<Rc<dyn Listenable>> {
        match self {
            Self::Fixed(_) => None,
            Self::Live(cell) => Some(Rc::clone(cell) as Rc<dyn Listenable>),
        }
    }
}

impl<T: Copy + std::fmt::Debug> std::fmt::Debug for PaintValue<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Fixed(value) => f.debug_tuple("Fixed").field(value).finish(),
            Self::Live(cell) => f.debug_tuple("Live").field(cell).finish(),
        }
    }
}

impl<T> From<T> for PaintValue<T> {
    fn from(value: T) -> Self {
        Self::Fixed(value)
    }
}
