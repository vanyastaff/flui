//! `AVFoundation`'s player against the rows every player is held to (ADR-0604 §5), in a window of
//! `AppKit`'s. It plays real films, with their sound off.
//!
//! Its own harness: views are made on the main thread, which a libtest worker is not. The case
//! builds wherever the macOS target is type-checked, and runs only on a Mac.

fn main() {
    #[cfg(target_os = "macos")]
    {
        let mut arguments = libtest_mimic::Arguments::from_args();
        arguments.test_threads = Some(1);
        let rows = libtest_mimic::Trial::test("avfoundation_is_a_player_as_every_other", || {
            rows::avfoundation_is_a_player_as_every_other();
            Ok(())
        });
        libtest_mimic::run(&arguments, vec![rows]).exit();
    }
}

/// The player's own source: it has no name outside its crate.
#[cfg(target_os = "macos")]
#[expect(
    dead_code,
    unused_imports,
    reason = "this harness runs no unit tests, which the crate's own does"
)]
#[path = "../src/apple/mod.rs"]
mod apple;
/// As [`apple`].
#[cfg(target_os = "macos")]
#[expect(
    dead_code,
    unused_imports,
    reason = "this harness runs no unit tests, which the crate's own does"
)]
#[path = "../src/mail.rs"]
mod mail;

#[cfg(target_os = "macos")]
#[expect(
    unsafe_code,
    reason = "AppKit's window, its picture and the player in it"
)]
mod rows {
    use std::cell::RefCell;
    use std::path::Path;
    use std::time::Duration;

    use flui_foundation::geometry::Point;
    use flui_platform::native_view::NativeContainer;
    use flui_platform::testing::{VideoHost, video_conformance};
    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSEventMask, NSView,
        NSWindow, NSWindowStyleMask,
    };
    use objc2_av_foundation::{AVPlayer, AVPlayerLayer, AVPlayerTimeControlStatus};
    use objc2_core_foundation::{CFRetained, CGPoint, CGRect, CGSize};
    use objc2_core_graphics::{
        CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGWindowImageOption,
        CGWindowListOption, kCGColorSpaceSRGB,
    };
    use objc2_foundation::{NSDate, NSDefaultRunLoopMode, NSPoint, NSRect, NSSize};

    use super::apple::Players;

    /// The place of a picture, and the content of the window.
    const PLACE: NSSize = NSSize::new(320.0, 180.0);
    /// `kCGImageAlphaPremultipliedLast | kCGBitmapByteOrder32Big`: red first.
    const RGBA: u32 = 1 | (4 << 12);

    define_class!(
        // SAFETY: `NSView` may be subclassed, the class adds nothing, and `MainThreadOnly` is
        // `NSView`'s own thread kind.
        #[unsafe(super(NSView))]
        #[thread_kind = MainThreadOnly]
        #[name = "FLUIVideoTestPlace"]
        /// Counts from its upper corner, as the host's own container does.
        struct Place;

        impl Place {
            #[unsafe(method(isFlipped))]
            fn is_flipped(&self) -> bool {
                true
            }
        }
    );

    /// A window that is as large as a place, with the newest place in it.
    struct Window {
        application: Retained<NSApplication>,
        native: Retained<NSWindow>,
        newest: RefCell<Option<Retained<NSView>>>,
        /// The player whose picture was in a place last.
        player: RefCell<Option<Retained<AVPlayer>>>,
    }

    impl Window {
        fn new(main: MainThreadMarker) -> Self {
            let application = NSApplication::sharedApplication(main);
            application.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
            application.finishLaunching();
            let area = NSRect::new(NSPoint::new(100.0, 100.0), PLACE);
            // SAFETY: the designated initializer, on the main thread; the window is not released
            // as it closes, since this holds it.
            let native = unsafe {
                let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                    NSWindow::alloc(main),
                    area,
                    NSWindowStyleMask::Borderless,
                    NSBackingStoreType::Buffered,
                    false,
                );
                window.setReleasedWhenClosed(false);
                window
            };
            native.orderFrontRegardless();
            Self {
                application,
                native,
                newest: RefCell::default(),
                player: RefCell::default(),
            }
        }

        /// The player of the picture that is in the newest place, if one is.
        fn found(&self) -> Option<Retained<AVPlayer>> {
            let newest = self.newest.borrow();
            let layer = newest.as_ref()?.layer()?;
            // SAFETY: a getter of an object of the main thread.
            let inside = unsafe { layer.sublayers() }?;
            let picture = (inside.iter()).find_map(|it| it.downcast::<AVPlayerLayer>().ok())?;
            // SAFETY: as above.
            unsafe { picture.player(self.native.mtm()) }
        }

        /// What the window server shows of the window, a pixel for each of its points.
        fn picture(&self) -> Option<CFRetained<CGImage>> {
            let number = u32::try_from(self.native.windowNumber()).ok()?;
            // The null rectangle is the window's own.
            #[expect(deprecated, reason = "what came after it asks the user first")]
            objc2_core_graphics::CGWindowListCreateImage(
                CGRect::new(
                    CGPoint::new(f64::INFINITY, f64::INFINITY),
                    CGSize::new(0.0, 0.0),
                ),
                CGWindowListOption::OptionIncludingWindow,
                number,
                CGWindowImageOption::BoundsIgnoreFraming | CGWindowImageOption::NominalResolution,
            )
        }
    }

    impl Drop for Window {
        fn drop(&mut self) {
            self.native.close();
        }
    }

    impl VideoHost for Window {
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
            if let Some(player) = self.found() {
                self.player.replace(Some(player));
            }
        }

        fn container(&self) -> (NativeContainer, f64) {
            let area = NSRect::new(NSPoint::ZERO, PLACE);
            let container = Place::alloc(self.native.mtm()).set_ivars(());
            // SAFETY: `NSView`'s designated initializer, on an instance whose ivars are set.
            let container: Retained<Place> =
                unsafe { msg_send![super(container), initWithFrame: area] };
            let container = container.into_super();
            let content = self.native.contentView().expect("a window with a content");
            content.addSubview(&container);
            if let Some(before) = self.newest.replace(Some(container.clone())) {
                before.removeFromSuperview();
            }
            (NativeContainer::new(container), 1.0)
        }

        fn films(&self) -> &Path {
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/testdata"))
        }

        fn screen(&self, at: Point<f64>) -> Option<[u8; 3]> {
            let Some(image) = self.picture() else {
                let is_required = std::env::var_os("FLUI_REQUIRE_INPUT_DESKTOP");
                assert!(
                    is_required.is_none_or(|it| it != "1"),
                    "the picture cannot be read"
                );
                println!("  the window server gives no picture of the window");
                return None;
            };
            let mut pixel = [0_u8; 4];
            // SAFETY: a constant of the framework's.
            let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }));
            let space = space.expect("a colour space");
            // SAFETY: `pixel` holds the four bytes of one pixel, and the context that draws into it
            // goes before it is read.
            let context = unsafe {
                CGBitmapContextCreate(pixel.as_mut_ptr().cast(), 1, 1, 8, 4, Some(&*space), RGBA)
            };
            let context = context.expect("a bitmap of one pixel");
            // Its corner is the lower one: the image lies so that the pixel is the one asked for.
            let whole = CGRect::new(
                CGPoint::new(-at.x.floor(), at.y.floor() + 1.0 - PLACE.height),
                CGSize::new(PLACE.width, PLACE.height),
            );
            CGContext::draw_image(Some(&*context), whole, Some(&*image));
            drop(context);
            let [red, green, blue, _] = pixel;
            Some([red, green, blue])
        }

        fn clock(&self) -> (Duration, bool) {
            let player = self.player.borrow();
            let player = player.as_ref().expect("a film is open");
            // SAFETY: getters of an object of the main thread, and a function of a value.
            let (at, control) =
                unsafe { (player.currentTime().seconds(), player.timeControlStatus()) };
            let at = Duration::try_from_secs_f64(at).unwrap_or_default();
            (at, control == AVPlayerTimeControlStatus::Playing)
        }
    }

    pub(super) fn avfoundation_is_a_player_as_every_other() {
        let main = MainThreadMarker::new().expect("the main thread");
        video_conformance(|turns| Players::new(main, turns), &Window::new(main));
    }
}
