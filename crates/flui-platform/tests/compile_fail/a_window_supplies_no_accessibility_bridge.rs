//! The accessibility bridge is not part of the window contract.

fn main() {
    use std::rc::Rc;
    use std::sync::Arc;

    use flui_foundation::geometry::Point;
    use flui_platform::input::regions::InputRegion;
    use flui_platform::{
        AdmittedCommand, ApplyError, Cursor, CursorError, EventTime, FrameRateHint,
        GestureGeometry, haptics::PlatformHaptics, PlatformSystemChrome, PlatformSystemNavigation,
        PlatformTextInput,
        PlatformWindow, PreferenceQueryError, RedrawRequester, SurfaceTarget, Unsupported,
        UnsupportedReason, WindowAt, WindowExtent, WindowGeometry, WindowId, WindowState,
    };

    struct Offscreen(WindowId);

    impl PlatformWindow for Offscreen {
        fn id(&self) -> WindowId {
            self.0
        }
        fn gesture_geometry(&self) -> Result<Option<GestureGeometry>, PreferenceQueryError> {
            Ok(None)
        }
        fn request_redraw(&self) {}
        fn request_frame_at(&self, _: Option<EventTime>) {}
        fn redraw_requester(&self) -> Arc<dyn RedrawRequester> {
            Arc::new(|| {})
        }
        fn surface_target(&self) -> Arc<dyn SurfaceTarget> {
            unimplemented!("the window never presents")
        }
        fn window_at(&self, _position: Point<f64>) -> WindowAt {
            WindowAt::Unknown
        }
        fn reveal_after_first_frame(&self) {}
        fn state(&self) -> WindowState {
            WindowState::new(WindowGeometry::EMPTY, WindowExtent::ZERO)
        }
        fn apply(&self, command: AdmittedCommand) -> Result<(), ApplyError> {
            // Under the capabilities of its own snapshot, the one place a
            // window reads what it honours.
            command.against(&self.state().capabilities)?;
            Ok(())
        }
        fn set_cursor(&self, _cursor: &Cursor) -> Result<(), CursorError> {
            Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform).into())
        }
        fn text_input(&self) -> Option<Rc<dyn PlatformTextInput>> {
            None
        }
        fn haptics(&self) -> Option<Rc<dyn PlatformHaptics>> {
            None
        }
        fn system_chrome(&self) -> Option<Rc<dyn PlatformSystemChrome>> {
            None
        }
        fn system_navigation(&self) -> Option<Rc<dyn PlatformSystemNavigation>> {
            None
        }
        fn drag_source(&self) -> Option<Rc<dyn flui_platform::transfer::drag::PlatformDragSource>> {
            None
        }
        fn set_frame_rate_hint(&self, _hint: FrameRateHint) -> Result<(), Unsupported> {
            Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform))
        }
        fn set_input_regions(&self, _regions: &[InputRegion]) -> Result<(), Unsupported> {
            Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform))
        }
        fn accessibility(&self) -> Option<()> { None }
    }
}
