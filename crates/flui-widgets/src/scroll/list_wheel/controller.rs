//! [`ListWheelController`]: the selected item of one mounted wheel, and moves to another.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_animation::SharedCurve;
use flui_foundation::MutatedDuringBuild;

use super::view::Wheel;

/// The selected item of one mounted [`ListWheelScrollView`](super::ListWheelScrollView), and
/// moves to another item.
///
/// The selected item is the one nearest to the centre, while the wheel turns too. A controller
/// drives at most one mounted wheel: a second one given it while the first is mounted logs a
/// warning and runs on a controller of its own. One that lost its wheel keeps the item it stood
/// on, and the next wheel given it opens there. Clones share the same controller.
#[derive(Clone, Default)]
pub struct ListWheelController {
    inner: Rc<Inner>,
}

#[derive(Default)]
struct Inner {
    /// The item the next wheel opens on.
    wanted: Cell<usize>,
    wheel: RefCell<Weak<Wheel>>,
}

impl fmt::Debug for ListWheelController {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ListWheelController")
            .field("attached", &self.wheel().is_some())
            .field("selected_item", &self.selected_item())
            .finish_non_exhaustive()
    }
}

impl ListWheelController {
    /// A controller whose wheel opens on its first item.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A controller whose wheel opens on `item`, or on its last one where it has fewer. A wheel
    /// that has none yet stands on `item` once they arrive.
    #[must_use]
    pub fn with_initial_item(item: usize) -> Self {
        let controller = Self::new();
        controller.inner.wanted.set(item);
        controller
    }

    fn wheel(&self) -> Option<Rc<Wheel>> {
        self.inner.wheel.borrow().upgrade()
    }

    /// The item nearest to the centre; `None` while no wheel is mounted on this controller or
    /// its wheel has no items. A child of the wheel reads it in its first build.
    #[must_use]
    pub fn selected_item(&self) -> Option<usize> {
        self.wheel()?.selected()
    }

    /// Puts `item`, or the last one past the end, at the centre at once. Before a wheel is
    /// mounted, or while it has no items, the wheel stands on `item` as soon as it can.
    ///
    /// # Errors
    ///
    /// [`MutatedDuringBuild`] when called from a `build` while the wheel is mounted: the wheel
    /// does not move.
    pub fn jump_to_item(&self, item: usize) -> Result<(), MutatedDuringBuild> {
        self.go_to(item, None)
    }

    /// Turns the wheel to `item`, or to the last one past the end, over `duration` along
    /// `curve`. Any input of the user takes over. Under reduced motion, and where there is
    /// nothing to turn yet, it is [`jump_to_item`](Self::jump_to_item).
    ///
    /// # Errors
    ///
    /// As [`jump_to_item`](Self::jump_to_item).
    pub fn animate_to_item(
        &self,
        item: usize,
        duration: Duration,
        curve: SharedCurve,
    ) -> Result<(), MutatedDuringBuild> {
        self.go_to(item, Some((duration, curve)))
    }

    fn go_to(
        &self,
        item: usize,
        motion: Option<(Duration, SharedCurve)>,
    ) -> Result<(), MutatedDuringBuild> {
        let Some(wheel) = self.wheel() else {
            self.inner.wanted.set(item);
            return Ok(());
        };
        wheel.go_to(item, motion)
    }

    /// Takes the controller for `wheel`: the item it opens on; `None` while another wheel
    /// holds the controller.
    pub(super) fn attach(&self, wheel: &Rc<Wheel>) -> Option<usize> {
        if self.wheel().is_some() {
            return None;
        }
        *self.inner.wheel.borrow_mut() = Rc::downgrade(wheel);
        Some(self.inner.wanted.get())
    }

    /// `wheel` lets go, standing on `item`.
    pub(super) fn detach(&self, wheel: &Rc<Wheel>, item: usize) {
        if self.wheel().is_some_and(|held| Rc::ptr_eq(&held, wheel)) {
            self.inner.wanted.set(item);
            *self.inner.wheel.borrow_mut() = Weak::new();
        }
    }

    pub(super) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}
