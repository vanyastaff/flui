//! A release cannot start a pointer sequence.

fn main() {
    use flui_foundation::geometry::Point;
    use flui_platform::EventTime;
    use flui_platform::input::pointer::*;
    let info = PointerSource::new(PointerId::try_from(1_u64).unwrap(), PointerKind::Mouse);
    let at = PointerSample::new(EventTime::from_nanos(0), PointerPosition::try_new(Point::new(0.0, 0.0)).unwrap());
    let button = PointerRelease::new(info, PointerButton::PRIMARY, PointerButtons::NONE, at);
    let _ = PointerEvent::Down(button);
}
