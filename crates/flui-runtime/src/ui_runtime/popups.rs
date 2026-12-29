//! What reaches this UI runtime's windows from outside them: a report of a popup, a press in another
//! window of the application (ADR-0536 §4, §9), a report of a native view (ADR-0577 §5) and the
//! system's menu bar (ADR-0557 §8, §9).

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
        if let Some(window) = self.window_of(presentation) {
            self.enter(|_| window.popup(id, event));
        }
    }

    /// The window of `presentation` reported `event` of its native view `id`: tell what shows the
    /// view ([`WindowHandle::open_native_view`]), inside this UI runtime's owner scope. A
    /// presentation that closed or has no window hears nothing.
    ///
    /// [`WindowHandle::open_native_view`]: flui_view::WindowHandle::open_native_view
    pub fn handle_native_view(
        &self,
        presentation: PresentationId,
        id: flui_foundation::NativeViewId,
        event: flui_platform::native_view::NativeViewEvent,
    ) {
        if let Some(window) = self.window_of(presentation) {
            self.enter(|_| window.native_view(id, event));
        }
    }

    /// The user did `event` in the system's menu bar with the menus of
    /// `presentation`'s window: tell what gave them
    /// ([`WindowHandle::claim_menu_bar`]), inside this UI runtime's owner scope.
    ///
    /// [`WindowHandle::claim_menu_bar`]: flui_view::WindowHandle::claim_menu_bar
    pub fn handle_menu_bar(
        &self,
        presentation: PresentationId,
        event: flui_platform::menu::MenuBarEvent,
    ) {
        if let Some(window) = self.window_of(presentation) {
            self.enter(|_| window.menu_bar(event));
        }
    }

    /// Whether entry `id` of those menus can be chosen now, as what gave them
    /// answers. No where the presentation closed or its window has none.
    #[must_use]
    pub fn is_menu_entry_enabled(
        &self,
        presentation: PresentationId,
        id: flui_platform::menu::MenuEntryId,
    ) -> bool {
        self.window_of(presentation)
            .is_some_and(|window| self.enter(|_| window.is_menu_entry_enabled(id)))
    }

    fn window_of(
        &self,
        presentation: PresentationId,
    ) -> Option<std::rc::Rc<flui_view::__runtime::WindowSource>> {
        let state = self.presentations.get(presentation)?;
        state.window_control.borrow().clone()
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
