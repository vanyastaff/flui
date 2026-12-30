//! The colour a window shows where its frames do not reach, kept the one they clear to.

use std::rc::{Rc, Weak};

use flui_foundation::PresentationId;
use flui_native::HostWindow;
use flui_painting::styling::OpaqueColor;

use crate::app::ui_runtime::UiRuntime;

/// A window and the colour it was last told
/// ([`HostWindow::set_uncovered_color`]).
pub(super) struct UncoveredColor {
    window: Weak<dyn HostWindow>,
    told: Option<OpaqueColor>,
}

impl UncoveredColor {
    /// Of `window`, which shows its host's own colour until it is told one.
    pub(super) fn of(window: &Rc<dyn HostWindow>) -> Self {
        Self {
            window: Rc::downgrade(window),
            told: None,
        }
    }

    /// Tells the window what a frame of `presentation` clears to now, once for each colour.
    pub(super) fn follow(&mut self, ui_runtime: &UiRuntime, presentation: PresentationId) {
        let Some(background) = ui_runtime.scene_background(presentation) else {
            return;
        };
        let color = background.opaque_color();
        if self.told.replace(color) != Some(color)
            && let Some(window) = self.window.upgrade()
        {
            window.set_uncovered_color(color);
        }
    }
}
