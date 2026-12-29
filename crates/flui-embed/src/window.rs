//! The window contract, played by a rectangle of the application's own picture.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{Bounds, Point, WindowMetrics};
use flui_platform::haptics::PlatformHaptics;
use flui_platform::input::regions::InputRegion;
use flui_platform::text::store::TextStoreStatus;
use flui_platform::transfer::drag::PlatformDragSource;
use flui_platform::{
    AdmittedCommand, ApplyError, Availability, Cursor, CursorError, CursorIcon, EventTime,
    FrameRateHint, GestureGeometry, PlatformSystemChrome, PlatformSystemNavigation,
    PlatformTextInput, PlatformWindow, PreferenceQueryError, RedrawRequester, SurfaceTarget,
    SwapChainStatistics, Unsupported, UnsupportedReason, WindowAt, WindowCapabilities,
    WindowExtent, WindowFocus, WindowGeometry, WindowId, WindowIdMint, WindowRevision, WindowState,
};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};

use crate::wake::LoopWake;

/// The window an embedded interface believes it is in. Its state is what the application said, and
/// it honours no command: the application's window is not the interface's to change.
pub(crate) struct EmbeddedWindow {
    id: WindowId,
    metrics: Cell<WindowMetrics>,
    visible: Cell<bool>,
    focused: Cell<bool>,
    revision: Cell<WindowRevision>,
    capabilities: WindowCapabilities,
    cursor: RefCell<Cursor>,
    text_input: Rc<EmbeddedTextInput>,
    wake: Arc<LoopWake>,
}

impl EmbeddedWindow {
    pub(crate) fn new(metrics: WindowMetrics, wake: Arc<LoopWake>) -> Self {
        let mut capabilities = WindowCapabilities::NONE.into_parts();
        // Every cursor reaches the application, which shows what it can.
        capabilities.cursor_image = Availability::Native;
        Self {
            id: WindowIdMint::new()
                .next()
                .expect("BUG: a fresh mint issues its first id"),
            metrics: Cell::new(metrics),
            visible: Cell::new(true),
            focused: Cell::new(true),
            revision: Cell::new(WindowRevision::ZERO),
            capabilities: capabilities
                .into_capabilities()
                .publish()
                .expect("BUG: a process makes far fewer than u64::MAX windows"),
            cursor: RefCell::new(Cursor::Icon(CursorIcon::Default)),
            text_input: Rc::new(EmbeddedTextInput::default()),
            wake,
        }
    }

    pub(crate) fn metrics(&self) -> WindowMetrics {
        self.metrics.get()
    }

    /// Takes the application's `metrics`, and answers whether they are other than before.
    pub(crate) fn set_metrics(&self, metrics: WindowMetrics) -> bool {
        self.changed(self.metrics.replace(metrics) != metrics)
    }

    /// Takes whether the application shows the interface, and answers whether that changed.
    pub(crate) fn set_visible(&self, visible: bool) -> bool {
        self.changed(self.visible.replace(visible) != visible)
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.visible.get()
    }

    /// Takes whether the interface has the keyboard, and answers whether that changed.
    pub(crate) fn set_focused(&self, focused: bool) -> bool {
        self.changed(self.focused.replace(focused) != focused)
    }

    /// Advances the revision of the state when `changed`, and passes it on.
    fn changed(&self, changed: bool) -> bool {
        if changed {
            let next = self.revision.get().next();
            self.revision
                .set(next.expect("BUG: an application makes far fewer than u64::MAX changes"));
        }
        changed
    }

    pub(crate) fn cursor(&self) -> Cursor {
        self.cursor.borrow().clone()
    }

    pub(crate) fn text_input_target(&self) -> Option<TextInputTarget> {
        self.text_input.target()
    }
}

impl PlatformWindow for EmbeddedWindow {
    fn id(&self) -> WindowId {
        self.id
    }

    fn gesture_geometry(&self) -> Result<Option<GestureGeometry>, PreferenceQueryError> {
        Ok(None)
    }

    fn request_redraw(&self) {
        self.wake.wake();
    }

    /// Asked of a window whose surface is kept while it is covered. This one's is not.
    fn request_frame_at(&self, _: Option<EventTime>) {}

    fn redraw_requester(&self) -> Arc<dyn RedrawRequester> {
        let wake = Arc::clone(&self.wake);
        Arc::new(move || wake.wake())
    }

    fn surface_target(&self) -> Arc<dyn SurfaceTarget> {
        Arc::new(NoSurface)
    }

    fn state(&self) -> WindowState {
        let metrics = self.metrics.get();
        let extent = WindowExtent::try_new(metrics.logical())
            .expect("BUG: a window's metrics have a finite, positive logical size");
        let focus = WindowFocus::reported(self.focused.get(), self.focused.get());
        let mut state = WindowState::new(WindowGeometry::unplaced(extent), extent)
            .with_visible(self.visible.get())
            .with_focus(focus)
            .with_metrics(Some(metrics))
            .with_capabilities(self.capabilities);
        state.revision = self.revision.get();
        state
    }

    fn apply(&self, command: AdmittedCommand) -> Result<(), ApplyError> {
        // Its capabilities honour the normal mode alone, which it is always in.
        command.against(&self.capabilities)?;
        Ok(())
    }

    fn set_cursor(&self, cursor: &Cursor) -> Result<(), CursorError> {
        cursor.clone_into(&mut self.cursor.borrow_mut());
        Ok(())
    }

    fn text_input(&self) -> Option<Rc<dyn PlatformTextInput>> {
        Some(Rc::clone(&self.text_input) as Rc<dyn PlatformTextInput>)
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

    fn drag_source(&self) -> Option<Rc<dyn PlatformDragSource>> {
        None
    }

    fn window_at(&self, _: Point<f64>) -> WindowAt {
        WindowAt::Unknown
    }

    fn reveal_after_first_frame(&self) {}

    fn set_frame_rate_hint(&self, _: FrameRateHint) -> Result<(), Unsupported> {
        Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform))
    }

    fn set_input_regions(&self, _: &[InputRegion]) -> Result<(), Unsupported> {
        Err(Unsupported::new(UnsupportedReason::NotOnThisPlatform))
    }
}

/// Where the interface takes text, for the application's input method: its candidate window goes
/// beside [`caret`](Self::caret).
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct TextInputTarget {
    /// The caret in logical pixels from the interface's corner; `None` until a field was laid out. While
    /// the focus goes from one field to another it is the last one's until the new one is laid out.
    pub caret: Option<Bounds<f64>>,
    /// What the field is for, and whether its text is protected.
    pub status: TextStoreStatus,
    /// How many times a field kept what was being composed and asked the input method to forget
    /// it. When it grows, the application resets its input method, or the text is typed twice.
    pub discarded_compositions: u64,
}

/// What the interface asked of an input method, kept for the application to read.
#[derive(Default)]
struct EmbeddedTextInput {
    allowed: Cell<bool>,
    caret: Cell<Option<Bounds<f64>>>,
    status: Cell<Option<TextStoreStatus>>,
    discarded: Cell<u64>,
}

impl EmbeddedTextInput {
    fn target(&self) -> Option<TextInputTarget> {
        let status = self.status.get()?;
        self.allowed.get().then(|| TextInputTarget {
            caret: self.caret.get(),
            status,
            discarded_compositions: self.discarded.get(),
        })
    }
}

impl PlatformTextInput for EmbeddedTextInput {
    fn set_ime_allowed(&self, allowed: bool) {
        self.allowed.set(allowed);
        if !allowed {
            self.caret.set(None);
        }
    }

    fn set_ime_cursor_area(&self, area: Bounds<f64>) {
        self.caret.set(Some(area));
    }

    fn discard_composition(&self) {
        self.discarded.set(self.discarded.get().saturating_add(1));
    }

    fn set_field_status(&self, status: TextStoreStatus) {
        self.status.set(Some(status));
    }
}

/// The interface is drawn into a texture, on no surface of a window system.
struct NoSurface;

impl HasWindowHandle for NoSurface {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        Err(HandleError::Unavailable)
    }
}

impl HasDisplayHandle for NoSurface {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        Err(HandleError::Unavailable)
    }
}

impl SurfaceTarget for NoSurface {
    fn pre_present_notify(&self, _: Option<flui_foundation::FrameStamp>, _: SwapChainStatistics) {}

    fn keep_past_close(&self) {}
}
