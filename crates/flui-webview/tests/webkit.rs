//! `WebKit`'s engine against the rows every engine that asks where a page goes is held to
//! (ADR-0597 §4), in a window of `AppKit`'s.
//!
//! Its own harness: `WebKit`'s views are made on the main thread, which a libtest worker is not.
//! The case builds wherever the macOS target is type-checked, and runs only on a Mac.

fn main() {
    #[cfg(target_os = "macos")]
    {
        let mut arguments = libtest_mimic::Arguments::from_args();
        arguments.test_threads = Some(1);
        let rows = libtest_mimic::Trial::test("webkit_is_an_engine_as_every_other", || {
            rows::webkit_is_an_engine_as_every_other();
            Ok(())
        });
        libtest_mimic::run(&arguments, vec![rows]).exit();
    }
}

/// The engine's own source: it has no name outside its crate.
#[cfg(target_os = "macos")]
#[expect(
    dead_code,
    reason = "this harness runs no unit tests, which the crate's own does"
)]
#[path = "../src/orders.rs"]
mod orders;
/// As [`orders`].
#[cfg(target_os = "macos")]
#[expect(
    dead_code,
    unused_imports,
    reason = "this harness runs no unit tests, which the crate's own does"
)]
#[path = "../src/webkit/mod.rs"]
mod webkit;

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "AppKit's window, its events and a process that is ended"
)]
mod rows {
    use std::cell::RefCell;

    use flui_foundation::geometry::Point;
    use flui_platform::native_view::{MountedNativeView, NativeContainer};
    use flui_platform::testing::{EngineHost, EngineProcess, web_page_conformance};
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly as _, msg_send};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEvent, NSEventMask,
        NSEventModifierFlags, NSEventType, NSView, NSWindow, NSWindowStyleMask,
    };
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize};

    use super::webkit::WebKit;

    const SIGKILL: i32 = 9;

    unsafe extern "C" {
        fn kill(process: i32, signal: i32) -> i32;
    }

    /// A window whose content holds the containers, the newest over the others.
    struct Window {
        application: Retained<NSApplication>,
        native: Retained<NSWindow>,
        newest: RefCell<Option<Retained<NSView>>>,
    }

    impl Window {
        fn new(main: MainThreadMarker) -> Self {
            let application = NSApplication::sharedApplication(main);
            application.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            application.finishLaunching();
            let area = NSRect::new(NSPoint::ZERO, NSSize::new(500.0, 400.0));
            // SAFETY: the designated initializer, on the main thread; the window is not released
            // as it closes, since this holds it.
            let window = unsafe {
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    area,
                    NSWindowStyleMask::Titled,
                    NSBackingStoreType::Buffered,
                    false,
                );
                window.setReleasedWhenClosed(false);
                window
            };
            window.makeKeyAndOrderFront(None);
            Self {
                application,
                native: window,
                newest: RefCell::new(None),
            }
        }

        /// The web view that was put into the newest container.
        fn page(&self) -> Retained<NSView> {
            let newest = self.newest.borrow();
            let container = newest.as_ref().expect("a container");
            let views = container.subviews();
            views.iter().next().expect("a page in its container")
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            self.native.close();
        }
    }

    impl EngineHost for Window {
        const KEEPS_TEXTS: bool = false;

        fn pump(&self) {
            let end = NSDate::dateWithTimeIntervalSinceNow(0.005);
            // SAFETY: a constant of the framework's.
            let mode = unsafe { NSDefaultRunLoopMode };
            while let Some(event) = self
                .application
                .nextEventMatchingMask_untilDate_inMode_dequeue(
                    NSEventMask::Any,
                    Some(&end),
                    mode,
                    true,
                )
            {
                self.application.sendEvent(&event);
            }
        }

        fn container(&self) -> (NativeContainer, f64) {
            let main = self.native.mtm();
            let area = NSRect::new(
                NSPoint::ZERO,
                NSSize::new(Self::VIEW.width, Self::VIEW.height),
            );
            let container = NSView::initWithFrame(NSView::alloc(main), area);
            let content = self.native.contentView().expect("a window with a content");
            content.addSubview(&container);
            if let Some(before) = self.newest.replace(Some(container.clone())) {
                before.removeFromSuperview();
            }
            (NativeContainer::new(container), 1.0)
        }

        fn press(&self, _view: &mut dyn MountedNativeView, at: Point<f64>) {
            let page = self.page();
            // The window counts from its lower corner, and the page is in it.
            let at = NSPoint::new(at.x, Self::VIEW.height - at.y);
            for (number, kind) in [NSEventType::LeftMouseDown, NSEventType::LeftMouseUp]
                .into_iter()
                .enumerate()
            {
                let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
                    kind,
                    at,
                    NSEventModifierFlags::empty(),
                    0.0,
                    self.native.windowNumber(),
                    None,
                    0,
                    1,
                    if number == 0 { 1.0 } else { 0.0 },
                )
                .expect("a mouse event");
                if number == 0 {
                    page.mouseDown(&event);
                } else {
                    page.mouseUp(&event);
                }
            }
        }

        fn end_process(&self, which: EngineProcess) -> bool {
            if which == EngineProcess::Browser {
                // Its other processes are the system's, and shared with other applications.
                return false;
            }
            let page = self.page();
            // SAFETY: a getter `WebKit`'s own tests use, of a number, and the end of a process
            // that was started for this page.
            unsafe {
                let process: i32 = msg_send![&*page, _webProcessIdentifier];
                assert!(process > 0, "a page without a process");
                assert_eq!(kill(process, SIGKILL), 0, "the process was not ended");
            }
            true
        }
    }

    pub(super) fn webkit_is_an_engine_as_every_other() {
        let main = MainThreadMarker::new().expect("the main thread");
        web_page_conformance(WebKit::new(main, true), &Window::new(main));
    }
}
