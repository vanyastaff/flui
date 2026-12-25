//! The popups a simulated window system has on its screen.

use flui_foundation::PopupId;

use super::{PopupCommand, PopupEvent, PopupShow};

/// The popups of one window as a window system without a screen keeps them:
/// what each request does to them, the same in every such host. They leave
/// ([`clear`](Self::clear)) as their window leaves the screen.
#[derive(Debug, Clone, Default)]
pub struct ShownPopups {
    /// In the order they opened.
    popups: Vec<PopupShow>,
}

impl ShownPopups {
    /// Shows, moves or takes away a popup. A request no newer than the one its
    /// popup shows is ignored, and so is every new one while the window is not
    /// `on_screen`.
    pub fn take(&mut self, command: PopupCommand, on_screen: bool) {
        match command {
            PopupCommand::Show(_) if !on_screen => {}
            PopupCommand::Show(show) => {
                match self.popups.iter_mut().find(|shown| shown.id == show.id) {
                    Some(shown) if show.generation > shown.generation => *shown = *show,
                    Some(_) => {}
                    None => self.popups.push(*show),
                }
            }
            PopupCommand::Close(id) => self.popups.retain(|shown| shown.id != id),
        }
    }

    /// Whether the window has `event` of popup `id` to report: a popup it does
    /// not show has none, and one dismissed is on the screen no more.
    pub fn report(&mut self, id: PopupId, event: &PopupEvent) -> bool {
        let Some(at) = self.popups.iter().position(|shown| shown.id == id) else {
            return false;
        };
        if matches!(event, PopupEvent::Dismissed(_)) {
            self.popups.remove(at);
        }
        true
    }

    /// The window left the screen, or shows popups no more.
    pub fn clear(&mut self) {
        self.popups.clear();
    }

    /// The popups on the screen, in the order they opened, each as it was last
    /// shown.
    #[must_use]
    pub fn as_slice(&self) -> &[PopupShow] {
        &self.popups
    }
}
