//! The one channel the viewer's content rebuilds on: the controller's changes and the viewer's
//! own changes of motion (ADR-0425 §2).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::{ChangeNotifier, Listenable, Subscription};

use crate::TransformationController;

/// Relays the controller's listenable and is fired where a held gesture starts or ends and
/// where a fling starts or finishes.
///
/// The transform's motion reads state of the viewer's own, a held gesture or a live fling, and
/// neither a release at zero speed nor the end of a fling writes the controller. A statement
/// built on the controller alone would stay `Moving` after both, so the content builds on this
/// notifier, which hears both kinds of change.
pub(super) struct TransformChanges {
    notifier: Rc<ChangeNotifier>,
    /// The relay from the current controller, replaced when the controller is and closed with
    /// the viewer.
    relay: RefCell<Option<Subscription>>,
    /// Whether a contact or a native pinch holds the transform.
    held: Cell<bool>,
}

impl TransformChanges {
    /// A channel relaying `controller`.
    pub(super) fn new(controller: &TransformationController) -> Self {
        let changes = Self {
            notifier: Rc::new(ChangeNotifier::new()),
            relay: RefCell::new(None),
            held: Cell::new(false),
        };
        changes.follow(controller);
        changes
    }

    /// Relays `controller` from now on, in place of the one relayed before.
    pub(super) fn follow(&self, controller: &TransformationController) {
        let notifier = Rc::clone(&self.notifier);
        let relay = controller
            .listenable()
            .listen(Rc::new(move || notifier.notify_listeners()));
        // The outgoing relay drops after the borrow ends: dropping a
        // subscription runs no listener, and nothing re-enters the cell.
        let outgoing = self.relay.replace(Some(relay));
        drop(outgoing);
    }

    /// Stops relaying: the controller can outlive the viewer.
    pub(super) fn close(&self) {
        let outgoing = self.relay.take();
        drop(outgoing);
    }

    /// The channel the content builds on.
    pub(super) fn listenable(&self) -> Rc<dyn Listenable> {
        Rc::clone(&self.notifier) as Rc<dyn Listenable>
    }

    /// Whether a contact or a native pinch holds the transform.
    pub(super) fn held(&self) -> bool {
        self.held.get()
    }

    /// Records that a gesture started (`true`) or ended, and tells the content when that changed.
    pub(super) fn set_held(&self, held: bool) {
        if self.held.replace(held) != held {
            self.notifier.notify_listeners();
        }
    }

    /// Tells the content that a fling started or finished.
    pub(super) fn fling_changed(&self) {
        self.notifier.notify_listeners();
    }
}

impl std::fmt::Debug for TransformChanges {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransformChanges")
            .field("held", &self.held.get())
            .finish_non_exhaustive()
    }
}
