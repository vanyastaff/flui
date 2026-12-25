//! A window whose frame fails before its present configures its surface before
//! it asks for another image ([`OwedConfigures`]). The order of the calls is
//! `surface_acquisition_tests`', and a window that shows frames again after
//! such ones is `tests/window_present.rs`'.
//!
//! [`OwedConfigures`]: crate::surface::present::OwedConfigures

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
use crate::testing::{AcquireScript, RefusedCalls, ScriptedAcquire};

/// A window whose surface lends an image whenever it is asked.
struct Lending {
    context: GpuContext,
    slot: SlotId,
    refused: RefusedCalls,
    frame: FrameStamp,
}

impl Lending {
    fn open() -> Self {
        let script = AcquireScript::new([], ScriptedAcquire::Success);
        let (context, slot, _window, refused) = noop_context_with_a_scripted_window(script);
        Self {
            context,
            slot,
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

    fn presents(&mut self) {
        let answered = self.frame(&square_and_glyph());
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{answered:?}"
        );
    }

    /// The configures of the surface since the last question.
    fn configures(&self) -> usize {
        configures_refused(&self.refused)
    }
}

/// Each frame that fails with an image in hand costs the frame after it one
/// configure, and a frame that presents costs the next one none.
///
/// Red-check: leave `OwedConfigures::has_an_image_out` false at the acquisition
/// and the frames after the failed ones configure nothing.
#[test]
fn a_frame_configures_its_surface_only_after_one_that_failed() {
    let mut window = Lending::open();
    window.fails();
    assert_eq!(window.configures(), 0);
    window.fails();
    assert_eq!(window.configures(), 1);
    window.presents();
    assert_eq!(window.configures(), 1);
    window.presents();
    assert_eq!(window.configures(), 0);
}

/// A resize after a frame that failed makes the new swap chain the next frame
/// is owed, so the frame configures nothing itself.
///
/// Red-check: drop `OwedConfigures::configured` from `WindowSlot::commit` and the
/// frame configures the surface a second time.
#[test]
fn a_resize_after_a_frame_that_failed_is_the_configure_it_owes() {
    let mut window = Lending::open();
    window.fails();
    window
        .context
        .resize(window.slot, DeviceSize::new(64, 48))
        .expect("the size is within the device's limit");
    assert_eq!(window.configures(), 1);
    window.presents();
    assert_eq!(window.configures(), 0);
}
