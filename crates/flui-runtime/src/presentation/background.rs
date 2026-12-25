//! What a presentation's frames clear to (ADR-0469 §1): the background its window asks for,
//! carried by the scene version each frame publishes, and the frame a window whose background
//! changed is owed.

use flui_layer::SceneBackground;

use super::PresentationState;

impl PresentationState {
    /// The background the window asks its frames for: transparent over the window's colour while
    /// the window system draws a backdrop, else the colour; white for a presentation no window
    /// was installed for.
    pub(crate) fn scene_background(&self) -> SceneBackground {
        // The source may ask the host's control, so no borrow is held while it answers.
        let window = self.window_control.borrow().clone();
        window.map_or_else(SceneBackground::default, |window| window.scene_background())
    }

    /// Whether the held scene clears to another background than the window asks for: work for
    /// the frame gates, which a frame that paints nothing publishes as a version of its own with
    /// full damage. `false` while a frame holds the scene: that frame sets it.
    pub(crate) fn owes_background(&self) -> bool {
        self.scene.owes_background(self.scene_background())
    }
}
