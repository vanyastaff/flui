//! The popups a simulated window system has on its screen.

use flui_foundation::PopupId;

use super::{PopupCommand, PopupEvent, PopupShow};

/// The popups of one window as a window system without a screen keeps them:
/// what each request does to them, the same in every such host. They
/// [`leave`](Self::leave) the screen with their window.
#[derive(Debug, Clone, Default)]
pub struct ShownPopups {
    /// In the order they opened.
    popups: Vec<PopupShow>,
    /// Those the window took away and has not reported.
    left: Vec<PopupId>,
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

    /// The window left the screen, or shows popups no more: it takes them
    /// away, and owes a report of each ([`take_left`](Self::take_left)).
    pub fn leave(&mut self) {
        let left = self.popups.drain(..).map(|shown| shown.id);
        self.left.extend(left);
    }

    /// The popups the window took away as it left and has not reported yet:
    /// the host reports each
    /// [`Dismissed(WindowChanged)`](super::PopupDismissal::WindowChanged), after
    /// the state that says why.
    #[must_use]
    pub fn take_left(&mut self) -> Vec<PopupId> {
        std::mem::take(&mut self.left)
    }

    /// The window closed: its popups go, and nobody is told.
    pub fn clear(&mut self) {
        self.popups.clear();
        self.left.clear();
    }

    /// The popups on the screen, in the order they opened, each as it was last
    /// shown.
    #[must_use]
    pub fn as_slice(&self) -> &[PopupShow] {
        &self.popups
    }
}
