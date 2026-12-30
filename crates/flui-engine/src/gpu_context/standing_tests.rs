//! A standing slot (ADR-0554 §5): its image is drawn by its damage alone, is
//! lent through faults and resizes, and is what the application samples.

use flui_foundation::{
    DebugOverlays, FrameStamp, GpuFault,
    geometry::{DeviceSize, Rect},
};
use flui_layer::{DamageRegion, FullReason, Region, Scene, SceneBuilder, TrackTime};
use flui_painting::{Canvas, paint::Paint, styling::Color};

use super::{
    GpuContext,
    refusal_tests::fault_of,
    tests::{context_or_skip, drawn_frame, frame_after, noop_context},
};
use crate::{
    device::domain::{MAX_PREPARED_OBJECTS, PreparedCost},
    error::{Error, Result},
    executor::{
        PresentOutcome, RasterBackend, SlotConfig, SlotId, SlotMint, SlotTarget, SlotVisibility,
    },
    frame::protocol::RasterCounters,
};

const SIDE: u32 = 16;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
fn size_of(side: u32) -> DeviceSize {
    let side = i32::try_from(side).expect("a small side");
    DeviceSize::new(side, side)
}

const WHOLE: DamageRegion = DamageRegion::Full(FullReason::FirstFrame);

/// Boxes over a background no one drew, each `color` over the columns `from..to`.
fn columns(boxes: &[(f64, f64, Color)]) -> Scene {
    let mut canvas = Canvas::new();
    for &(from, to, color) in boxes {
        canvas.draw_rect(
            Rect::from_ltrb(from, 0.0, to, f64::from(SIDE)),
            &Paint::fill(color).with_anti_alias(false),
        );
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// A context with one standing slot, and the frames drawn into it.
struct Standing {
    context: GpuContext,
    slot: SlotId,
    frame: FrameStamp,
}

impl Standing {
    fn on(mut context: GpuContext) -> Self {
        let slot = SlotMint::default().mint().expect("a slot");
        context
            .attach(
                slot,
                SlotTarget::Standing {
                    size: size_of(SIDE),
                    format: FORMAT,
                },
                SlotConfig::default(),
            )
            .expect("the slot attaches");
        Self {
            context,
            slot,
            frame: drawn_frame(),
        }
    }

    /// On a device that checks calls and draws nothing.
    fn checked() -> Self {
        Self::on(noop_context().0)
    }

    fn draw(
        &mut self,
        scene: &Scene,
        damage: DamageRegion,
    ) -> (Result<PresentOutcome>, Option<RasterCounters>) {
        self.frame = frame_after(self.frame);
        let drawn = self
            .context
            .render(self.slot, self.frame, scene, damage, TrackTime::REST);
        (drawn, self.context.take_last_counters(self.slot))
    }

    /// A frame that ends in a panic before its submission.
    fn unwinds(&mut self, scene: &Scene) {
        self.context.panic_in_next_frame();
        let unwound =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.draw(scene, WHOLE).0));
        assert!(!matches!(unwound, Ok(Ok(PresentOutcome::Presented))));
    }

    fn resize(&mut self, side: u32) {
        RasterBackend::resize(&mut self.context, self.slot, size_of(side))
            .expect("a size the device takes");
    }

    fn image(&self) -> Option<wgpu::TextureView> {
        self.context.standing_image(self.slot).cloned()
    }

    fn side(&self) -> Option<u32> {
        self.image().map(|image| image.texture().width())
    }

    /// The pixel of the image at `x` in its middle row.
    fn pixel(&self, x: u32) -> [u8; 4] {
        let image = self.image().expect("an image");
        let (width, height) = (image.texture().width(), image.texture().height());
        let read = crate::device::readback::readback_texels(
            self.context.domain(),
            image.texture(),
            width,
            height,
            4,
        )
        .expect("the image is read");
        let at = ((height / 2 * width + x) * 4) as usize;
        [read[at], read[at + 1], read[at + 2], read[at + 3]]
    }
}

/// A frame draws what its damage names and keeps the rest of the image, with
/// no copy; one of nothing new draws nothing. What no one drew is clear, and
/// a colour let through is premultiplied.
///
/// Red-check: plan a standing slot's frames `FramePlan::Direct`.
///
/// ```diff
/// src/gpu_context/standing.rs
/// -        let plan = self.frame.plan(true);
/// +        let plan = FramePlan::Direct;
/// ```
///
/// Red-check: clear the image whole for a partial frame.
///
/// ```diff
/// src/gpu_context/offscreen.rs
/// -                Some(_) => wgpu::LoadOp::Load,
/// +                Some(_) => wgpu::LoadOp::Clear(self.clear.wgpu()),
/// ```
#[test]
fn a_standing_image_is_drawn_by_its_damage_alone() {
    let Some(context) = context_or_skip() else {
        return;
    };
    let mut standing = Standing::on(context);
    assert!(standing.image().is_none(), "nothing is drawn yet");
    let before = columns(&[(0.0, 4.0, Color::RED), (4.0, 8.0, Color::RED)]);
    let (drawn, _) = standing.draw(&before, WHOLE);
    assert_eq!(drawn.expect("the first frame"), PresentOutcome::Presented);
    let image = standing.image().expect("an image");
    assert_eq!(standing.pixel(1), [255, 0, 0, 255]);
    assert_eq!(standing.pixel(12), [0, 0, 0, 0]);

    // Both columns changed; the damage names the second.
    let half = Color::rgba(0, 0, 255, 128);
    let after = columns(&[(0.0, 4.0, Color::GREEN), (4.0, 8.0, half)]);
    let second = flui_layer::DamageRect::try_enclosing(
        Rect::from_ltrb(4.0, 0.0, 8.0, f64::from(SIDE)),
        (SIDE, SIDE),
    )
    .expect("finite")
    .expect("on the image");
    let (drawn, counters) = standing.draw(&after, DamageRegion::Region(Region::new(second)));
    assert_eq!(drawn.expect("a partial frame"), PresentOutcome::Presented);
    let counters = counters.expect("the frame's counters");
    assert_eq!(counters.region_passes, 1);
    assert_eq!(counters.gpu.texture_copies, 0);
    assert_eq!(counters.gpu.texture_creations, 0);
    assert_eq!(standing.image(), Some(image.clone()));
    assert_eq!(standing.pixel(1), [255, 0, 0, 255], "outside the damage");
    assert_eq!(standing.pixel(5), [0, 0, 128, 128]);

    let submitted = standing.context.domain().last_submission();
    let (drawn, _) = standing.draw(&after, DamageRegion::Unchanged);
    assert_eq!(drawn.expect("nothing to do"), PresentOutcome::NoDamage);
    assert_eq!(standing.context.domain().last_submission(), submitted);
    assert_eq!(standing.image(), Some(image));
}

/// A frame the device refused leaves the image lent, and the next frame
/// draws it whole whatever it names; the first frame of all has none to lend.
///
/// Red-check: release the image in `RetainedTarget::fault`.
///
/// ```diff
/// src/frame/retained_target.rs
///      pub(crate) fn fault(&mut self) {
/// -        if !self.is_shown_itself {
/// +        if true {
/// ```
///
/// Red-check: keep an image no frame committed into.
///
/// ```diff
/// src/frame/retained_target.rs
/// -        if self.slot.as_ref().is_some_and(|slot| !slot.has_frame) {
/// +        if false {
/// ```
#[test]
fn a_fault_is_drawn_over_whole_and_the_image_stays_lent() {
    let mut standing = Standing::checked();
    let scene = columns(&[(0.0, 4.0, Color::RED)]);
    standing.context.fault_next_frame(GpuFault::Validation);
    let (drawn, _) = standing.draw(&scene, WHOLE);
    assert_eq!(fault_of(&drawn), Some(GpuFault::Validation));
    assert!(standing.image().is_none(), "no frame drew into it");

    let (drawn, counters) = standing.draw(&scene, WHOLE);
    drawn.expect("a frame");
    let creations = counters
        .expect("the frame's counters")
        .gpu
        .texture_creations;
    assert_eq!(creations, 1, "the refused image went");
    let image = standing.image();
    assert!(image.is_some());
    for fault in [GpuFault::Validation, GpuFault::OutOfMemory] {
        standing.context.fault_next_frame(fault);
        let (drawn, _) = standing.draw(&scene, WHOLE);
        assert_eq!(fault_of(&drawn), Some(fault));
        assert_eq!(standing.image(), image, "{fault:?}");

        let (drawn, counters) = standing.draw(&scene, DamageRegion::Unchanged);
        assert_eq!(drawn.expect("the next frame"), PresentOutcome::Presented);
        let counters = counters.expect("the frame's counters");
        assert_eq!(counters.region_passes, 0, "drawn whole after {fault:?}");
        assert_eq!(standing.image(), image);
    }
}

/// The image of the size before stands until a frame of the new one commits,
/// through a fault of it, and is the slot's again when it is resized back.
///
/// Red-check: retire the image in `RetainedTarget::prepare` for one of another size.
///
/// ```diff
/// src/frame/retained_target.rs
/// -            if self.is_shown_itself && obsolete.has_frame {
/// +            if false {
/// ```
#[test]
fn a_resize_that_faults_keeps_the_old_image() {
    let mut standing = Standing::checked();
    let scene = columns(&[(0.0, 4.0, Color::RED)]);
    standing.draw(&scene, WHOLE).0.expect("a frame");
    let first = standing.image();

    standing.resize(SIDE * 2);
    assert_eq!(standing.image(), first, "until the next frame");
    standing.context.fault_next_frame(GpuFault::OutOfMemory);
    let (drawn, _) = standing.draw(&scene, WHOLE);
    assert_eq!(fault_of(&drawn), Some(GpuFault::OutOfMemory));
    assert_eq!(standing.image(), first);

    // A frame that never reaches its submission, and then the size of before.
    standing.unwinds(&scene);
    assert_eq!(standing.image(), first);
    standing.resize(SIDE);
    let (drawn, counters) = standing.draw(&scene, DamageRegion::Unchanged);
    assert_eq!(drawn.expect("drawn whole"), PresentOutcome::Presented);
    assert_eq!(standing.image(), first);
    let created = counters.expect("counters").gpu.texture_creations;

    standing.resize(SIDE * 2);
    let (drawn, counters) = standing.draw(&scene, DamageRegion::Unchanged);
    assert_eq!(drawn.expect("drawn whole"), PresentOutcome::Presented);
    assert_eq!(standing.side(), Some(SIDE * 2));
    assert_eq!(
        counters.expect("counters").gpu.texture_creations,
        created + 1,
        "one image of the new size"
    );
}

/// A frame of another size the budget refuses its image has the target drawn into the one it had,
/// once it is resized back.
///
/// Red-check: take the image that stands in `RetainedTarget::prepare` only as another one
/// goes.
///
/// ```diff
/// src/frame/retained_target.rs
///              domain.poll();
/// +            self.slot = self.standing.take_if(|standing| fits(standing));
///          }
/// @@
/// -        if self.slot.is_none() {
/// -            // Of a target resized there and back, a frame between refused its image included.
/// -            self.slot = self.standing.take_if(|standing| fits(standing));
/// -        }
/// ```
#[test]
fn a_resize_refused_its_image_takes_the_old_one_back() {
    let mut standing = Standing::checked();
    let scene = columns(&[(0.0, 4.0, Color::RED)]);
    standing.draw(&scene, WHOLE).0.expect("a frame");
    let first = standing.image();

    standing.resize(SIDE * 2);
    let domain = std::sync::Arc::clone(standing.context.domain());
    domain.poll();
    // Everything the budget has left, an object at a time once a larger piece is refused.
    let mut held = Vec::new();
    let mut piece = MAX_PREPARED_OBJECTS;
    while piece > 0 {
        match domain.reserve(PreparedCost::objects(piece)) {
            Ok(permit) => held.push(permit),
            Err(_) => piece /= 2,
        }
    }
    let (drawn, _) = standing.draw(&scene, WHOLE);
    assert!(drawn.is_err(), "{drawn:?}");
    assert_eq!(standing.image(), first);
    drop(held);

    standing.resize(SIDE);
    let (drawn, _) = standing.draw(&scene, DamageRegion::Unchanged);
    assert_eq!(drawn.expect("drawn whole"), PresentOutcome::Presented);
    assert_eq!(standing.image(), first);
}

/// A fault told after its frame settled may name the image itself: the next
/// frame is drawn into another, and the one lent stands until then.
///
/// Red-check: draw into the same image in `RetainedTarget::prepare` after a late fault.
///
/// ```diff
/// src/frame/retained_target.rs
/// -            !slot.is_suspect
/// -                && slot.size == size
/// +            slot.size == size
/// ```
#[test]
fn a_fault_told_late_has_the_next_frame_drawn_into_another_image() {
    let mut standing = Standing::checked();
    let scene = columns(&[(0.0, 4.0, Color::RED)]);
    standing.draw(&scene, WHOLE).0.expect("a frame");
    let first = standing.image();
    assert!(first.is_some());

    let slot = standing.slot;
    (standing.context).apply_slot_late_fault(slot, GpuFault::OutOfMemory);
    assert_eq!(standing.image(), first);
    let (drawn, _) = standing.draw(&scene, DamageRegion::Unchanged);
    assert_eq!(drawn.expect("drawn whole"), PresentOutcome::Presented);
    assert!(standing.image().is_some());
    assert_ne!(standing.image(), first);

    // Told while a frame of another size is under way, it may name either image.
    let second = standing.image();
    standing.resize(SIDE * 2);
    standing.unwinds(&scene);
    assert_eq!(standing.image(), second);
    (standing.context).apply_slot_late_fault(slot, GpuFault::OutOfMemory);
    standing.resize(SIDE);
    standing.draw(&scene, WHOLE).0.expect("drawn whole");
    assert_ne!(standing.image(), second);
}

/// What the ledger counts for a standing slot is its image, both of them
/// while two stand, and nothing once it is detached.
///
/// Red-check: leave the charge of the image that stands in `RetainedTarget::release`.
///
/// ```diff
/// src/frame/retained_target.rs
/// -        for slot in [self.slot.take(), self.standing.take()] {
/// +        for slot in [self.slot.take()] {
/// ```
#[test]
fn a_standing_image_is_counted_until_it_goes() {
    let bytes = |side: u32| u64::from(side) * u64::from(side) * 4;
    let retained = |standing: &mut Standing| {
        standing.context.domain().poll();
        standing.context.memory().retained
    };
    let mut standing = Standing::checked();
    let scene = columns(&[(0.0, 4.0, Color::RED)]);
    standing.draw(&scene, WHOLE).0.expect("a frame");
    assert_eq!(retained(&mut standing), bytes(SIDE));

    standing.resize(SIDE * 2);
    let slot = standing.slot;
    standing.draw(&scene, WHOLE).0.expect("a frame");
    standing.draw(&scene, WHOLE).0.expect("the next sweeps");
    assert_eq!(retained(&mut standing), bytes(SIDE * 2));

    standing.resize(SIDE * 3);
    standing.unwinds(&scene);
    assert_eq!(retained(&mut standing), bytes(SIDE * 2) + bytes(SIDE * 3));

    assert!(standing.context.detach(slot));
    assert_eq!(retained(&mut standing), 0);
}

/// A standing image has no swap chain, overlay or read back to ask of.
#[test]
fn a_standing_image_is_drawn_by_its_frames_alone() {
    let mut standing = Standing::checked();
    let scene = columns(&[]);
    let slot = standing.slot;
    let refused = [
        standing
            .context
            .render_slot(slot, &scene, flui_layer::TrackTime::REST),
        standing.context.read_slot(slot).map(drop),
        (standing.context).set_debug_overlays(slot, DebugOverlays::LAYER_BOUNDS),
        standing.context.attach(
            SlotId::new_gen(
                slot.index() + 3,
                flui_foundation::generation::Generation::FIRST,
            ),
            SlotTarget::Standing {
                size: DeviceSize::new(4, 4),
                format: FORMAT,
            },
            SlotConfig::default().debug_overlays(DebugOverlays::LAYER_BOUNDS),
        ),
        standing.context.attach(
            SlotId::new_gen(
                slot.index() + 1,
                flui_foundation::generation::Generation::FIRST,
            ),
            SlotTarget::Standing {
                size: DeviceSize::new(4, 4),
                format: wgpu::TextureFormat::R8Unorm,
            },
            SlotConfig::default(),
        ),
        standing.context.attach(
            SlotId::new_gen(
                slot.index() + 2,
                flui_foundation::generation::Generation::FIRST,
            ),
            SlotTarget::Standing {
                size: DeviceSize::new(4, 4),
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
            },
            SlotConfig::default(),
        ),
    ];
    for refused in refused {
        assert!(
            matches!(refused, Err(Error::InvalidRenderTarget { .. })),
            "{refused:?}"
        );
    }
    (standing
        .context
        .set_debug_overlays(slot, DebugOverlays::NONE))
    .expect("none is no overlay");
    standing
        .context
        .set_visibility(slot, SlotVisibility::Hidden);
    standing
        .draw(&scene, WHOLE)
        .0
        .expect("a hidden frame draws");
}

/// A slot attached hidden takes no share of the memory budget until it is shown, and its image
/// stays through a critical shortage while it is hidden, since the application may sample it.
#[test]
fn a_hidden_standing_image_has_no_budget_and_stays() {
    let (mut context, _factory) = noop_context();
    let mut slots = SlotMint::default();
    let (shown, hidden) = (slots.mint().expect("a slot"), slots.mint().expect("a slot"));
    let target = || SlotTarget::Standing {
        size: size_of(SIDE),
        format: FORMAT,
    };
    context
        .attach(shown, target(), SlotConfig::default())
        .expect("attached");
    let frame = drawn_frame();
    let scene = columns(&[(0.0, 4.0, Color::RED)]);
    context
        .render(shown, frame, &scene, WHOLE, TrackTime::REST)
        .expect("a frame");
    let window_budget = |context: &mut GpuContext| {
        let painter = context.painter.as_mut().expect("a frame built the painter");
        painter.memory_mut().window_budget()
    };
    let of_one = window_budget(&mut context);
    assert!(of_one > 0);

    context
        .attach(
            hidden,
            target(),
            SlotConfig::default().visibility(SlotVisibility::Hidden),
        )
        .expect("attached");
    assert_eq!(window_budget(&mut context), of_one);
    context.set_visibility(hidden, SlotVisibility::Shown);
    assert_eq!(window_budget(&mut context), of_one * 2);

    context.set_visibility(shown, SlotVisibility::Hidden);
    let image = context.standing_image(shown).cloned();
    assert!(image.is_some());
    context.reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    assert_eq!(context.standing_image(shown).cloned(), image);
}

/// A size past the device's limit is refused, and the slot draws at the size it has.
#[test]
fn a_size_past_the_devices_limit_leaves_the_slot_as_it_is() {
    let mut standing = Standing::checked();
    let scene = columns(&[(0.0, 4.0, Color::RED)]);
    let past = standing.context.max_texture_dimension() + 1;
    let slot = standing.slot;
    let refused = RasterBackend::resize(&mut standing.context, slot, size_of(past));
    assert!(
        matches!(refused, Err(Error::InvalidTargetSize { .. })),
        "{refused:?}"
    );
    standing.draw(&scene, WHOLE).0.expect("a frame");
    assert_eq!(standing.side(), Some(SIDE));
}

/// A frame of nothing new at a later time draws what its tracks moved, and that alone.
#[test]
fn a_track_moves_in_a_standing_image_with_no_other_change() {
    use flui_layer::{CubicBezier, CubicBezierTrack, MotionTrack, TransformLayer, TransformTrack};

    let mut standing = Standing::checked();
    let start = TrackTime::from_nanos(5_000_000_000);
    let axis = |to: f64| {
        MotionTrack::from(
            CubicBezierTrack::try_new(
                CubicBezier::LINEAR,
                start,
                std::time::Duration::from_millis(100),
                0.0,
                to,
            )
            .expect("a track"),
        )
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_ltrb(0.0, 0.0, 4.0, 4.0),
        &Paint::fill(Color::RED),
    );
    let mut builder = SceneBuilder::new();
    builder.push_transform(TransformLayer::tracked(
        flui_foundation::geometry::Matrix4::IDENTITY,
        TransformTrack::translation(axis(8.0), axis(0.0)),
    ));
    builder.add_picture(canvas.finish());
    let scene = builder.build();
    let mut at = |nanos: u64, damage| {
        standing.frame = frame_after(standing.frame);
        let slot = standing.slot;
        let time = TrackTime::from_nanos(5_000_000_000 + nanos);
        let drawn = standing
            .context
            .render(slot, standing.frame, &scene, damage, time)
            .expect("the frame draws");
        let counters = standing.context.take_last_counters(slot);
        (drawn, counters.map(|counters| counters.region_passes))
    };
    assert_eq!(at(0, WHOLE).0, PresentOutcome::Presented);
    let (drawn, passes) = at(50_000_000, DamageRegion::Unchanged);
    assert_eq!(drawn, PresentOutcome::Presented);
    assert!(passes.is_some_and(|passes| passes > 0), "{passes:?}");
    assert_eq!(
        at(50_000_000, DamageRegion::Unchanged).0,
        PresentOutcome::NoDamage
    );
}
