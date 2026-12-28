//! What a window's snapshot says of the screen around it on a host that names where it is
//! (ADR-0536 §2).

#![forbid(unsafe_code)]

use flui_foundation::geometry::{DevicePixelRatio, Point, Rect};
use flui_platform::DisplaySnapshot;
#[cfg(any(windows, x11_host))]
use flui_platform::popup::PopupArea;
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

/// Where a popup of a window drawn at `scale` may go, whose content starts at the desktop's
/// device pixel `content`; inside the window where nothing says what is around it.
#[cfg(any(windows, x11_host))]
pub(crate) fn popup_area(
    displays: Option<&DisplaySnapshot>,
    content: Point<i32>,
    scale: DevicePixelRatio,
) -> PopupArea {
    let content = Point::new(f64::from(content.x), f64::from(content.y));
    displays
        .and_then(|displays| work_areas(displays, content, scale))
        .map_or(PopupArea::Inside, PopupArea::Screen)
}
