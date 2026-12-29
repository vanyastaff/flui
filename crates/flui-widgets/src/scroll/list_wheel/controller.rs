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
/// drives one wheel, the last one given it: that wheel opens on the item of the one before. One
/// that lost its wheel keeps the item the wheel was heading for, and the next wheel given it
/// opens there. Clones share the same controller.
///
/// Keep it in a state, not in a `build`: a wheel given another controller goes to that one's
/// item, so one made anew in each build sends the wheel back with every rebuild.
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

    /// Takes the controller for `wheel`, from the wheel that holds it if one does, and answers
    /// the item to open on.
    ///
    /// The later wheel wins: in a rebuild that moves a controller to another wheel, the one it
    /// leaves is rebuilt or disposed only after this.
    pub(super) fn attach(&self, wheel: &Rc<Wheel>) -> usize {
        let outgoing = self.inner.wheel.replace(Rc::downgrade(wheel)).upgrade();
        outgoing.map_or_else(|| self.inner.wanted.get(), |held| held.heading_item())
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
