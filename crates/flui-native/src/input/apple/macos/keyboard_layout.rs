//! The macOS keyboard layout, the input position of the host's table
//! (`host::Input`): the localized name of the current keyboard layout input
//! source, read through Text Input Sources (HIToolbox), and the distributed
//! notification that says the selected source changed.
//!
//! The name is the one the input menu shows ("U.S.", "German"), as X11 and
//! Wayland give XKB's. Text Input Sources asserts the main queue on current
//! macOS, so every read takes the `MainThreadMarker` the loop holds.
//!
//! The loop keeps the callback in its `LayoutCallback` and, from the first
//! registration, the observation that calls it; both live as long as the loop.
//! The distributed centre suspends delivery while the application is inactive
//! unless asked otherwise; the lifecycle's notice sources ask for delivery
//! while the loop runs.

#![expect(
    unsafe_code,
    reason = "Text Input Sources is HIToolbox's C API, declared and called here"
)]

use std::ptr::NonNull;
use std::rc::Rc;

use objc2::MainThreadMarker;
use objc2_core_foundation::{CFRetained, CFString, CFType};
use objc2_foundation::{NSDistributedNotificationCenter, NSString};

use crate::host;
use crate::owner::apple::MacOSLoop;
use crate::owner::apple::NativeOwner;
use crate::owner::apple::macos::observation::Observation;
use crate::owner::layout_callback::LayoutCallback;
use crate::owner::panic_boundary::AfterPanic;

/// The distributed notification Text Input Sources posts when the selected
/// keyboard input source changes: the value of
/// `kTISNotifySelectedKeyboardInputSourceChanged`, which a test reads against
/// the framework's own constant.
const SELECTED_SOURCE_CHANGED: &str =
    "com.apple.Carbon.TISNotifySelectedKeyboardInputSourceChanged";

// Text Input Sources, which the Carbon umbrella framework exports.
// `flui-system` declares the same functions for its shortcut layouts; it is a
// sibling crate this one cannot depend on, and `flui-platform` holds no OS
// bindings, so this host declares the few it reads itself.
#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    /// The current keyboard layout input source, retained for the caller
    /// (the Create rule); null when the system gives none. Main thread only.
    fn TISCopyCurrentKeyboardLayoutInputSource() -> Option<NonNull<CFType>>;
    /// The value of `source`'s property `key`, owned by `source` (the Get
    /// rule); null when the source has none.
    fn TISGetInputSourceProperty(source: &CFType, key: &CFString) -> Option<NonNull<CFType>>;
    /// The property key of a source's localized name, a `CFString`.
    static kTISPropertyLocalizedName: Option<&'static CFString>;
    /// The name [`SELECTED_SOURCE_CHANGED`] restates.
    #[cfg(test)]
    static kTISNotifySelectedKeyboardInputSourceChanged: Option<&'static CFString>;
}

/// The input position is the loop's: it reads the layout on the main thread
/// the loop proves, and keeps the callback in the loop's slot.
impl host::Input<MacOSLoop> for MacOSLoop {
    fn keyboard_layout(owner: &MacOSLoop) -> String {
        current_layout_name(owner.main)
    }

    fn on_keyboard_layout_change(owner: &MacOSLoop, callback: Box<dyn FnMut()>) {
        owner
            .layout_observation
            .get_or_init(|| observe_changes(&owner.layout_changed, owner.main));
        owner.layout_changed.register(callback);
    }
}

/// The localized name of the current keyboard layout input source; empty
/// when the system gives no source or the source no name.
fn current_layout_name(_main: MainThreadMarker) -> String {
    // SAFETY: called on the main thread, which `_main` proves and Text Input
    // Sources requires; it takes no argument.
    let Some(source) = (unsafe { TISCopyCurrentKeyboardLayoutInputSource() }) else {
        return String::new();
    };
    // SAFETY: a Copy function hands its caller the one reference it took,
    // which `CFRetained` gives back as it drops at the end of this function.
    let source = unsafe { CFRetained::from_raw(source) };
    // SAFETY: HIToolbox defines the constant, and the loader initialises it
    // before any Rust code runs; nothing writes it afterwards.
    let Some(key) = (unsafe { kTISPropertyLocalizedName }) else {
        return String::new();
    };
    // SAFETY: `source` is a live input source and `key` one of its property
    // keys; on the main thread, as above.
    let property = unsafe { TISGetInputSourceProperty(&source, key) };
    // SAFETY: a property Text Input Sources returns is a live CF object that
    // `source` owns, and `source` outlives the borrow, which `name_of` copies
    // out of before it returns.
    name_of(property.map(|property| unsafe { property.as_ref() }))
}

/// What a source's localized-name property reads as: its text when it is a
/// string, and empty when it is missing or of another type.
fn name_of(property: Option<&CFType>) -> String {
    property
        .and_then(CFType::downcast_ref::<CFString>)
        .map_or_else(String::new, CFString::to_string)
}

/// Call `slot`'s callback each time the selected keyboard input source
/// changes, until the returned observation is dropped. The distributed centre
/// delivers on the main thread, where the handler reaches the slot through a
/// handle bound to it; a callback's panic resumes into the observation's
/// `os_entry`.
fn observe_changes(slot: &Rc<LayoutCallback>, main: MainThreadMarker) -> Observation {
    let slot = NativeOwner::new(Rc::downgrade(slot), main);
    Observation::new(
        NSDistributedNotificationCenter::defaultCenter().into_super(),
        &NSString::from_str(SELECTED_SOURCE_CHANGED),
        // What the AppKit entries that run the application's window handler
        // answer after its panic: `FluiContentView::input` and `keyDown:` in
        // `owner/apple/macos/content_view.rs`, into which
        // `WindowDelivery`'s first panic resumes.
        AfterPanic::Answer(|()| ()),
        move || {
            if let Some(main) = MainThreadMarker::new()
                && let Some(slot) = slot.get(main).upgrade()
            {
                slot.changed().or_resume(());
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use objc2_core_foundation::{CFArray, CFString, CFType};

    use super::{SELECTED_SOURCE_CHANGED, name_of};

    /// A name is the property's text; a missing property, an empty one and
    /// one of another type all read as no name.
    #[test]
    fn a_property_reads_as_its_text_or_as_no_name() {
        let german = CFString::from_str("German");
        let empty = CFString::from_str("");
        let array = CFArray::<CFType>::empty();
        assert_eq!(name_of(Some::<&CFType>(&german)), "German");
        assert_eq!(name_of(Some::<&CFType>(&empty)), "");
        assert_eq!(name_of(Some::<&CFType>(&array)), "");
        assert_eq!(name_of(None), "");
    }

    /// The notification the loop observes is the one Text Input Sources
    /// names.
    #[test]
    fn the_observed_name_is_the_frameworks() {
        // SAFETY: HIToolbox defines the constant, and the loader initialises
        // it before any Rust code runs; nothing writes it afterwards.
        let name = unsafe { super::kTISNotifySelectedKeyboardInputSourceChanged }
            .expect("HIToolbox defines the notification's name");
        assert_eq!(name.to_string(), SELECTED_SOURCE_CHANGED);
    }
}
