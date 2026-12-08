//! [`ControlColors`]: the cells a control's state writes its resolved painted
//! fields into, which its render objects read at paint (ADR-0423 §2, §3).

use std::rc::Rc;

use flui_sdk::foundation::panic::FirstPanic;
use flui_sdk::foundation::{ChangeNotifier, NotifyingCell};
use flui_sdk::painting::PaintValue;
use flui_sdk::painting::styling::Color;

/// The painted fields of a button's style, resolved against its states.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PaintedFields {
    /// The surface's fill.
    pub(crate) background: Color,
    /// The label's colour; `None` leaves the text style's own.
    pub(crate) foreground: Option<Color>,
    /// The surface's elevation, finite and non-negative.
    pub(crate) elevation: f64,
}

impl PaintedFields {
    /// What a control paints before its style first resolves: no fill, no
    /// label colour, no shadow.
    pub(crate) const UNRESOLVED: Self = Self {
        background: Color::TRANSPARENT,
        foreground: None,
        elevation: 0.0,
    };
}

/// The cells one control owns for the fields it paints.
///
/// The control's state is the only writer: it resolves its style into
/// [`PaintedFields`] and [`commit`](Self::commit)s them, and the render
/// objects it built read the cells at paint, so a state change that moves
/// only these fields repaints without a build. The foreground cell is
/// written for the label's paint-time colour (ADR-0423 §4); until the label
/// reads it, the button folds the same value into its text style at build.
pub(crate) struct ControlColors {
    background: Rc<NotifyingCell<Color>>,
    foreground: Rc<NotifyingCell<Option<Color>>>,
    elevation: Rc<NotifyingCell<f64>>,
    /// Fired once per commit that changed any cell: the one listenable a
    /// painter that reads several cells returns from `repaint` (ADR-0423 §5).
    changed: ChangeNotifier,
}

impl ControlColors {
    /// Cells holding `fields`.
    pub(crate) fn new(fields: PaintedFields) -> Self {
        Self {
            background: Rc::new(NotifyingCell::new(fields.background)),
            foreground: Rc::new(NotifyingCell::new(fields.foreground)),
            elevation: Rc::new(NotifyingCell::new(fields.elevation)),
            changed: ChangeNotifier::new(),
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

    /// Writes `fields` into the cells: each notifies its readers only if
    /// its value changed, and the control's own notifier fires once after
    /// them if any did. Every cell is written before the first panic of a
    /// reader resumes.
    pub(crate) fn commit(&self, fields: PaintedFields) {
        let mut failure = FirstPanic::new();
        let background = failure.contain(|| self.background.set(fields.background));
        let foreground = failure.contain(|| self.foreground.set(fields.foreground));
        let elevation = failure.contain(|| self.elevation.set(fields.elevation));
        // A cell whose reader panicked stored its value, so it counts as
        // changed.
        let changed = [background, foreground, elevation]
            .into_iter()
            .any(|changed| changed != Some(false));
        if changed {
            failure.contain(|| self.changed.notify_listeners());
        }
        failure.resume();
    }
}

impl std::fmt::Debug for ControlColors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlColors")
            .field("background", &self.background.get())
            .field("foreground", &self.foreground.get())
            .field("elevation", &self.elevation.get())
            .finish_non_exhaustive()
    }
}
