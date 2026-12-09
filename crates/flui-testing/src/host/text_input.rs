//! The recording IME capability of a headless window.

#[cfg(doc)]
use super::HeadlessWindow;

use std::cell::RefCell;

use flui_foundation::geometry::Bounds;
use flui_platform::PlatformTextInput;
use flui_platform::text::store::TextStoreStatus;

/// The IME capability of a [`HeadlessWindow`] built with a text input.
#[derive(Debug, Default)]
pub(super) struct RecordingTextInput {
    pub(super) cursor_areas: RefCell<Vec<Bounds<f64>>>,
    pub(super) ime_allowed: RefCell<Vec<bool>>,
    pub(super) field_statuses: RefCell<Vec<TextStoreStatus>>,
}

impl PlatformTextInput for RecordingTextInput {
    fn set_ime_allowed(&self, allowed: bool) {
        self.ime_allowed.borrow_mut().push(allowed);
    }

    fn set_ime_cursor_area(&self, area: Bounds<f64>) {
        self.cursor_areas.borrow_mut().push(area);
    }

    fn set_field_status(&self, status: TextStoreStatus) {
        self.field_statuses.borrow_mut().push(status);
    }

    /// No input method composes in a headless window.
    fn discard_composition(&self) {}
}
