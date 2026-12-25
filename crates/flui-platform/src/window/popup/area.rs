//! Where a window's popups may go: what its snapshot says of the screen
//! (ADR-0536 §2).

use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, Point, Rect};

use crate::WindowExtent;

/// Where a popup of a window may be placed
/// ([`WindowState::popup_area`](crate::WindowState::popup_area)).
#[derive(Debug, Clone, PartialEq, Default)]
#[non_exhaustive]
pub enum PopupArea {
    /// On the monitors, at a place the frame chooses: their work areas.
    Screen(WorkAreas),
    /// On the output the window is on, at a place the compositor chooses: it
    /// does not say where the window is.
    Compositor {
        /// The output's extent in logical pixels: the most a popup may take.
        output: WindowExtent,
    },
    /// Inside the window alone: no surface is offered for a popup.
    #[default]
    Inside,
}

/// The work areas of the monitors, at least one, in the logical pixels of a
/// window's content: a monitor to the left of the window has negative
/// coordinates, and an area's size is what fits on it when drawn at the
/// window's scale, whatever the monitor's own scale is.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkAreas(Arc<[Rect]>);

impl WorkAreas {
    /// `areas` that enclose an area and are finite, in their order; `None` when
    /// none is.
    #[must_use]
    pub fn try_new(areas: impl IntoIterator<Item = Rect>) -> Option<Self> {
        let areas: Arc<[Rect]> = areas
            .into_iter()
            .filter(|area| {
                is_finite(*area) && area.left() < area.right() && area.top() < area.bottom()
            })
            .collect();
        (!areas.is_empty()).then_some(Self(areas))
    }

    /// The work areas `monitors`, in the desktop's device pixels, as a window
    /// drawn at `scale` whose content starts at the desktop point `content`
    /// sees them; `None` when none of them is an area.
    #[must_use]
    pub fn around(
        content: Point<f64>,
        scale: DevicePixelRatio,
        monitors: impl IntoIterator<Item = Rect>,
    ) -> Option<Self> {
        Self::try_new(monitors.into_iter().map(|monitor| {
            Rect::from_ltrb(
                scale.to_logical(monitor.left() - content.x),
                scale.to_logical(monitor.top() - content.y),
                scale.to_logical(monitor.right() - content.x),
                scale.to_logical(monitor.bottom() - content.y),
            )
        }))
    }

    /// The areas, in the order they were given.
    #[must_use]
    pub fn areas(&self) -> &[Rect] {
        &self.0
    }

    /// The area a popup of `anchor` goes on: the one that holds the anchor's
    /// centre, else the one nearest to it, the earlier on a tie.
    #[must_use]
    pub fn holding(&self, anchor: Rect) -> Rect {
        let x = f64::midpoint(anchor.left(), anchor.right());
        let y = f64::midpoint(anchor.top(), anchor.bottom());
        let distance = |area: &Rect| {
            let past = |at: f64, low: f64, high: f64| (low - at).max(at - high).max(0.0);
            past(x, area.left(), area.right()).hypot(past(y, area.top(), area.bottom()))
        };
        *self
            .0
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
            .expect("BUG: work areas hold at least one area")
    }
}

pub(super) fn is_finite(rect: Rect) -> bool {
    [rect.left(), rect.top(), rect.right(), rect.bottom()]
        .into_iter()
        .all(f64::is_finite)
}
