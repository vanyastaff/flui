//! PlatformWindow has no default reveal: every implementation states it.

fn main() {
    use std::rc::Rc;
    use std::sync::Arc;

    use flui_platform::input::regions::InputRegion;
    use flui_platform::*;

    struct Deferred(WindowId);

    impl PlatformWindow for Deferred {
        fn id(&self) -> WindowId { self.0 }
        fn gesture_geometry(&self) -> Result<Option<GestureGeometry>, PreferenceQueryError> {
            Ok(None)
        }
        fn request_redraw(&self) {}
        fn request_frame_at(&self, _: Option<EventTime>) {}
        fn redraw_requester(&self) -> Arc<dyn RedrawRequester> { Arc::new(|| {}) }
        fn surface_target(&self) -> Arc<dyn SurfaceTarget> { unimplemented!() }
        fn state(&self) -> WindowState {
            WindowState::new(WindowGeometry::EMPTY, WindowExtent::ZERO)
        }
        fn apply(&self, command: AdmittedCommand) -> Result<(), ApplyError> {
            command.against(&self.state().capabilities)?;
            Ok(())
        }
        fn text_input(&self) -> Option<Rc<dyn PlatformTextInput>> { None }
        fn haptics(&self) -> Option<Rc<dyn haptics::PlatformHaptics>> { None }
        fn system_chrome(&self) -> Option<Rc<dyn PlatformSystemChrome>> { None }
        fn system_navigation(&self) -> Option<Rc<dyn PlatformSystemNavigation>> { None }
        fn drag_source(&self) -> Option<Rc<dyn transfer::drag::PlatformDragSource>> { None }
        fn window_at(&self, _: flui_foundation::geometry::Point<f64>) -> WindowAt {
            WindowAt::Unknown
        }
        fn set_input_regions(&self, _: &[InputRegion]) -> Result<(), Unsupported> {
            Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform))
        }
        fn set_cursor(&self, _: &Cursor) -> Result<(), CursorError> { Ok(()) }
        fn set_frame_rate_hint(&self, _: FrameRateHint) -> Result<(), Unsupported> {
            Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform))
        }
        // No `reveal_after_first_frame`.
    }
}
