//! The page of `NativeView` in Edge's web view, which draws into a visual of the window's.

#![expect(unsafe_code, reason = "Edge's web view is reached through COM")]

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui::geometry::{Point, Size};
use flui::platform::native_view::{
    FocusSide, MountedNativeView, NativeViewError, NativeViewEvents, NativeViewMessage,
    NativeViewMounting,
};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_MOUSE_EVENT_KIND, COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS,
    COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT, COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS,
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2CompositionController,
    ICoreWebView2Controller, ICoreWebView2Controller3, ICoreWebView2Environment,
    ICoreWebView2Environment3,
};
use webview2_com::{
    CreateCoreWebView2CompositionControllerCompletedHandler,
    CreateCoreWebView2EnvironmentCompletedHandler, CursorChangedEventHandler,
    FocusChangedEventHandler, MoveFocusRequestedEventHandler, NavigationCompletedEventHandler,
    ProcessFailedEventHandler,
};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::DirectComposition::{IDCompositionDevice, IDCompositionVisual};
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::WindowsAndMessaging::{
    HCURSOR, SetCursor, WM_MOUSEFIRST, WM_MOUSELAST, WM_SETCURSOR,
};
use windows::core::{HSTRING, Interface as _, PCWSTR};
use windows_numerics::Matrix3x2;

/// The web view, from the ask for it on: Edge makes it over several turns of the window's thread.
struct Page {
    device: IDCompositionDevice,
    visual: IDCompositionVisual,
    size: Cell<(Size<f64>, f64)>,
    /// Its corner in the window, by which Edge places its menus and the input method's list.
    origin: Cell<Point<f64>>,
    made: RefCell<Option<ICoreWebView2CompositionController>>,
    /// The keyboard came before the web view.
    waits_for_focus: Cell<Option<FocusSide>>,
    /// The mouse is over the page, as it was told last.
    is_under_the_mouse: Cell<bool>,
}

/// The page goes with this.
pub(super) struct Shown(Rc<Page>);

pub(super) fn page(mounting: NativeViewMounting) -> Result<Shown, NativeViewError> {
    type Native = (HWND, IDCompositionDevice, IDCompositionVisual);
    let native = mounting.container.get::<Native>().ok_or_else(|| {
        NativeViewError::Platform("the window is not composed of visuals".to_owned())
    })?;
    let (window, device, visual) = native.clone();
    let page = Rc::new(Page {
        device,
        visual,
        size: Cell::new((mounting.size, mounting.scale)),
        origin: Cell::default(),
        made: RefCell::new(None),
        waits_for_focus: Cell::new(None),
        is_under_the_mouse: Cell::new(false),
    });
    ask(window, Rc::downgrade(&page), mounting.events).map_err(refused)?;
    Ok(Shown(page))
}

fn refused(error: windows::core::Error) -> NativeViewError {
    NativeViewError::Platform(error.to_string())
}

/// Asks Edge for a web view, which fills `page` if that is there still.
fn ask(window: HWND, page: Weak<Page>, events: NativeViewEvents) -> windows::core::Result<()> {
    let failed = events.clone();
    let made = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |asked, environment: Option<ICoreWebView2Environment>| {
            let told = events.clone();
            let ready = CreateCoreWebView2CompositionControllerCompletedHandler::create(Box::new(
                move |asked, controller| {
                    let filled = asked.and_then(|()| match (page.upgrade(), controller) {
                        (Some(page), Some(controller)) => fill(&page, controller, &told),
                        _ => Ok(()),
                    });
                    filled.inspect_err(|error| told.failed(refused(error.clone())))
                },
            ));
            let asked = asked.and_then(|()| {
                let environment = environment.ok_or_else(windows::core::Error::empty)?;
                let environment = environment.cast::<ICoreWebView2Environment3>()?;
                // SAFETY: FLUI's window, of this thread, and a handler that owns what it holds.
                unsafe { environment.CreateCoreWebView2CompositionController(window, &ready) }
            });
            asked.inspect_err(|error| failed.failed(refused(error.clone())))
        },
    ));
    let profile = HSTRING::from(
        std::env::temp_dir()
            .join("flui-gallery-webview2")
            .as_os_str(),
    );
    // SAFETY: the paths live through the call, and the handler owns what it holds.
    unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &profile, None, &made) }
}

fn fill(
    page: &Rc<Page>,
    composition: ICoreWebView2CompositionController,
    events: &NativeViewEvents,
) -> windows::core::Result<()> {
    let controller = composition.cast::<ICoreWebView2Controller>()?;
    let html = HSTRING::from(super::HTML);
    let mut token = 0;
    let ready = events.clone();
    let loaded = NavigationCompletedEventHandler::create(Box::new(move |_, _| {
        ready.ready();
        Ok(())
    }));
    let came = events.clone();
    let focused = FocusChangedEventHandler::create(Box::new(move |_, _| {
        came.focused();
        Ok(())
    }));
    let left = events.clone();
    let leaves = MoveFocusRequestedEventHandler::create(Box::new(move |_, asked| {
        let Some(asked) = asked else { return Ok(()) };
        let mut reason = COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT;
        // SAFETY: `reason` is a stack local out-parameter.
        unsafe {
            asked.Reason(&raw mut reason)?;
            asked.SetHandled(true)?;
        }
        left.leaves(if reason == COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS {
            FocusSide::Start
        } else {
            FocusSide::End
        });
        Ok(())
    }));
    let under_it = Rc::downgrade(page);
    // Edge knows the cursor only after the move that asked for it.
    let cursor = CursorChangedEventHandler::create(Box::new(move |web, _| {
        let page = under_it.upgrade();
        if page.is_some_and(|page| page.is_under_the_mouse.get())
            && let Some(web) = web
        {
            set_cursor_of(&web)?;
        }
        Ok(())
    }));
    let crashed = events.clone();
    let failed = ProcessFailedEventHandler::create(Box::new(move |_, failed| {
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        if let Some(failed) = failed {
            // SAFETY: `kind` is a stack local out-parameter.
            unsafe { failed.ProcessFailedKind(&raw mut kind)? };
        }
        // Edge starts the others again by itself.
        if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
            || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
        {
            let why = "a process of the page's ended".to_owned();
            crashed.failed(NativeViewError::Platform(why));
        }
        Ok(())
    }));
    // SAFETY: calls on objects of this thread, whose handlers own what they hold; `token` is a
    // stack local, and no handler is taken away before its web view.
    unsafe {
        composition.SetRootVisualTarget(&page.visual)?;
        (controller.cast::<ICoreWebView2Controller3>()?)
            .SetShouldDetectMonitorScaleChanges(false)?;
        let web = controller.CoreWebView2()?;
        web.add_NavigationCompleted(&loaded, &raw mut token)?;
        web.add_ProcessFailed(&failed, &raw mut token)?;
        composition.add_CursorChanged(&cursor, &raw mut token)?;
        controller.add_GotFocus(&focused, &raw mut token)?;
        controller.add_MoveFocusRequested(&leaves, &raw mut token)?;
        web.NavigateToString(&html)?;
    }
    page.made.replace(Some(composition));
    page.lay_out()?;
    if let Some(from) = page.waits_for_focus.take() {
        page.focus(from)?;
    }
    Ok(())
}

/// The mouse has the cursor `web` shows where it is.
fn set_cursor_of(web: &ICoreWebView2CompositionController) -> windows::core::Result<()> {
    let mut cursor = HCURSOR::default();
    // SAFETY: `cursor` is a stack local out-parameter, and the system's own cursor is set on the
    // thread of the window that has the mouse.
    unsafe {
        web.Cursor(&raw mut cursor)?;
        // It has none before the page asked for one.
        if cursor.is_invalid() {
            return Err(windows::core::Error::empty());
        }
        SetCursor(Some(cursor));
    }
    Ok(())
}

impl Page {
    fn controller(&self) -> windows::core::Result<Option<ICoreWebView2Controller>> {
        let made = self.made.borrow().clone();
        made.map(|made| made.cast()).transpose()
    }

    /// The web view draws device pixels into a visual that counts in logical ones.
    fn lay_out(&self) -> windows::core::Result<()> {
        let Some(controller) = self.controller()? else {
            return Ok(());
        };
        let (_, scale) = self.size.get();
        let to_logical = Matrix3x2 {
            M11: (1.0 / scale) as f32,
            M22: (1.0 / scale) as f32,
            ..Matrix3x2::default()
        };
        // SAFETY: calls on objects of this thread, which read the values for the call.
        unsafe {
            (controller.cast::<ICoreWebView2Controller3>()?).SetRasterizationScale(scale)?;
            controller.SetBounds(self.bounds())?;
            self.visual.SetTransform2(&raw const to_logical)?;
            self.device.Commit()
        }
    }

    /// Where the web view is in the window, in device pixels. Its visual draws from its own corner
    /// whatever this says.
    fn bounds(&self) -> RECT {
        let ((size, scale), origin) = (self.size.get(), self.origin.get());
        let (left, top) = ((origin.x * scale).round(), (origin.y * scale).round());
        RECT {
            left: left as i32,
            top: top as i32,
            right: (left + (size.width * scale).ceil()) as i32,
            bottom: (top + (size.height * scale).ceil()) as i32,
        }
    }

    fn stand(&self) -> windows::core::Result<()> {
        let Some(controller) = self.controller()? else {
            return Ok(());
        };
        // SAFETY: calls on an object of this thread, with a plain value.
        unsafe {
            controller.SetBounds(self.bounds())?;
            controller.NotifyParentWindowPositionChanged()
        }
    }

    fn focus(&self, from: FocusSide) -> windows::core::Result<()> {
        let Some(controller) = self.controller()? else {
            self.waits_for_focus.set(Some(from));
            return Ok(());
        };
        let reason = match from {
            FocusSide::End => COREWEBVIEW2_MOVE_FOCUS_REASON_PREVIOUS,
            FocusSide::Start => COREWEBVIEW2_MOVE_FOCUS_REASON_NEXT,
        };
        // SAFETY: a call on an object of this thread.
        unsafe { controller.MoveFocus(reason) }
    }

    /// The mouse's messages by its older names, which a touch is told by too where nobody takes it.
    fn mouse(
        &self,
        web: &ICoreWebView2CompositionController,
        message: &NativeViewMessage,
    ) -> windows::core::Result<()> {
        let (_, scale) = self.size.get();
        let device = |side: f64| (side * scale) as i32;
        // One that leaves is nowhere, which Edge asks to have as zero.
        let position = (message.position)
            .filter(|_| message.number != WM_MOUSELEAVE)
            .unwrap_or_default();
        let kind = COREWEBVIEW2_MOUSE_EVENT_KIND(message.number as i32);
        let keys = COREWEBVIEW2_MOUSE_EVENT_VIRTUAL_KEYS((message.wparam & 0xffff) as i32);
        // The turn of a wheel, signed, or which of the extra buttons it is.
        let data = i32::from((message.wparam >> 16) as u16 as i16) as u32;
        let at = POINT {
            x: device(position.x),
            y: device(position.y),
        };
        // SAFETY: a call on an object of this thread, with plain values.
        unsafe { web.SendMouseInput(kind, keys, data, at) }
    }
}

impl MountedNativeView for Shown {
    fn resized(&mut self, size: Size<f64>, scale: f64) {
        self.0.size.set((size, scale));
        let _ = self.0.lay_out();
    }

    fn moved(&mut self, origin: Point<f64>) {
        self.0.origin.set(origin);
        let _ = self.0.stand();
    }

    fn focus(&mut self, from: FocusSide) {
        let _ = self.0.focus(from);
    }

    fn message(&mut self, message: &NativeViewMessage) -> Option<isize> {
        let web = self.0.made.borrow().clone()?;
        match message.number {
            WM_SETCURSOR => {
                set_cursor_of(&web).ok()?;
                Some(1)
            }
            WM_MOUSELEAVE | WM_MOUSEFIRST..=WM_MOUSELAST => {
                (self.0.is_under_the_mouse).set(message.number != WM_MOUSELEAVE);
                self.0.mouse(&web, message).ok()?;
                Some(0)
            }
            _ => None,
        }
    }
}

impl Drop for Shown {
    fn drop(&mut self) {
        if let Ok(Some(controller)) = self.0.controller() {
            // SAFETY: a call on an object of this thread, let go of here.
            let _ = unsafe { controller.Close() };
        }
    }
}
