//! What a window's snapshot says of the screen around it on a host that names where it is
//! (ADR-0536 §2).

#![forbid(unsafe_code)]

use flui_foundation::geometry::{DevicePixelRatio, Point, Rect};
use flui_platform::DisplaySnapshot;
use flui_platform::popup::WorkAreas;

/// The work areas of the monitors of `snapshot` as a window drawn at `scale` sees them, whose
/// content starts at the desktop's device pixel `content`; `None` for a snapshot with none.
pub(crate) fn work_areas(
    snapshot: &DisplaySnapshot,
    content: Point<f64>,
    scale: DevicePixelRatio,
) -> Option<WorkAreas> {
    let monitors = snapshot.displays().iter().map(|display| {
        let (origin, usable) = (display.origin.get(), display.bounds.usable());
        let on = |at: f64, start: i32| f64::from(start) + display.scale_factor.to_device(at);
        Rect::from_ltrb(
            on(usable.min.x, origin.x),
            on(usable.min.y, origin.y),
            on(usable.max.x, origin.x),
            on(usable.max.y, origin.y),
        )
    });
    WorkAreas::around(content, scale, monitors)
}
