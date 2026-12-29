//! [`HeldMenu`]: the long press a context menu shares with the drag beneath it.

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::PressId;
use flui_interaction::gesture::{CompositionError, GestureArena, SequencedBranch};
use flui_interaction::ids::PointerId;

/// Closes the menu a press opened.
type CloseMenu = Rc<dyn Fn()>;

/// One hold for a menu and a long-press drag (ADR-0208 §3): the menu's long press opens the menu
/// as the hold, and the drag succeeds it, by a move of the contact or by the platform's lift.
///
/// A move closes the menu as it hands the contact over. A lift leaves it open, since the finger
/// may come up in place, and the drag closes it once the item leaves (ADR-0577).
pub(crate) struct HeldMenu {
    branch: SequencedBranch,
    /// The press whose hold opened the menu last, and how to close that menu.
    opened: RefCell<Option<(Option<PressId>, CloseMenu)>>,
}

impl HeldMenu {
    pub(crate) fn try_new(arena: &GestureArena) -> Result<Rc<Self>, CompositionError> {
        Ok(Rc::new(Self {
            branch: arena.sequenced()?,
            opened: RefCell::new(None),
        }))
    }

    /// Where the menu's long press joins the arena.
    pub(crate) fn hold(&self) -> GestureArena {
        self.branch.hold()
    }

    /// Where the drag beneath joins it.
    pub(crate) fn successor(&self) -> GestureArena {
        self.branch.successor()
    }

    /// The hold of `press` opened the menu, which `close` closes.
    pub(crate) fn opened(&self, press: Option<PressId>, close: impl Fn() + 'static) {
        let outgoing = self.opened.replace(Some((press, Rc::new(close))));
        drop(outgoing);
    }

    /// Give `pointer`'s contact, won by the hold, to the drag. Whether it had one to give.
    pub(crate) fn hand_off(&self, pointer: PointerId) -> bool {
        self.branch.hand_off(pointer)
    }

    /// Close the menu, for a contact that moved on to the drag.
    pub(crate) fn close(&self) {
        let opened = self.opened.take();
        if let Some((_, close)) = opened {
            close();
        }
    }

    /// Close the menu if the hold of `press` opened it: one that an earlier press opened is no
    /// longer this drag's to close.
    pub(crate) fn close_opened_by(&self, press: PressId) {
        let by_press = matches!(&*self.opened.borrow(), Some((Some(by), _)) if *by == press);
        if by_press {
            self.close();
        }
    }
}
