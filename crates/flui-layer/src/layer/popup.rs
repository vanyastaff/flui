//! `PopupLayer`: its subtree is drawn on a popup's own surface, not in its window's picture
//! (ADR-0536 §5).

use flui_foundation::PopupId;
use flui_foundation::geometry::Rect;

/// Diverts its subtree onto the surface of a popup of its window.
///
/// The subtree draws nowhere in its parent's space: the window's picture, its damage and its
/// bounds leave it out, whatever clips, fades or moves the ancestors.
///
/// ```rust
/// use flui_foundation::geometry::Rect;
/// use flui_foundation::{IdMint, PopupId};
/// use flui_layer::{Layer, PopupLayer};
///
/// let id: PopupId = IdMint::new().next().expect("a fresh mint issues");
/// let layer = PopupLayer::new(id, Rect::from_xywh(0.0, 0.0, 200.0, 120.0));
/// assert_eq!(layer.id(), id);
/// assert_eq!(Layer::from(layer).kind_name(), "Popup");
/// ```
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PopupLayer {
    id: PopupId,
    page: Rect<f64>,
}

impl PopupLayer {
    /// The subtree popup `id` shows, its page laid out over `page` of the layer's space.
    #[must_use]
    pub const fn new(id: PopupId, page: Rect<f64>) -> Self {
        Self { id, page }
    }

    /// The popup whose surface shows the subtree.
    #[must_use]
    pub const fn id(&self) -> PopupId {
        self.id
    }

    /// Where the page is laid out in the layer's space, in logical pixels: its size is the
    /// popup's, without the shadow around it.
    #[must_use]
    pub const fn page(&self) -> Rect<f64> {
        self.page
    }
}
