//! Paint sources a physical shape's live values read from (ADR-0423 §3): a
//! source of one value, and a source of a surface's three values behind one
//! notifier, each counting the listeners it holds.

use std::cell::Cell;
use std::rc::Rc;

use flui_foundation::{
    ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, Subscription,
};
use flui_painting::styling::Color;
use flui_painting::{PaintField, PaintValue};

/// A value its owner writes and its readers listen to, counting them.
pub(crate) struct LiveCell<T> {
    value: Cell<T>,
    changed: ChangeNotifier,
}

impl<T: Copy + PartialEq> LiveCell<T> {
    pub(crate) fn new(value: T) -> Rc<Self> {
        Rc::new(Self {
            value: Cell::new(value),
            changed: ChangeNotifier::new(),
        })
    }

    /// Stores `value` and notifies when it changed; returns whether it did.
    pub(crate) fn set(&self, value: T) -> bool {
        if self.value.replace(value) == value {
            return false;
        }
        self.changed.notify_listeners();
        true
    }

    /// The subscriptions its readers hold.
    pub(crate) fn listeners(&self) -> usize {
        self.changed.len()
    }
}

impl<T> Listenable for LiveCell<T> {
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.changed.listen_with_recovery(relay)
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.changed.listen(listener)
    }
}

/// The value of a [`LiveCell`], as a painted field.
pub(crate) struct Whole;

impl<T: Copy + PartialEq + 'static> PaintField<T> for Whole {
    type Source = LiveCell<T>;

    fn read(source: &LiveCell<T>) -> T {
        source.value.get()
    }
}

/// `cell`'s value, read at paint.
pub(crate) fn live<T: Copy + PartialEq + 'static>(cell: &Rc<LiveCell<T>>) -> PaintValue<T> {
    PaintValue::live::<Whole>(Rc::clone(cell))
}

/// A surface's fill, shadow colour and elevation, written as one record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SurfacePaint {
    pub(crate) fill: Color,
    pub(crate) shadow: Color,
    pub(crate) elevation: f64,
}

/// The fill of a [`SurfacePaint`] source.
pub(crate) struct Fill;

impl PaintField<Color> for Fill {
    type Source = LiveCell<SurfacePaint>;

    fn read(source: &LiveCell<SurfacePaint>) -> Color {
        source.value.get().fill
    }
}

/// The shadow colour of a [`SurfacePaint`] source.
pub(crate) struct Shadow;

impl PaintField<Color> for Shadow {
    type Source = LiveCell<SurfacePaint>;

    fn read(source: &LiveCell<SurfacePaint>) -> Color {
        source.value.get().shadow
    }
}

/// The elevation of a [`SurfacePaint`] source.
pub(crate) struct Elevation;

impl PaintField<f64> for Elevation {
    type Source = LiveCell<SurfacePaint>;

    fn read(source: &LiveCell<SurfacePaint>) -> f64 {
        source.value.get().elevation
    }
}
