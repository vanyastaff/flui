//! Where a popup is on AppKit's desktop, which is laid out in points: up from the bottom left corner
//! of the primary screen for a frame, and down from its top left for the displays.

use flui_foundation::geometry::{Bounds, DevicePixelRatio, Point, Rect, Size, snap};
use flui_platform::DisplaySnapshot;
use flui_platform::popup::{PopupArea, WorkAreas};

/// Where a popup of a window may go, whose content starts at the point `content` of the desktop,
/// down from its top left; inside the window for a snapshot with no display.
pub(crate) fn popup_area(displays: &DisplaySnapshot, content: Point<f64>) -> PopupArea {
    let monitors = displays.displays().iter().map(|display| {
        let (origin, usable) = (display.origin.get(), display.bounds.usable());
        let (x, y) = (f64::from(origin.x), f64::from(origin.y));
        Rect::from_ltrb(
            x + usable.min.x,
            y + usable.min.y,
            x + usable.max.x,
            y + usable.max.y,
        )
    });
    // The desktop is in points whatever the scale of a screen.
    WorkAreas::around(content, DevicePixelRatio::ONE, monitors)
        .map_or(PopupArea::Inside, PopupArea::Screen)
}

/// The point `content` of the desktop in the device pixels of a window at `scale`; `None` past
/// their numbers.
pub(crate) fn device_point(content: Point<f64>, scale: DevicePixelRatio) -> Option<Point<i32>> {
    let whole = |at: f64| {
        let at = snap(scale.to_device(at));
        #[expect(
            clippy::cast_possible_truncation,
            reason = "a whole number checked inside the i32 range"
        )]
        let whole = at as i32;
        (f64::from(whole) == at).then_some(whole)
    };
    Some(Point::new(whole(content.x)?, whole(content.y)?))
}

/// `area`, in the device pixels of a window at `scale`, in points.
pub(crate) fn in_points(area: Bounds<i32>, scale: DevicePixelRatio) -> Bounds<f64> {
    let logical = |at: i32| scale.to_logical(f64::from(at));
    Bounds::new(
        Point::new(logical(area.origin.x), logical(area.origin.y)),
        Size::new(logical(area.size.width), logical(area.size.height)),
    )
}

/// The frame AppKit is given for `area`, points of the desktop down from its top left, under a
/// primary screen `primary_height` tall.
pub(crate) fn frame_of(area: Bounds<f64>, primary_height: f64) -> Bounds<f64> {
    let bottom = primary_height - (area.origin.y + area.size.height);
    Bounds::new(Point::new(area.origin.x, bottom), area.size)
}

#[cfg(test)]
mod tests {
    use flui_platform::{
        DesktopOrigin, DisplayBounds, DisplayDescription, DisplayKey, DisplayRegistry,
    };

    use super::*;

    fn scale(scale: f64) -> DevicePixelRatio {
        DevicePixelRatio::try_new(scale).expect("a scale")
    }

    #[test]
    fn a_popup_stands_where_its_page_was_placed_at_every_scale() {
        for ratio in [1.0, 2.0] {
            let scale = scale(ratio);
            let content = device_point(Point::new(100.0, -40.5), scale).expect("on the desktop");
            #[expect(clippy::cast_possible_truncation, reason = "one or two")]
            let whole = ratio as i32;
            let surface = Bounds::new(
                Point::new(content.x + 300 * whole, content.y + 200 * whole),
                Size::new(180 * whole, 90 * whole),
            );
            let area = in_points(surface, scale);
            assert_eq!(area.origin.x, 400.0);
            assert!((area.origin.y - 159.5).abs() <= 0.5, "{area:?}");
            let frame = frame_of(area, 1000.0);
            assert_eq!(frame.size, Size::new(180.0, 90.0));
            assert_eq!(frame.origin.y, 1000.0 - area.origin.y - 90.0);
        }
        assert_eq!(device_point(Point::new(1e12, 0.0), scale(2.0)), None);
        assert_eq!(device_point(Point::new(f64::NAN, 0.0), scale(2.0)), None);
    }

    /// AppKit lays the screens out in points, a Retina one like the rest.
    #[test]
    fn a_window_sees_the_screens_around_it_in_points() {
        let registry = DisplayRegistry::new();
        let id = registry.mint(&DisplayKey::Injected(1)).expect("an id");
        let usable = Rect::from_ltrb(0.0, 25.0, 800.0, 560.0);
        let bounds = DisplayBounds::try_new(Size::new(800.0, 600.0), usable).expect("bounds");
        let origin = DesktopOrigin::new(1000, 0);
        let display = DisplayDescription::new(id, "Retina", origin, bounds, scale(2.0));
        let displays = DisplaySnapshot::empty()
            .successor(vec![display])
            .expect("a snapshot");
        let PopupArea::Screen(areas) = popup_area(&displays, Point::new(1100.0, 125.0)) else {
            panic!("a window among screens")
        };
        let around = Rect::from_ltrb(-100.0, -100.0, 700.0, 435.0);
        assert_eq!(areas.areas(), [around]);
    }
}
