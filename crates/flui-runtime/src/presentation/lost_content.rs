//! The frame a presentation owes its window when the window does not show the held scene whole:
//! the platform discarded what it showed
//! ([`FrameRequest::content_lost`](flui_platform::FrameRequest::content_lost)), or the raster side
//! left glyphs out that the next draw has (`UiRuntime::redraw_primary_scene`). The held scene is
//! drawn over the whole window though nothing in it changed.

use flui_foundation::FrameEpoch;
use flui_layer::{DamageRegion, FullReason, ResyncReason, ScenePublication};

use super::PresentationState;

/// The damage a frame that repairs lost content is drawn with: the window lost the image the
/// raster side last presented, so the publication's damage, counted from that image, does not
/// cover what the window needs.
const LOST: DamageRegion = DamageRegion::Full(FullReason::Resync(ResyncReason::RasterReset));

/// Whether a presentation's window shows the frames it was given.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum LostContent {
    /// The window shows what the last frame shown left there.
    #[default]
    Kept,
    /// The window does not show the held scene whole, and no frame was submitted since: the next
    /// frame publishes the held version when it paints nothing, and its frame gates read the debt
    /// as work.
    Owed,
    /// Frame `epoch`, submitted after the loss, draws the whole window. Every publication until
    /// a frame from it on is shown draws the whole window too, so the retry of one that was not
    /// shown repairs the window as well; the retry is the verdict's, so the gates ask for no
    /// frame.
    Carried(FrameEpoch),
}

impl PresentationState {
    /// The window does not show the held scene whole, from here on: the next frame draws all of
    /// it, and so does every frame after it until one is shown. A frame submitted before this may
    /// have been presented before it too, so its settlement ends nothing.
    pub(crate) fn lose_content(&self) {
        self.lost_content.set(LostContent::Owed);
    }

    /// Whether the window lost what it showed and no frame was submitted since: work for the
    /// frame gates, and a publication of the held version for a frame that paints nothing.
    pub(crate) fn owes_lost_content(&self) -> bool {
        self.lost_content.get() == LostContent::Owed
    }

    /// `publication`, submitted as frame `epoch`, with full damage while the window's content is
    /// lost. The sink draws the whole window from the retained scene, replaying its recorded
    /// content: no layer is painted or recorded again.
    pub(crate) fn carry_lost_content(&self, publication: &mut ScenePublication, epoch: FrameEpoch) {
        match self.lost_content.get() {
            LostContent::Kept => return,
            LostContent::Owed => self.lost_content.set(LostContent::Carried(epoch)),
            LostContent::Carried(_) => {}
        }
        publication.damage = LOST;
    }

    /// Frame `epoch` was shown, or finished with nothing to present: the debt ends when the frame
    /// was submitted after the loss, which drew the whole window.
    pub(crate) fn lost_content_shown(&self, epoch: FrameEpoch) {
        if let LostContent::Carried(carried) = self.lost_content.get()
            && epoch >= carried
        {
            self.lost_content.set(LostContent::Kept);
        }
    }
}
