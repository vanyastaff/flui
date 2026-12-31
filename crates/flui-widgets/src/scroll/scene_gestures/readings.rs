//! When the node of assistive technology is built again: where the scene is shown at another size.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::{ChangeNotifier, Listenable, Subscription};

use super::rules::SceneReading;

/// Tells that a scene is shown at another size than the one its node was built with. A pan leaves
/// the size as it is, and the node with it.
#[derive(Default)]
pub(super) struct Readings {
    notifier: Rc<ChangeNotifier>,
    /// The reading the node was last built with.
    read: Cell<Option<SceneReading>>,
    /// The relay from the current controller, replaced when the controller is and closed with
    /// the scene.
    relay: RefCell<Option<Subscription>>,
}

impl Readings {
    /// Asks `is_read` at each change of `places`, in place of those followed before.
    pub(super) fn follow(&self, places: &dyn Listenable, is_read: impl Fn() -> bool + 'static) {
        let notifier = Rc::clone(&self.notifier);
        let relay = places.listen(Rc::new(move || {
            if !is_read() {
                notifier.notify_listeners();
            }
        }));
        // The outgoing relay drops after the borrow ends: dropping a
        // subscription runs no listener, and nothing re-enters the cell.
        let outgoing = self.relay.replace(Some(relay));
        drop(outgoing);
    }

    /// Stops following: the controller can outlive the scene.
    pub(super) fn close(&self) {
        let outgoing = self.relay.take();
        drop(outgoing);
    }

    /// The channel the node builds on.
    pub(super) fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::clone(&self.notifier) as Rc<dyn Listenable>
    }

    /// The node is built with `reading`.
    pub(super) fn built_with(&self, reading: SceneReading) {
        self.read.set(Some(reading));
    }

    /// Whether the node was built with `reading`.
    pub(super) fn has(&self, reading: SceneReading) -> bool {
        self.read.get() == Some(reading)
    }
}

impl std::fmt::Debug for Readings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Readings")
            .field("read", &self.read.get())
            .finish_non_exhaustive()
    }
}
