//! `RenderAlign`: one child at a place of the room around it.
//!
//! It holds a **resolved** [`Alignment`] (not `AlignmentGeometry`): the widget that configures it
//! resolves a directional alignment against the ambient reading direction first, as `flui-widgets`'
//! `Align` does.

use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_painting::Alignment;
use flui_rendering::RenderResult;
use flui_rendering::layout::{
    BoxLayout, Kid, KidsOf, LayoutContext, One, Render, RenderConfig, Room,
};
use flui_rendering::protocol::BoxProtocol;

use super::shifted_box::aligned_offset;

/// A render object that places its child at an [`Alignment`] of the room it takes.
///
/// It takes all the room along an axis that has an end and no factor. With a factor, or where the
/// room is open, it is as large as its child, times the factor.
#[derive(Debug, Clone, RenderConfig)]
pub struct RenderAlign {
    #[affects(layout)]
    alignment: Alignment,
    #[affects(layout)]
    width_factor: Option<f64>,
    #[affects(layout)]
    height_factor: Option<f64>,
}

impl RenderAlign {
    /// A box with no factors.
    #[must_use]
    pub const fn new(alignment: Alignment) -> Self {
        Self {
            alignment,
            width_factor: None,
            height_factor: None,
        }
    }

    /// Makes the box `factor` times as wide as its child.
    ///
    /// # Panics
    ///
    /// Debug builds panic if `factor` is negative.
    #[must_use]
    pub fn with_width_factor(mut self, factor: f64) -> Self {
        debug_assert!(factor >= 0.0, "width_factor must be >= 0.0 (got {factor})");
        self.width_factor = Some(factor);
        self
    }

    /// Makes the box `factor` times as high as its child.
    ///
    /// # Panics
    ///
    /// Debug builds panic if `factor` is negative.
    #[must_use]
    pub fn with_height_factor(mut self, factor: f64) -> Self {
        debug_assert!(factor >= 0.0, "height_factor must be >= 0.0 (got {factor})");
        self.height_factor = Some(factor);
        self
    }

    /// Where the child is placed.
    #[must_use]
    pub const fn alignment(&self) -> Alignment {
        self.alignment
    }

    /// The width as a multiple of the child's, or `None` to take the room.
    #[must_use]
    pub const fn width_factor(&self) -> Option<f64> {
        self.width_factor
    }

    /// The height as a multiple of the child's, or `None` to take the room.
    #[must_use]
    pub const fn height_factor(&self) -> Option<f64> {
        self.height_factor
    }
}

impl Inspect for RenderAlign {
    fn kind(&self) -> &'static str {
        "RenderAlign"
    }

    fn inspect(&self, out: &mut Fields<'_>) {
        out.field("alignment", &self.alignment)
            .unit(flui_foundation::inspect::Unit::Fraction);
        out.field("width_factor", &self.width_factor);
        out.field("height_factor", &self.height_factor);
    }
}

impl Render for RenderAlign {
    type Children = One<BoxProtocol>;
}

impl BoxLayout for RenderAlign {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        align(
            room,
            child,
            self.alignment,
            self.width_factor,
            self.height_factor,
        )
    }
}

/// Lays `child` out in `room`, places it at `alignment` and answers the size of the box around it,
/// which [`extent_around`] says by the factors.
pub(super) fn align(
    room: Room,
    child: Option<Kid<'_>>,
    alignment: Alignment,
    width_factor: Option<f64>,
    height_factor: Option<f64>,
) -> RenderResult<Size> {
    let extent = |content| extent_around(room, content, width_factor, height_factor);
    let Some(child) = child else {
        return Ok(extent(Size::ZERO));
    };
    // The lower bounds are the box's own to fill.
    let child = child.layout(room.loosen())?;
    let content = child.size();
    let size = extent(content);
    child.place(aligned_offset(alignment, size, content));
    Ok(size)
}

/// The size a box that aligns `content` takes in `room`: along an axis that has an end and no
/// factor all of it, else that of the content times the factor.
fn extent_around(
    room: Room,
    content: Size,
    width_factor: Option<f64>,
    height_factor: Option<f64>,
) -> Size {
    // Up to `f64::MAX`: a box publishes no infinite size.
    let scaled = |extent: f64, factor: Option<f64>| (extent * factor.unwrap_or(1.0)).min(f64::MAX);
    let content = Size::new(
        scaled(content.width, width_factor),
        scaled(content.height, height_factor),
    );
    let (hugged, filled) = (room.clamp(content), room.fill(content));
    Size::new(
        width_factor.map_or(filled.width, |_| hugged.width),
        height_factor.map_or(filled.height, |_| hugged.height),
    )
}

/// `factor`, or `None` where it sizes nothing: below 0 or not finite.
pub(super) fn usable_factor(factor: f64) -> Option<f64> {
    (factor.is_finite() && factor >= 0.0).then_some(factor)
}
