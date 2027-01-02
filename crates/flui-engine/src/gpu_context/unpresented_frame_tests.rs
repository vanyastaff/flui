//! On Vulkan, a window whose frame fails before its present configures its surface before
//! it asks for another image ([`OwedConfigures`]). The order of the calls is
//! `surface_acquisition_tests`', and a window that shows frames again after
//! such ones is `tests/window_present.rs`'.
//!
//! [`OwedConfigures`]: crate::surface::present::OwedConfigures

use std::sync::Arc;
use std::sync::atomic::Ordering;

use flui_foundation::FrameStamp;
use flui_foundation::geometry::{DeviceSize, Rect};
use flui_foundation::panic::{FirstPanic, discard_payload};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
use flui_painting::{Canvas, paint::Paint, styling::Color};

use super::GpuContext;
use super::poisoned_tests::{AT_FAULT, MISSING, panicking_at, textured};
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
        Self::over(AcquireScript::new([], ScriptedAcquire::Success))
    }

    fn over(script: AcquireScript) -> Self {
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
/// Red-check: leave `OwedConfigures::has_an_image_out` false at the acquisition and the
/// frames after the failed ones configure nothing.
///
/// ```diff
/// src/surface/present.rs
/// -        owed.has_an_image_out = owed.loses_dropped_images && answer.lends_an_image();
/// +        owed.has_an_image_out = false;
/// ```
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
/// Red-check: drop `OwedConfigures::configured` from `WindowSlot::commit` and the frame
/// configures the surface a second time.
///
/// ```diff
/// src/surface/slot.rs
/// -            surface_settings.owed_configures.configured();
/// ```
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

/// The image of a frame that unwinds is dropped once the unwind is caught, since wgpu gives
/// none back to a Direct3D 12 swap chain that a panicking thread drops.
///
/// Red-check: hold the image in `WindowSlot::draw_and_present` and not in
/// `WindowSlot::present`, and the unwinding thread drops it.
///
/// ```diff
/// src/surface/slot/draw.rs
/// -        let Some(after_present) = self.acquire(&mut underway.image, draw)? else {
/// +        let mut image = None;
/// +        let Some(after_present) = self.acquire(&mut image, draw)? else {
///              return Ok(PresentOutcome::NotShown);
///          };
/// -        self.draw_lent(&mut underway.image, draw, clear, frame)?;
/// +        self.draw_lent(&mut image, draw, clear, frame)?;
/// ```
#[test]
fn a_frame_that_unwinds_gives_its_image_back_outside_the_unwind() {
    let script = AcquireScript::new([], ScriptedAcquire::Success);
    let dropped_by_an_unwind = script.dropped_by_an_unwind();
    let mut window = Lending::over(script);
    window.context.panic_in_next_frame();
    let mut caught = FirstPanic::new();
    let answered = caught.contain(|| window.frame(&square_and_glyph()).is_ok());
    assert_eq!(answered, None, "the frame unwinds");
    discard_payload(caught.into_payload().expect("the frame's panic"));
    assert_eq!(dropped_by_an_unwind.load(Ordering::Relaxed), 0);

    window.presents();
    assert_eq!(
        window.configures(),
        1,
        "the image was lent before the panic"
    );
}

/// A frame that is drawn again at once without a list whose recording panicked (ADR-0540 §3)
/// configures its surface for the image its first draw was lent, and is presented. The next
/// frame leaves the list out from the start and configures nothing.
///
/// Red-check: count no image as out at the acquisition and the first frame configures
/// nothing.
///
/// ```diff
/// src/surface/present.rs
/// -        owed.has_an_image_out = owed.loses_dropped_images && answer.lends_an_image();
/// +        owed.has_an_image_out = false;
/// ```
///
/// Red-check: resume the first draw's panic from `GpuContext::draw_slot` and no frame is
/// presented.
///
/// ```diff
/// src/gpu_context/draw.rs
///                  && self.leave_out_poisoned(slot, scene.version(), &mut caught)
///              {
/// -                return Ok(None);
/// ```
#[test]
fn a_frame_drawn_again_without_a_list_configures_its_surface_once() {
    let mut window = Lending::open();
    let mut builder = SceneBuilder::new();
    builder.add_picture(textured(1, &[MISSING]));
    let scene = builder.build();
    let panics = Arc::default();
    for configures in [1, 0] {
        let answered = panicking_at(AT_FAULT, &panics, || window.frame(&scene));
        assert!(
            matches!(answered, Ok(PresentOutcome::Presented)),
            "{answered:?}"
        );
        assert_eq!(window.configures(), configures);
    }
    assert_eq!(panics.load(Ordering::Relaxed), 1);
    let told = window.context.take_left_out_panic(window.slot);
    drop(told.expect("the panic is told of"));
}

/// A frame that is drawn again shows that its thread is alive after each draw, whose pipelines are
/// built by then and show nothing: many draws take longer than an owner waits (ADR-0305 §9).
///
/// Red-check: leave the beat out of `GpuContext::draw_slot`.
///
/// ```diff
/// src/gpu_context/draw.rs
/// -            crate::pulse::beat();
/// ```
#[test]
fn each_draw_of_a_frame_that_is_drawn_again_is_a_beat() {
    let own = Arc::new(crate::pulse::Pulse::default());
    own.bind_to_this_thread();
    let mut window = Lending::open();
    let broken = |owner| {
        let mut builder = SceneBuilder::new();
        builder.add_picture(textured(owner, &[MISSING]));
        builder.build()
    };
    let panics = Arc::default();
    let mut shows_life = |scene: &Scene| {
        let asked = web_time::Instant::now();
        assert!(panicking_at(AT_FAULT, &panics, || window.frame(scene)).is_ok());
        own.beat_since(asked)
    };
    let held = broken(1);
    let _pipelines_built = shows_life(&held);
    assert!(!shows_life(&held), "a frame of one draw");
    assert!(shows_life(&broken(2)), "a frame drawn again");
    assert_eq!(panics.load(Ordering::Relaxed), 2);
    let told = window.context.take_left_out_panic(window.slot);
    drop(told.expect("the panic is told of"));
}
