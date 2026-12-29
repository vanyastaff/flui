//! Where FLUI placed a selection's toolbar against the selection, so a look
//! can draw toward it: an arrow that points at the selection from the side
//! the toolbar stands on.
//!
//! The host places the toolbar at layout and writes its
//! [`ToolbarPlacement`] into the [`ToolbarPlacementWatch`] it hands the look;
//! the look reads the watch at paint and repaints when it notifies. Flutter
//! 3.50.2's `CupertinoTextSelectionToolbar` instead hands its shape the
//! anchors in global coordinates, and the shape reads its own global
//! position at layout to decide the side and the arrow's x
//! (`cupertino/text_selection_toolbar.dart`, `_RenderCupertinoTextSelectionToolbarShape`),
//! repeating a decision the placement already made, against a rule of its
//! own. Here the side is the one the placement chose, held once.

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

use flui_foundation::geometry::Offset;
use flui_foundation::{
    ChangeNotifier, Listenable, ListenerCallback, ListenerObserver, Subscription,
};

/// The side of the selection a toolbar stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[expect(
    clippy::exhaustive_enums,
    reason = "a selection's toolbar stands over the selection or under it; FLUI places it nowhere else"
)]
pub enum ToolbarSide {
    /// Over the selection's first line.
    Above,
    /// Under the selection's last line and the handle hanging from it.
    Below,
}

/// Where a toolbar stands against the selection it offers commands for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolbarPlacement {
    side: ToolbarSide,
    anchor: Offset<f64>,
}

impl ToolbarPlacement {
    /// The side of the selection the toolbar stands on.
    #[must_use]
    pub fn side(&self) -> ToolbarSide {
        self.side
    }

    /// The point the toolbar was placed against, in the toolbar's own
    /// coordinates: centred between the selection's two ends, on the top of
    /// its first line when the toolbar is [above](ToolbarSide::Above) it,
    /// under its last line's handle when [below](ToolbarSide::Below). The
    /// point lies outside the toolbar's box, by the gap FLUI leaves, while
    /// the toolbar has room on its side; its x may lie outside the box where
    /// the toolbar was moved to stay inside the window, and the point may lie
    /// inside the box where the toolbar has room on neither side and covers
    /// the selection.
    #[must_use]
    pub fn anchor(&self) -> Offset<f64> {
        self.anchor
    }
}

/// The placement of one shown toolbar, as FLUI last laid it out. A look
/// reads it at paint and draws nothing that depends on it while it is
/// `None`, before the first layout.
///
/// The toolbar keeps one watch for as long as it shows. Its layout writes the
/// watch before the frame paints, so a painter of the toolbar's own reads
/// each placement in the frame that made it. A layout that moves the toolbar
/// against the selection also notifies, for a painter behind a repaint
/// boundary of the look's, whose [`repaint`](flui_rendering::delegates::CustomPainter::repaint)
/// listens to the watch: the pipeline applies that mark, raised during
/// layout, in the next frame (`docs/gaps.md`, "A paint mark raised during
/// layout waits for the next frame").
/// A dry baseline query of the toolbar places it under the query's
/// constraints and writes that placement too.
#[derive(Clone, Default)]
pub struct ToolbarPlacementWatch {
    inner: Rc<WatchInner>,
}

#[derive(Default)]
struct WatchInner {
    placement: Cell<Option<ToolbarPlacement>>,
    changed: ChangeNotifier,
}

impl ToolbarPlacementWatch {
    /// A watch of no placement yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The placement of the toolbar's last layout, `None` before its first.
    #[must_use]
    pub fn get(&self) -> Option<ToolbarPlacement> {
        self.inner.placement.get()
    }

    /// Whether `self` and `other` are the watch of one toolbar.
    #[must_use]
    pub fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }

    /// Records the toolbar placed on `side` against `anchor`, in its own
    /// coordinates, and notifies when that differs from the last one.
    pub(crate) fn set(&self, side: ToolbarSide, anchor: Offset<f64>) {
        let placement = Some(ToolbarPlacement { side, anchor });
        if self.inner.placement.replace(placement) != placement {
            self.inner.changed.notify_listeners();
        }
    }
}

impl Listenable for ToolbarPlacementWatch {
    fn listen_with_recovery(&self, relay: ListenerObserver) -> Subscription {
        self.inner.changed.listen_with_recovery(relay)
    }

    fn listen(&self, listener: ListenerCallback) -> Subscription {
        self.inner.changed.listen(listener)
    }
}

impl fmt::Debug for ToolbarPlacementWatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ToolbarPlacementWatch")
            .field(&self.get())
            .finish()
    }
}
