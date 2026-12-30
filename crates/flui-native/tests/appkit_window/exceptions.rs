//! What an Objective-C exception was. One that reaches a `catch_unwind` ends the process with
//! "Rust cannot catch foreign exceptions" and no word of its name, its reason or who raised it.

#![expect(
    unsafe_code,
    reason = "the Objective-C runtime's hook, and a message to what was thrown"
)]

use std::backtrace::Backtrace;
use std::sync::OnceLock;

use objc2::ffi::objc_setExceptionPreprocessor;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_foundation::NSString;

type Preprocessor = unsafe extern "C" fn(*mut AnyObject) -> *mut AnyObject;

/// Foundation's own, which notes the call stack in the exception.
static FOUNDATIONS: OnceLock<Preprocessor> = OnceLock::new();

/// Has every exception written to the error stream as it is thrown, those AppKit catches itself
/// too.
pub(super) fn are_told() {
    // SAFETY: `tell` has the signature the runtime declares, and lives as long as the process.
    let before = unsafe { objc_setExceptionPreprocessor(tell) };
    let is_first = FOUNDATIONS.set(before).is_ok();
    assert!(is_first, "the harness asks once");
}

unsafe extern "C" fn tell(thrown: *mut AnyObject) -> *mut AnyObject {
    // SAFETY: the runtime hands over the live object that is thrown; every object of the system's
    // answers `debugDescription`, and no exception is none.
    let said: Option<Retained<NSString>> = unsafe { thrown.as_ref() }
        .and_then(|thrown| unsafe { msg_send![thrown, debugDescription] });
    let said = said.map_or_default(|said| said.to_string());
    eprintln!(
        "Objective-C exception: {said}\n{}",
        Backtrace::force_capture()
    );
    match FOUNDATIONS.get() {
        // SAFETY: the preprocessor that was there before, with the object it was made for.
        Some(foundations) => unsafe { foundations(thrown) },
        None => thrown,
    }
}
