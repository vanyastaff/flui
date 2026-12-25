//! The frame a slot asks its owner for when the image it shows lacks glyphs (ADR-0511 §2).
//!
//! A glyph that finds no room on its page is left out of the frame, and the end of that frame
//! makes room for it. The slot's next draw has it, but a window at rest draws no more: its owner
//! is asked for one frame of the scene it shows.

use flui_layer::SceneVersionId;

/// The scene a slot's owner was last asked to draw again, for the glyphs its draws left out.
///
/// A scene asks once, until a draw owes none: it left nothing out, or there is no room to make for
/// what it left out. Two windows whose text overflows the largest page together take each other's
/// tiles on every draw, and one that asked after each would draw for as long as the other does.
#[derive(Debug, Default)]
pub(super) struct LeftOutGlyphs {
    asked_for: Option<SceneVersionId>,
}

impl LeftOutGlyphs {
    /// The slot presented a draw of `scene`; `owes` says whether it left out glyphs that no draw
    /// already due will bring. `asked` is the word the slot's record holds for the owner: set for
    /// a scene that asks, and taken back by a draw that owes nothing.
    pub(super) fn presented(&mut self, scene: SceneVersionId, owes: bool, asked: &mut bool) {
        if !owes {
            self.asked_for = None;
            *asked = false;
        } else if self.asked_for.replace(scene) != Some(scene) {
            *asked = true;
        }
    }

    /// The slot draws on a rebuilt device, whose glyph pages are empty: what the old one left out
    /// asks for nothing, and the scene may ask again.
    pub(super) fn device_rebuilt(&mut self, asked: &mut bool) {
        *self = Self::default();
        *asked = false;
    }
}
