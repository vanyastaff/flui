//! [`DisplayDemand`]: the constraints a [`RenderImage`](super::RenderImage) was last laid out
//! under, written by its layout and read by the widget that chooses the size its image decodes
//! at (ADR-0422 §1), with the wake that widget installs to hear of a change.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use flui_foundation::panic::Obligation;
use flui_rendering::constraints::BoxConstraints;

/// The constraints the last layout of a `RenderImage` sized its box under, its own `width` and
/// `height` folded in (`BoxConstraints::tighten`): with the source's size and scale,
/// [`RenderImage::box_size`](super::RenderImage::box_size) answers the box that layout took. A
/// clone shares the same record.
///
/// A layout of the image is its only writer; a dry layout and an intrinsic query write nothing.
/// The widget that decodes the image installs a wake with [`set_wake`](Self::set_wake) when it
/// is created. The wake runs inside layout, after the record holds the new constraints, with no
/// borrow of the record held, so it records state and schedules work after the frame and does
/// not change the tree. It runs when the constraints a layout writes differ from the ones
/// written before it, and a layout that writes the same ones runs it only to deliver a change
/// still owed: a change written while no wake is installed, or one whose wake panicked, is
/// delivered by the next layout. A wake that panics fails the layout.
#[derive(Clone, Default)]
pub struct DisplayDemand {
    inner: Rc<DemandState>,
}

#[derive(Default)]
struct DemandState {
    /// The folded constraints of the last layout.
    constraints: Cell<Option<BoxConstraints>>,
    /// A change not yet delivered to a wake that returned.
    owed: Cell<bool>,
    wake: RefCell<Option<Rc<dyn Fn()>>>,
}

impl DisplayDemand {
    /// A record no layout has written.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The folded constraints of the last layout, `None` before the first.
    #[must_use]
    pub fn constraints(&self) -> Option<BoxConstraints> {
        self.inner.constraints.get()
    }

    /// Installs the wake a change of the constraints runs, or removes it with `None`. The
    /// replaced wake is dropped after the record lets go of it.
    pub fn set_wake(&self, wake: Option<Rc<dyn Fn()>>) {
        let replaced = self.inner.wake.replace(wake);
        drop(replaced);
    }

    /// Whether `other` is a clone of this record.
    pub(crate) fn shares(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// Writes the folded constraints a layout sized its box under and runs the wake if a change
    /// is owed.
    pub(crate) fn commit(&self, constraints: BoxConstraints) {
        if self.inner.constraints.replace(Some(constraints)) != Some(constraints) {
            self.inner.owed.set(true);
        }
        let Some(wake) = self.inner.wake.borrow().clone() else {
            return;
        };
        if let Some(delivery) = Obligation::take(&self.inner.owed) {
            wake();
            delivery.discharge();
        }
    }
}

impl fmt::Debug for DisplayDemand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DisplayDemand")
            .field("constraints", &self.constraints())
            .field("owed", &self.inner.owed.get())
            .field("wake", &self.inner.wake.borrow().is_some())
            .finish()
    }
}
