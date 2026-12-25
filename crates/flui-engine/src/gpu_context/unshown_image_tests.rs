//! The image a window's surface lent is the window's until a present: a frame
//! that fails leaves it to the frame after it, and a new swap chain lets go of
//! it. A present itself shows it: `tests/window_present.rs`.

use flui_foundation::FrameStamp;
use flui_foundation::geometry::{DeviceSize, Rect};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
use flui_painting::{Canvas, paint::Paint, styling::Color};

use super::GpuContext;
use super::tests::{
    configures_refused, drawn_frame, frame_after, noop_context_with_a_scripted_window,
    square_and_glyph, window_frame,
};
use crate::error::Error;
use crate::executor::{PresentOutcome, RasterBackend, SlotId};
use crate::testing::{AcquireScript, FakeWindow, RefusedCalls, ScriptedAcquire};

/// A window whose surface lends the images of a script and no more: an
/// acquisition past them times out.
struct Lent {
    context: GpuContext,
    slot: SlotId,
    shown: std::sync::Arc<FakeWindow>,
    refused: RefusedCalls,
    frame: FrameStamp,
}

impl Lent {
    fn images(images: impl IntoIterator<Item = ScriptedAcquire>) -> Self {
        let script = AcquireScript::new(images, ScriptedAcquire::Timeout);
        let (context, slot, shown, refused) = noop_context_with_a_scripted_window(script);
        Self {
            context,
            slot,
            shown,
            refused,
            frame: drawn_frame(),
        }
    }

    fn frame(&mut self, scene: &Scene) -> crate::error::Result<PresentOutcome> {
        self.frame = frame_after(self.frame);
        let whole = DamageRegion::Full(FullReason::FirstFrame);
        window_frame(&mut self.context, self.slot, self.frame, scene, whole).0
    }

    /// A frame the engine refuses once it has its image: its layers nest too deep.
    fn fails(&mut self) {
        let mut builder = SceneBuilder::new();
        for _ in 0..70 {
            builder.push_opacity(0.5);
        }
        let mut canvas = Canvas::new();
        let square = Rect::from_ltrb(0.0, 0.0, 8.0, 8.0);
        canvas.draw_rect(square, &Paint::fill(Color::rgb(255, 0, 0)));
        builder.add_picture(canvas.finish());
        for _ in 0..70 {
            builder.pop();
        }
        let answered = self.frame(&builder.build());
        assert!(
            matches!(
                answered,
                Err(Error::PreparedResourceLimit {
                    resource: "effect nesting",
                    ..
                })
            ),
            "{answered:?}"
        );
    }

    /// A frame that is shown, in `presents` presents.
    fn presents(&mut self, presents: usize) {
        let before = self.shown.announced_presents().len();
        let answered = self.frame(&square_and_glyph());
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{answered:?}"
        );
        assert_eq!(
            self.shown.announced_presents()[before..],
            vec![Some(self.frame); presents]
        );
    }

    /// The script is used up: the surface was asked for each of its images.
    fn has_no_more(&mut self) {
        let answered = self.frame(&square_and_glyph());
        assert!(matches!(answered, Err(Error::Timeout)), "{answered:?}");
    }
}

/// Frames that fail take one image of the surface between them, which the frame
/// after them presents, and which is what the surface said of it: a suboptimal
/// one is followed by the configure its episode is owed, once.
///
/// Red-check: forget `HeldSurface::unshown` at the start of `acquire` and the
/// failed frames use up the images: the frame that is to present times out.
#[test]
fn a_frame_presents_the_image_the_failed_ones_before_it_left() {
    use ScriptedAcquire::{Suboptimal, Success};

    let mut window = Lent::images([Success, Success]);
    window.fails();
    window.fails();
    window.presents(1);
    assert_eq!(configures_refused(&window.refused), 0);
    window.fails();
    window.presents(1);
    window.has_no_more();

    let mut window = Lent::images([Suboptimal, Success]);
    window.fails();
    window.fails();
    assert_eq!(
        configures_refused(&window.refused),
        0,
        "a configure would take the image the next frame is given"
    );
    window.presents(2);
    assert_eq!(configures_refused(&window.refused), 1);
    window.has_no_more();
}

/// A resize makes a new swap chain, so the frame after it asks for an image of
/// that one, of its size, whatever image a failed frame left of the chain before.
///
/// Red-check: keep `HeldSurface::unshown` in `configure` and the frame draws into
/// an image of the old size.
#[test]
fn a_resized_window_asks_for_an_image_of_its_new_size() {
    let mut window = Lent::images([ScriptedAcquire::Success; 2]);
    window.fails();
    window
        .context
        .resize(window.slot, DeviceSize::new(64, 48))
        .expect("the size is within the device's limit");
    window.presents(1);
    let (slot, _) = window
        .context
        .window_slot(window.slot)
        .expect("a window slot");
    let presented = slot.last_presented().expect("a presented frame");
    assert_eq!((presented.width(), presented.height()), (64, 48));
    window.has_no_more();
}
