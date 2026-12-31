//! Slots of one context share its texture cache, so a `KTX2` image the
//! cache refused stays refused across every slot's frames, and each frame
//! reports the `KTX2` work done in it (ADR-0474).
//!
//! The slots run on wgpu's no-op backend, which offers no texture
//! compression: a `BC1` image decodes for its upload on every host, and an
//! `ASTC` one is refused wherever `flui-painting` has no `ASTC` decoder.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use flui_foundation::geometry::Rect;
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
use flui_painting::{
    Canvas,
    paint::{FilterQuality, Image, Ktx2Format, Paint},
    styling::Color,
};

use super::tests::{drawn_frame, frame_after, noop_context};
use crate::executor::{RasterBackend, SlotMint};
use crate::tests::support::{BC1_BLACK, EventCounter, two_level_ktx2};

/// A scene that draws `images` at `FilterQuality::Low` and `High`, `shift`
/// pixels from the origin, or a square alone when `images` is empty.
fn scene(images: &[&Image], shift: f64) -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(shift, 0.0, 4.0, 4.0),
        &Paint::fill(Color::BLACK),
    );
    let mut high = Paint::fill(Color::WHITE);
    high.filter_quality = FilterQuality::High;
    for image in images {
        canvas.draw_image(
            (*image).clone(),
            Rect::from_xywh(shift, 0.0, 8.0, 8.0),
            None,
        );
        canvas.draw_image(
            (*image).clone(),
            Rect::from_xywh(shift, 8.0, 8.0, 8.0),
            Some(&high),
        );
    }
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.build()
}

/// Two offscreen slots of one no-op context alternate 100 frames each: the
/// first draws an `ASTC` image and a `BC1` one, the second neither. The
/// `ASTC` image is refused and warned about once over the 100 frames, though
/// every frame of the second slot ends without drawing it, and its draws are
/// skipped without a load error. The first slot's first report counts the
/// `BC1` image's two decoded levels and the refusal, and no later report of
/// either slot counts any. In a build whose `flui-painting` decodes `ASTC`,
/// its two levels decode in that first frame instead.
///
/// A refusal dropped at a frame's end, or a refused load logged where it is drawn, shows
/// only in a build that refuses `ASTC`, one without `ktx2-software-decode`.
///
/// Red-check: leave `ktx2_levels_decoded` out of `PainterReports::report` and the first
/// report counts none.
///
/// ```diff
/// src/frame/painter_reports.rs
/// -        recorded.ktx2_levels_decoded = since.ktx2_levels_decoded;
/// ```
#[test]
fn a_refusal_stands_across_the_frames_of_every_slot_and_is_reported_once() {
    let refuses = !Ktx2Format::Astc4x4RgbaUnorm.supports_cpu_decode();
    let warnings = Arc::new(AtomicUsize::new(0));
    let load_errors = Arc::new(AtomicUsize::new(0));
    let subscriber = EventCounter::new("ktx2_image_refused", Arc::clone(&warnings))
        .and("image_load_failed", Arc::clone(&load_errors));

    let (mut context, _factory) = noop_context();
    let mut mint = SlotMint::default();
    let drawing = mint.mint().expect("a slot id");
    let other = mint.mint().expect("a slot id");
    for slot in [drawing, other] {
        context
            .attach_offscreen(slot, (32, 32), wgpu::TextureFormat::Rgba8Unorm)
            .expect("an offscreen slot attaches");
    }
    let astc = two_level_ktx2(Ktx2Format::Astc4x4RgbaUnorm, &[0_u8; 16]);
    let bc1 = two_level_ktx2(Ktx2Format::Bc1RgbUnorm, &BC1_BLACK);

    let reports = tracing::subscriber::with_default(subscriber, || {
        let mut frames = [drawn_frame(), drawn_frame()];
        let mut reports = Vec::new();
        for frame in 0..100_u32 {
            // A scene of its own each frame, recorded without the cache: every
            // frame of the first slot loads the images again.
            let shift = f64::from(frame % 8);
            for (index, (slot, images)) in [(drawing, vec![&astc, &bc1]), (other, Vec::new())]
                .into_iter()
                .enumerate()
            {
                frames[index] = frame_after(frames[index]);
                context
                    .render(
                        slot,
                        frames[index],
                        &scene(&images, shift),
                        DamageRegion::Full(FullReason::DamageOff),
                        flui_layer::TrackTime::REST,
                    )
                    .expect("the frame renders");
                let counters = context.take_last_counters(slot).expect("the frame reports");
                reports.push((
                    index,
                    counters.ktx2_levels_decoded,
                    counters.ktx2_images_refused,
                ));
            }
        }
        reports
    });

    let first = (0, 2 + if refuses { 0 } else { 2 }, u64::from(refuses));
    assert_eq!(reports[0], first, "the first slot's first report");
    let later: Vec<_> = reports[1..]
        .iter()
        .filter(|(_, decoded, refused)| *decoded != 0 || *refused != 0)
        .collect();
    assert_eq!(
        later,
        Vec::<&(usize, u64, u64)>::new(),
        "no later report counts work"
    );
    assert_eq!(warnings.load(Ordering::Relaxed), usize::from(refuses));
    assert_eq!(load_errors.load(Ordering::Relaxed), 0);
}
