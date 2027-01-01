//! `RenderPadding`: insets around one child.

use flui_foundation::geometry::{EdgeInsets, Offset, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_rendering::RenderResult;
use flui_rendering::layout::{BoxLayout, KidsOf, LayoutContext, One, Render, RenderConfig, Room};
use flui_rendering::protocol::BoxProtocol;

/// A render object that insets its child.
///
/// # Example
///
/// ```
/// use flui_foundation::geometry::EdgeInsets;
/// use flui_objects::RenderPadding;
///
/// let padding = RenderPadding::new(EdgeInsets::all(16.0));
/// assert_eq!(padding.padding(), EdgeInsets::all(16.0));
/// ```
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderPadding {
    #[affects(layout)]
    padding: EdgeInsets,
}

impl RenderPadding {
    /// The insets `padding` around a child.
    ///
    /// # Panics
    ///
    /// Debug builds panic if an inset is negative: the box would report a size that does not hold
    /// its child. A release build applies it as given.
    #[must_use]
    pub fn new(padding: EdgeInsets) -> Self {
        debug_assert!(
            padding.is_non_negative(),
            "RenderPadding insets must be non-negative, got {padding:?}"
        );
        Self { padding }
    }

    /// The same inset on every side.
    #[must_use]
    pub fn all(value: f64) -> Self {
        Self::new(EdgeInsets::all(value))
    }

    /// One inset for the left and the right, and one for the top and the bottom.
    #[must_use]
    pub fn symmetric(horizontal: f64, vertical: f64) -> Self {
        Self::new(EdgeInsets::symmetric(vertical, horizontal))
    }

    /// The insets.
    #[must_use]
    pub const fn padding(&self) -> EdgeInsets {
        self.padding
    }
}

impl Inspect for RenderPadding {
    fn kind(&self) -> &'static str {
        "RenderPadding"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("padding", &self.padding);
    }
}

impl Render for RenderPadding {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderPadding {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        let inside = match child {
            Some(child) => {
                let child = child.layout(room.deflate(self.padding))?;
                let size = child.size();
                child.place(Offset::new(self.padding.left, self.padding.top));
                size
            }
            None => Size::ZERO,
        };
        Ok(Size::new(
            inside.width + self.padding.horizontal_total(),
            inside.height + self.padding.vertical_total(),
        ))
    }
}
