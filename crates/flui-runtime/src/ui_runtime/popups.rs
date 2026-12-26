//! What reaches the popups of this UI runtime's windows from outside them (ADR-0536 §4, §9): a
//! report of a window, and a press in another window of the application.

use flui_foundation::panic::FirstPanic;
use flui_foundation::{PopupId, PresentationId};
use flui_platform::popup::PopupDismissal;

use super::UiRuntime;

/// Popups of the windows of one UI runtime, each named by its window.
pub(crate) type OpenPopups = Vec<(PresentationId, PopupId)>;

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

    /// The popups open in the windows of this UI runtime but that of `pressed`: what a press there
    /// takes away. Each window's last opened comes first. Allocates nothing where none is open.
    pub(crate) fn popups_outside(&self, pressed: Option<PresentationId>) -> OpenPopups {
        let mut open = OpenPopups::new();
        for presentation in self.presentations.iter() {
            if Some(presentation.id()) == pressed {
                continue;
            }
            if let Some(window) = &*presentation.window_control.borrow() {
                let popups = window.open_popups().into_iter();
                open.extend(popups.map(|popup| (presentation.id(), popup)));
            }
        }
        open
    }

    /// The user pressed outside the windows of `popups`: take them away. Returns the first panic of
    /// what shows one, once each was told.
    pub(crate) fn dismiss_popups_for_a_press(&self, popups: OpenPopups) -> FirstPanic {
        let mut first = FirstPanic::new();
        for (presentation, popup) in popups {
            let window = self.presentations.get(presentation);
            let window = window.and_then(|state| state.window_control.borrow().clone());
            if let Some(window) = window {
                first.contain(|| {
                    self.enter(|_| window.dismiss_popup(popup, PopupDismissal::PressOutside));
                });
            }
        }
        first
    }

    /// Whether a press reached a window here since this was asked last: the owner of the
    /// application's UI runtimes then takes away the popups of the others.
    pub(crate) fn take_press(&self) -> bool {
        self.pressed.take()
    }

    /// Whether a development agent attached here may press on a window from inside other work.
    pub(crate) fn may_inject_input(&self) -> bool {
        self.agent_side.get().is_some()
    }
}
