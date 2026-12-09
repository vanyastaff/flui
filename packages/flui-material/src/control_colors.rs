//! [`ControlColors`]: the cells a control's state writes its resolved painted
//! fields into, which its render objects read at paint (ADR-0423 §2, §3).

use std::rc::Rc;

use flui_sdk::foundation::NotifyingCell;
use flui_sdk::foundation::panic::FirstPanic;
use flui_sdk::painting::PaintValue;
use flui_sdk::painting::styling::Color;
use flui_sdk::rendering::objects::RenderPhysicalShape;

/// The painted fields of a button's style, resolved against its states.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaintedFields {
    /// The surface's fill.
    pub(crate) background: Color,
    /// The surface's elevation, as
    /// [`RenderPhysicalShape::shadow_elevation`] paints it.
    pub(crate) elevation: f64,
}

impl PaintedFields {
    /// `background` and the elevation the surface paints for `elevation`.
    pub(crate) fn new(background: Color, elevation: f64) -> Self {
        Self {
            background,
            elevation: RenderPhysicalShape::shadow_elevation(elevation),
        }
    }

    /// What a control paints before its style first resolves: no fill and
    /// no shadow.
    pub(crate) const UNRESOLVED: Self = Self {
        background: Color::TRANSPARENT,
        elevation: 0.0,
    };
}

/// The cells one control owns for the fields its surface paints.
///
/// The control's state is the only writer: it resolves its style into
/// [`PaintedFields`] and [`commit`](Self::commit)s them, and the render
/// objects it built read the cells at paint, so a state change that moves
/// only these fields repaints without a build. The label's foreground
/// (ADR-0423 §4) and the one notifier a painter reading several cells
/// returns (§5) join these cells with their first reader.
pub(crate) struct ControlColors {
    background: Rc<NotifyingCell<Color>>,
    elevation: Rc<NotifyingCell<f64>>,
}

impl ControlColors {
    /// Cells holding `fields`.
    pub(crate) fn new(fields: PaintedFields) -> Self {
        Self {
            background: Rc::new(NotifyingCell::new(fields.background)),
            elevation: Rc::new(NotifyingCell::new(fields.elevation)),
        }
    }

    /// The surface's fill, read at paint.
    pub(crate) fn background(&self) -> PaintValue<Color> {
        PaintValue::Live(Rc::clone(&self.background))
    }

    /// The surface's elevation, read at paint.
    pub(crate) fn elevation(&self) -> PaintValue<f64> {
        PaintValue::Live(Rc::clone(&self.elevation))
    }

    /// Writes `fields` into the cells, each notifying its readers only if
    /// its value changed. Every cell is written whatever its readers do; the
    /// first panic of a reader is kept in `failure` for the caller to resume
    /// once its own work is done.
    pub(crate) fn commit(&self, fields: PaintedFields, failure: &mut FirstPanic) {
        failure.contain(|| self.background.set(fields.background));
        failure.contain(|| self.elevation.set(fields.elevation));
    }
}

impl std::fmt::Debug for ControlColors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlColors")
            .field("background", &self.background.get())
            .field("elevation", &self.elevation.get())
            .finish()
    }
}
