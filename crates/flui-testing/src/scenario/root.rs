//! [`RootSlot`]: the view under test of a [`Headless`](super::Headless) connection, held where
//! the test can replace it.
//!
//! The connection attaches [`SlotRoot`] once, around the view the test mounts. It builds the
//! view its slot holds, forms no render object and publishes no semantics node, so every read
//! of the frame and of the semantics tree finds the tree it would find with the test's view at
//! the root. A replacement writes the slot and schedules the slot root's rebuild, so the
//! runtime's reconciliation decides what happens to the tree below: a view of the type and key
//! of the one it replaces updates its element in place and keeps its state, any other view
//! replaces the subtree. The counterpart in Flutter 3.50.1 is `WidgetTester.pumpWidget`, which
//! attaches a new root widget to the binding's `RenderObjectToWidgetAdapter`.

use std::any::TypeId;
use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::ElementId;
use flui_view::prelude::*;
use flui_view::{BoxedView, RebuildHandle, RebuildReason};
use flui_widgets::SizedBox;

/// What the slot root and the connection share.
struct Shared {
    /// The view the slot root builds; `None` once the end of the test let it go.
    view: RefCell<Option<BoxedView>>,
    /// The handle the slot root's state was born with; `None` until the root mounts.
    rebuild: RefCell<Option<RebuildHandle>>,
}

/// The connection's side of the slot: what replaces the view and lets it go.
pub(super) struct RootSlot {
    shared: Rc<Shared>,
}

impl RootSlot {
    /// A slot holding `view`, and the root view that builds it.
    pub(super) fn new(view: BoxedView) -> (Self, SlotRoot) {
        let shared = Rc::new(Shared {
            view: RefCell::new(Some(view)),
            rebuild: RefCell::new(None),
        });
        let root = SlotRoot {
            shared: Rc::clone(&shared),
        };
        (Self { shared }, root)
    }

    /// Put `view` in the slot and schedule the slot root's rebuild, which the next frame runs.
    /// The view it replaces is returned, so the caller drops it with no borrow of the slot held.
    pub(super) fn replace(&self, view: BoxedView) -> Option<BoxedView> {
        let outgoing = self.shared.view.replace(Some(view));
        let rebuild = self.shared.rebuild.borrow().clone();
        if let Some(rebuild) = rebuild {
            rebuild.schedule(RebuildReason::StateChange);
        }
        outgoing
    }

    /// Take the view out of the slot, once the root is unmounted: what the test's view holds is
    /// dropped by the caller before the end reads the drop ledger.
    pub(super) fn release(&self) -> Option<BoxedView> {
        self.shared.view.replace(None)
    }
}

/// The root a [`Headless`](super::Headless) connection attaches: it builds whatever its slot
/// holds.
#[derive(Clone, StatefulView)]
pub(super) struct SlotRoot {
    shared: Rc<Shared>,
}

/// The slot root's state, which only gives the slot its rebuild handle.
pub(super) struct SlotRootState;

impl StatefulView for SlotRoot {
    type State = SlotRootState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        *self.shared.rebuild.borrow_mut() = Some(ctx.rebuild_handle());
        SlotRootState
    }
}

impl ViewState<SlotRoot> for SlotRootState {
    fn build(&self, view: &SlotRoot, _ctx: &dyn BuildContext) -> impl IntoView {
        // Cloning a `BoxedView` shares its view: no user code runs under the borrow.
        let held = view.shared.view.borrow().clone();
        held.unwrap_or_else(|| SizedBox::shrink().boxed())
    }
}

/// Whether the element `id` is below the slot root of its window: the runtime's own root scopes
/// stand above it.
pub(crate) fn is_under_test(tree: &flui_view::__runtime::ElementTree, id: ElementId) -> bool {
    std::iter::successors(tree.get(id), |node| {
        node.parent().and_then(|parent| tree.get(parent))
    })
    .any(|node| node.element().view_type_id() == TypeId::of::<SlotRoot>())
}
