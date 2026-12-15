//! Paint sources a physical shape's live values read from (ADR-0423 §3): a
//! source of one value, and a source of a surface's three values behind one
//! notifier.

use std::rc::Rc;

use flui_painting::styling::Color;
use flui_painting::{PaintRecord, PaintSource, PaintValue, RecordField};

/// A source that paints one value.
pub(crate) type OneValue<T> = PaintSource<(T,)>;

/// A source painting `value` until it is written.
pub(crate) fn one_value<T: Copy + 'static>(value: T) -> Rc<OneValue<T>> {
    PaintRecord::source((value,), ())
}

/// What a test does to a source its owner writes.
pub(crate) trait Written<R> {
    /// Stores `record` and notifies when it changed; returns whether it did.
    fn write(&self, record: R) -> bool;

    /// The subscriptions its readers hold.
    fn listeners(&self) -> usize;
}

impl<R: Copy + PartialEq + 'static> Written<R> for PaintSource<R> {
    fn write(&self, record: R) -> bool {
        if self.replace_record(record) == record {
            return false;
        }
        self.notify();
        true
    }

    fn listeners(&self) -> usize {
        self.listener_count()
    }
}

/// Writes `value` into a source of one value; returns whether it changed.
pub(crate) fn set<T: Copy + PartialEq + 'static>(source: &OneValue<T>, value: T) -> bool {
    source.write((value,))
}

/// `source`'s value, read at paint.
pub(crate) fn live<T: Copy + PartialEq + 'static>(source: &Rc<OneValue<T>>) -> PaintValue<T> {
    PaintValue::live(Rc::clone(source), RecordField::<0>)
}

/// A surface's fill, shadow colour and elevation, written as one record.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SurfacePaint {
    pub(crate) fill: Color,
    pub(crate) shadow: Color,
    pub(crate) elevation: f64,
}

/// A source of a surface's three values.
pub(crate) type SurfaceSource = PaintSource<(Color, Color, f64)>;

impl SurfacePaint {
    /// The record a [`SurfaceSource`] holds.
    pub(crate) fn record(self) -> (Color, Color, f64) {
        (self.fill, self.shadow, self.elevation)
    }
}

/// The fill of a [`SurfaceSource`].
pub(crate) const FILL: RecordField<0> = RecordField;

/// The shadow colour of a [`SurfaceSource`].
pub(crate) const SHADOW: RecordField<1> = RecordField;

/// The elevation of a [`SurfaceSource`].
pub(crate) const ELEVATION: RecordField<2> = RecordField;
