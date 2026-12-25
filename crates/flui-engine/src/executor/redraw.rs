//! The frame a slot asks its owner for when the image it shows lacks something its next draw may
//! have: glyphs that found no room on their page and have it now (ADR-0511 §2), or a display list
//! or an effect layer that waits for its turn to be tried again after a panic (ADR-0540 §2).
//!
//! The slot's next draw may have it, but a window at rest draws no more: its owner is asked for one
//! frame of the scene it shows.

use flui_layer::SceneVersionId;

use super::RedrawOwed;

/// What a slot's owner was last asked to draw a scene again for.
///
/// For glyphs a scene asks once, until a draw owes none: it left nothing out, or there is no room
/// to make for what it left out. Two windows whose text overflows the largest page together take
/// each other's tiles on every draw, and one that asked after each would draw for as long as the
/// other does. For the entries that were left out for a panic it asks after each draw that owes
/// them, since every draw of an unchanged scene tries one at least and nothing puts one back.
#[derive(Debug, Default)]
pub(super) struct AskedToRedraw {
    for_glyphs_of: Option<SceneVersionId>,
}

impl AskedToRedraw {
    /// The slot presented a draw of `scene`, which `owes` what no draw already due will bring.
    /// `asked` is the word the slot's record holds for the owner: set for a scene that asks, and
    /// taken back by a draw that owes nothing.
    pub(super) fn presented(
        &mut self,
        scene: SceneVersionId,
        owes: Option<RedrawOwed>,
        asked: &mut bool,
    ) {
        match owes {
            None => {
                self.for_glyphs_of = None;
                *asked = false;
            }
            Some(RedrawOwed::Glyphs) => {
                if self.for_glyphs_of.replace(scene) != Some(scene) {
                    *asked = true;
                }
            }
            Some(RedrawOwed::Entries) => *asked = true,
        }
    }

    /// The slot draws on a rebuilt device, whose glyph pages are empty and which is asked for
    /// every entry again: what the old one left out asks for nothing, and the scene may ask again.
    pub(super) fn device_rebuilt(&mut self, asked: &mut bool) {
        *self = Self::default();
        *asked = false;
    }
}
