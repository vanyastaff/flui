//! The text input view's positions and ranges are `accesskit_ios`'s
//! `TextPosition` and `TextRange`: UTF-16 offsets into the field's document,
//! the unit the store counts in. VoiceOver hands a position from the
//! adapter's stand-in for a field to the view that edits it and back, so both
//! make and read the same classes.
//!
//! The adapter is built on objc2 0.5 beside FLUI's 0.6. The two meet here
//! only, through raw pointers to the same Objective-C objects.

#![expect(
    unsafe_code,
    reason = "moves Objective-C objects between the two objc2 generations, which have no safe conversion"
)]

use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2_ui_kit::{UITextPosition, UITextRange};

/// A position at `offset`.
pub(super) fn position(mtm: MainThreadMarker, offset: Utf16Offset) -> Retained<UITextPosition> {
    let made = accesskit_ios::TextPosition::new(adapter_marker(mtm), offset.get());
    let raw = objc2_05::rc::Retained::into_raw(made);
    // SAFETY: `raw` is a +1 reference to an `AccessKitTextPosition`, a
    // subclass of `UITextPosition`; ownership of that reference moves to the
    // returned handle, and the object is the same whichever generation of
    // objc2 holds it.
    unsafe { Retained::from_raw(raw.cast::<UITextPosition>()) }
        .expect("BUG: the adapter's TextPosition::new returns an object")
}

/// A range over `range`.
pub(super) fn range(mtm: MainThreadMarker, range: Utf16Range) -> Retained<UITextRange> {
    let made =
        accesskit_ios::TextRange::new(adapter_marker(mtm), range.start().get()..range.end().get());
    let raw = objc2_05::rc::Retained::into_raw(made);
    // SAFETY: as in `position`, for an `AccessKitTextRange`, a subclass of
    // `UITextRange`.
    unsafe { Retained::from_raw(raw.cast::<UITextRange>()) }
        .expect("BUG: the adapter's TextRange::new returns an object")
}

/// The offset of `position`; `None` for a position neither the view nor the
/// adapter made.
pub(super) fn offset(position: &UITextPosition) -> Option<Utf16Offset> {
    let raw = std::ptr::from_ref(position).cast::<objc2_ui_kit_02::UITextPosition>();
    // SAFETY: `raw` points at the live `UITextPosition` borrowed for this
    // call, the same Objective-C class under the older binding.
    let position = unsafe { &*raw };
    accesskit_ios::TextPosition::index(position).map(Utf16Offset::new)
}

/// The range `range` covers; `None` for a range neither the view nor the
/// adapter made, or one whose end comes before its start.
pub(super) fn covered(range: &UITextRange) -> Option<Utf16Range> {
    let raw = std::ptr::from_ref(range).cast::<objc2_ui_kit_02::UITextRange>();
    // SAFETY: as in `offset`, for a `UITextRange`.
    let range = unsafe { &*raw };
    let covered = accesskit_ios::TextRange::range(range)?;
    Utf16Range::try_new(
        Utf16Offset::new(covered.start),
        Utf16Offset::new(covered.end),
    )
}

/// The older generation's proof of the main thread, from FLUI's.
fn adapter_marker(_: MainThreadMarker) -> objc2_foundation_02::MainThreadMarker {
    // SAFETY: holding FLUI's marker proves this runs on the main thread.
    unsafe { objc2_foundation_02::MainThreadMarker::new_unchecked() }
}
