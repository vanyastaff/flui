//! What reaches the popups of this UI runtime's windows from outside them (ADR-0536 §4, §9): a
//! report of a window, and a press in another window of the application.

use flui_foundation::PresentationId;
use flui_foundation::panic::FirstPanic;
use flui_platform::popup::PopupDismissal;

use super::UiRuntime;

impl UiRuntime {
    /// The window of `presentation` reported `event` of its popup `id`: tell
    /// what shows the popup ([`WindowHandle::open_popup`]), inside this UI
    /// runtime's owner scope, and what it changes is built on the next frame.
    /// A presentation that closed or has no window hears nothing.
    ///
    /// [`WindowHandle::open_popup`]: flui_view::WindowHandle::open_popup
    pub fn handle_popup(
        &self,
        presentation: PresentationId,
        id: flui_foundation::PopupId,
        event: flui_platform::popup::PopupEvent,
    ) {
        let Some(state) = self.presentations.get(presentation) else {
            return;
        };
        let window = state.window_control.borrow().clone();
        if let Some(window) = window {
            self.enter(|_| window.popup(id, event));
        }
    }

    /// Whether a window of this UI runtime has a popup open.
    pub(crate) fn has_popups(&self) -> bool {
        self.presentations.iter().any(|presentation| {
            let window = presentation.window_control.borrow();
            window.as_ref().is_some_and(|window| window.has_popups())
        })
    }

    /// The user pressed in the window of `pressed`, or, where `None`, in a window another UI runtime
    /// holds: take away the popups of every other window here. Returns the first panic of what shows
    /// one, once each was told.
    pub(crate) fn dismiss_popups_for_a_press(&self, pressed: Option<PresentationId>) -> FirstPanic {
        let mut first = FirstPanic::new();
        if !self.has_popups() {
            return first;
        }
        let windows: Vec<_> = self
            .presentations
            .iter()
            .filter(|presentation| Some(presentation.id()) != pressed)
            .filter_map(|presentation| presentation.window_control.borrow().clone())
            .collect();
        for window in windows {
            first.contain(|| {
                self.enter(|_| window.dismiss_popups(PopupDismissal::PressOutside));
            });
        }
        first
    }

    /// Whether a press reached a window here since this was asked last: the owner of the
    /// application's UI runtimes then takes away the popups of the others.
    pub(crate) fn take_press(&self) -> bool {
        self.pressed.take()
    }
}
