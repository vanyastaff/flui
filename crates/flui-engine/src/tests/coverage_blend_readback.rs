//! Readback evidence that partial clip coverage feathers a blend instead of
//! applying it at full strength — one oracle per mode that needs the
//! correction, including portable rendering without a second blend source.
//!
//! ## Why this file exists rather than more cases in the clip suite
//!
//! `tests::clip_layer_readback` answers "does a clip clip?" and counts pixels.
//! These answer "is the arithmetic right?" and assert an exact byte, which
//! needs a scene built backwards from a coverage value that can be predicted on
//! paper. Mixing the two would make both harder to read.
//!
//! ## The seven modes, and why they are seven
//!
//! Folding coverage into the source alpha makes the blender compute
//! `S(a·cov)·(src·cov) + D(a·cov)·dst` where the coverage-correct answer is
//! `mix(dst, S(a)·src + D(a)·dst, cov)`. The source halves always agree — no
//! mode's source factor reads source alpha — so the two differ exactly when the
//! mode's DESTINATION factor cannot absorb `1 − cov`. That is a property of the
//! factor pair, not of `Clear`: `Clear`, `Src`, `SrcIn`, `SrcOut`, `Modulate`,
//! `DstIn` and `DstAtop` all fail it, while `DstOut`, the other erase-by-alpha
//! mode — passes, because `(Zero, OneMinusSrcAlpha)` has exactly the absorbing
//! shape. `crate::shaders::keys::coverage_must_not_fold` is the classification
//! under test; the exhaustive cross-check that it agrees with
//! `blend_state_for`'s own factor table lives beside it.
//!
//! `SrcOut`, `DstAtop` and `Modulate` had no readback coverage at all before
//! this file: they were derived algebraically, and hardware is the authority.
//!
//! ## What makes a sample point evidence
//!
//! Each oracle checks full, partial and excluded samples on both a native
//! dual-source device and a device with the feature deliberately withheld.
//! The folded prediction witnesses the difference from the old fringe.
//!
//! The CPU model lives in `crate::tests::blend_oracle`, shared with the gradient
//! path's suite: it is built from `blend_state_for`'s factors — production's
//! mode table, so a mode cannot be classified one way here and another there —
//! but it never reproduces the correction itself. The corrected prediction is
//! the coverage-correct DEFINITION (`mix(dst, blend_at_full_coverage, cov)`),
//! so a fix that is consistently wrong fails rather than agreeing with
//! itself.

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_layer::SceneBuilder;
use flui_painting::{Canvas, paint::BlendMode, paint::Paint};
use flui_painting::{
    paint::{Clip, ClipOp, Path, Shader, TileMode},
    styling::{Color, ColorRamp},
};

use crate::{
    headless::HeadlessRenderer,
    pipelines::effects::GradientKind,
    shaders::keys::BlendSources,
    tests::blend_oracle::{
        CLIP_HEIGHT, CLIP_LEFT, CLIP_RADIUS, CLIP_TOP, CLIP_WIDTH, EdgeSamples, FRINGE_COVERAGE,
        SIDE, assert_pixel, coverage_correct as coverage_correct_for,
        coverage_folded as coverage_folded_for, premultiplied, sample_the_clip_edge, to_rgba8,
    },
    tests::support::straight_srgb,
};

/// The destination every oracle blends into: opaque, and distinct in all three
/// channels so a per-channel factor error cannot hide.
const DESTINATION: Color = Color::rgba(200, 120, 60, 255);

/// The source every oracle blends. Translucent on purpose: the modes whose
/// destination factor is `SrcAlpha` (`DstIn`, `DstAtop`) reduce to "leave the
/// destination alone" at full opacity, and would then pass against a broken
/// blender.
const SOURCE: Color = Color::rgba(0, 220, 40, 128);

/// What gives a draw the coverage of the rounded clip these oracles blend
/// through. Both leave the partly covered pixel its area, [`FRINGE_COVERAGE`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EdgeClip {
    /// The slot each instance carries (ADR-0489): the clip is the shape alone.
    Slot,
    /// A coverage mask: the shape stands inside a wider rounded one.
    Mask,
}

impl EdgeClip {
    const ALL: [Self; 2] = [Self::Slot, Self::Mask];
}

/// Takes `canvas` off the device grid: under a shear an edge parallel to the
/// axes keeps the partial coverage these oracles read (ADR-0425 §3), where on
/// the grid it fits to a pixel boundary. The shear moves `y` by a ten-thousandth
/// of `x`, which leaves each vertical edge in place and tilts a horizontal one
/// by under a hundredth of a pixel across the surface; a smaller one is the
/// identity to the command dispatcher (`Matrix4::is_identity`).
fn off_the_grid(canvas: &mut Canvas) {
    canvas.skew(0.0, 1e-4);
}

/// Paints `DESTINATION` over the surface, then `SOURCE` with `mode` through an
/// anti-aliased rounded clip whose left edge falls mid-column, held as `clip` says.
fn blend_through_an_anti_aliased_clip(
    renderer: &HeadlessRenderer,
    clip: EdgeClip,
    mode: BlendMode,
) -> EdgeSamples {
    try_blend_through_an_anti_aliased_clip(renderer, clip, mode, None)
        .expect("the admitted capture must rasterize the scene")
}

/// [`blend_through_an_anti_aliased_clip`] with `SOURCE` drawn as a gradient
/// of `kind` whose every stop is `SOURCE`, so the gradient pipeline of that
/// kind blends it.
fn gradient_through_an_anti_aliased_clip(
    renderer: &HeadlessRenderer,
    clip: EdgeClip,
    mode: BlendMode,
    kind: GradientKind,
) -> EdgeSamples {
    let ramp = ColorRamp::from([SOURCE, SOURCE]);
    let centre = Offset::new(f64::from(SIDE) / 2.0, f64::from(SIDE) / 2.0);
    let shader = match kind {
        GradientKind::Linear => Shader::LinearGradient {
            from: Offset::new(0.0, 0.0),
            to: Offset::new(f64::from(SIDE), 0.0),
            ramp,
            tile_mode: TileMode::Clamp,
        },
        GradientKind::Radial => Shader::RadialGradient {
            center: centre,
            radius: f64::from(SIDE),
            ramp,
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        },
        GradientKind::Sweep => Shader::SweepGradient {
            center: centre,
            ramp,
            tile_mode: TileMode::Clamp,
            start_angle: 0.0,
            end_angle: f64::from(std::f32::consts::TAU),
        },
    };
    try_blend_through_an_anti_aliased_clip(renderer, clip, mode, Some(shader))
        .expect("the admitted capture must rasterize the scene")
}

fn try_blend_through_an_anti_aliased_clip(
    renderer: &HeadlessRenderer,
    clip: EdgeClip,
    mode: BlendMode,
    shader: Option<Shader>,
) -> crate::Result<EdgeSamples> {
    let mut source = Paint::fill(SOURCE)
        .with_anti_alias(false)
        .with_blend_mode(mode);
    if let Some(shader) = shader {
        // `Paint::color` alpha scales its gradient stops; an opaque paint
        // draws the `[SOURCE, SOURCE]` gradient at `SOURCE`.
        source.color = Color::WHITE;
        source = source.with_shader(shader);
    }
    let full_surface = Rect::from_xywh(0.0, 0.0, f64::from(SIDE as f32), f64::from(SIDE as f32));
    let edge = RRect::from_rect_circular(
        Rect::from_xywh(
            f64::from(CLIP_LEFT),
            f64::from(CLIP_TOP),
            f64::from(CLIP_WIDTH),
            f64::from(CLIP_HEIGHT),
        ),
        f64::from(CLIP_RADIUS),
    );

    let tree = {
        let mut builder = SceneBuilder::new();
        let mut canvas = Canvas::new();
        off_the_grid(&mut canvas);
        canvas.draw_rect(
            full_surface,
            &Paint::fill(DESTINATION).with_anti_alias(false),
        );
        canvas.save();
        if clip == EdgeClip::Mask {
            canvas.clip_rrect_with(edge.inflate(6.0), ClipOp::Intersect, Clip::AntiAlias);
        }
        canvas.clip_rrect_with(edge, ClipOp::Intersect, Clip::AntiAlias);
        canvas.draw_rect(full_surface, &source);
        canvas.restore();
        builder.add_picture(canvas.finish());
        builder.build()
    };

    let pixels = renderer.render_scene(&tree, (SIDE, SIDE))?;
    Ok(sample_the_clip_edge(&pixels))
}

// ── This scene's bindings of the shared CPU blender ──────────────────────────

/// [`crate::tests::blend_oracle::coverage_correct`] bound to this file's source and
/// destination.
fn coverage_correct(mode: BlendMode, coverage: f32) -> [f32; 4] {
    coverage_correct_for(mode, SOURCE, DESTINATION, coverage)
}

/// [`crate::tests::blend_oracle::coverage_folded`] bound to this file's source and
/// destination.
fn coverage_folded(mode: BlendMode, coverage: f32) -> [f32; 4] {
    coverage_folded_for(mode, SOURCE, DESTINATION, coverage)
}

/// The whole contract for one blend mode, asserted against both devices.
fn assert_partial_coverage_feathers(
    clip: EdgeClip,
    mode: BlendMode,
    feathering: &HeadlessRenderer,
    folded: &HeadlessRenderer,
) {
    let feathered_fringe = coverage_correct(mode, FRINGE_COVERAGE);
    let folded_fringe = coverage_folded(mode, FRINGE_COVERAGE);
    assert_ne!(
        to_rgba8(feathered_fringe),
        to_rgba8(folded_fringe),
        "{mode:?} under {clip:?}: the corrected and folded predictions agree at coverage \
         {FRINGE_COVERAGE}, so this scene cannot tell them apart — pick a source \
         colour, destination, or coverage that separates them before trusting a \
         pass here"
    );

    let untouched_destination = premultiplied(DESTINATION, 1.0);
    let at_full_coverage = coverage_correct(mode, 1.0);

    let portable_samples = blend_through_an_anti_aliased_clip(folded, clip, mode);
    assert_pixel(
        portable_samples.outside_the_clip,
        untouched_destination,
        "portable outside",
    );
    assert_pixel(
        portable_samples.fully_covered,
        at_full_coverage,
        "portable full",
    );
    assert_pixel(
        portable_samples.partially_covered,
        feathered_fringe,
        "portable fringe",
    );
    if !feathering.supports_dual_source_blending() {
        return;
    }

    let feathered_samples = blend_through_an_anti_aliased_clip(feathering, clip, mode);
    assert_pixel(
        feathered_samples.outside_the_clip,
        untouched_destination,
        &format!("{mode:?} under {clip:?}, outside the clip"),
    );
    assert_pixel(
        feathered_samples.fully_covered,
        at_full_coverage,
        &format!(
            "{mode:?} under {clip:?}, fully covered: the correction must not change a pixel the \
             clip admits whole"
        ),
    );
    assert_pixel(
        feathered_samples.partially_covered,
        feathered_fringe,
        &format!(
            "{mode:?} under {clip:?}, partially covered: the pixel must read as the mode applied \
             at full strength and then mixed with the untouched destination by \
             coverage {FRINGE_COVERAGE}"
        ),
    );
}

/// The seven modes whose destination factor cannot absorb `1 - coverage`
/// (`Clear`, `Src`, `SrcIn`, `SrcOut` and `Modulate` scale the destination by
/// coverage alone; `DstIn` and `DstAtop` by `coverage * (1 - alpha)`) each
/// feather a partially covered edge.
fn modes_that_cannot_absorb_coverage_feather_their_partially_covered_edge(
    feathering: &HeadlessRenderer,
    folded: &HeadlessRenderer,
) {
    let mut failures = Vec::new();
    for mode in [
        BlendMode::Clear,
        BlendMode::Src,
        BlendMode::SrcIn,
        BlendMode::DstIn,
        BlendMode::SrcOut,
        BlendMode::DstAtop,
        BlendMode::Modulate,
    ] {
        for clip in EdgeClip::ALL {
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                assert_partial_coverage_feathers(clip, mode, feathering, folded);
            }))
            .is_err()
            {
                failures.push((mode, clip));
            }
        }
    }
    assert!(failures.is_empty(), "coverage modes failed: {failures:?}");
}

/// Each mode a device with a second blend source draws in place (ADR-0527 §1) reads back
/// as the coverage-correct definition at every sampled coverage, on that device and on one
/// without the feature.
///
/// Under the clip's partial coverage a shape and a gradient of each kind take the weighted
/// pipeline of the mode's source factor where it has one, so the mode a batch's uniform or an
/// instance's flags carry is read back, and a pipeline of one source where the coverage folds
/// into the colour. `Plus`, whose clamp no blend factor undoes, composites through the portable
/// path on both devices.
///
/// Red-check: take the coverage out of a mode's weight in `fragment_weighted.wgsl`.
/// ```diff
/// src/shaders/include/fragment_weighted.wgsl
/// -    sources.destination_weight = vec4<f32>(1.0 - coverage) + coverage * weight;
/// +    sources.destination_weight = weight;
/// ```
fn every_mode_drawn_in_place_matches_the_coverage_correct_definition(
    native: &HeadlessRenderer,
    portable: &HeadlessRenderer,
) {
    if !native.supports_dual_source_blending() {
        eprintln!("skipping: this adapter does not expose DUAL_SOURCE_BLENDING");
        return;
    }
    let mut failures = Vec::new();
    let fills = [
        None,
        Some(GradientKind::Linear),
        Some(GradientKind::Radial),
        Some(GradientKind::Sweep),
    ];
    for mode in flui_painting::testing::EVERY_BLEND_MODE
        .iter()
        .copied()
        .filter(|mode| BlendSources::Two.draws_in_place(*mode))
    {
        for (device, renderer) in [("two sources", native), ("one source", portable)] {
            for (clip, fill) in EdgeClip::ALL
                .into_iter()
                .flat_map(|clip| fills.map(|fill| (clip, fill)))
            {
                let samples = match fill {
                    None => blend_through_an_anti_aliased_clip(renderer, clip, mode),
                    Some(kind) => gradient_through_an_anti_aliased_clip(renderer, clip, mode, kind),
                };
                if std::panic::catch_unwind(|| {
                    assert_pixel(
                        samples.outside_the_clip,
                        coverage_correct(mode, 0.0),
                        "outside the clip",
                    );
                    assert_pixel(
                        samples.partially_covered,
                        coverage_correct(mode, FRINGE_COVERAGE),
                        "partially covered",
                    );
                    assert_pixel(
                        samples.fully_covered,
                        coverage_correct(mode, 1.0),
                        "fully covered",
                    );
                })
                .is_err()
                {
                    failures.push((mode, clip, device, fill));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "modes drawn in place failed: {failures:?}"
    );
}

/// `DstOut` is the erase-by-alpha mode one would expect to break alongside
/// `Clear`, and it does not: `(Zero, OneMinusSrcAlpha)` absorbs `1 − coverage`
/// on its own.
///
/// The assertion is that the two devices agree pixel-for-pixel, rather than a
/// predicted value, because the four-sample pass a tessellated `DstOut` edge
/// draws in gives it a coverage a prediction would pin to the sample pattern;
/// agreeing across devices pins what matters, that a mode's coverage does
/// not depend on dual-source blending.
fn dst_out_renders_the_same_with_and_without_a_second_blend_source(
    feathering: &HeadlessRenderer,
    folded: &HeadlessRenderer,
) {
    if !feathering.supports_dual_source_blending() {
        eprintln!("skipping: this adapter does not expose DUAL_SOURCE_BLENDING");
        return;
    }

    for clip in EdgeClip::ALL {
        let feathered_samples =
            blend_through_an_anti_aliased_clip(feathering, clip, BlendMode::DstOut);
        let folded_samples = blend_through_an_anti_aliased_clip(folded, clip, BlendMode::DstOut);

        // Premise: the sampled column really is a partially covered one. Between
        // the untouched destination and the mode at full strength, and equal to
        // neither: otherwise the equality below would hold trivially.
        let untouched = to_rgba8(premultiplied(DESTINATION, 1.0));
        let at_full_coverage = to_rgba8(coverage_correct(BlendMode::DstOut, 1.0));
        let fringe = feathered_samples.partially_covered;
        assert!(
            (at_full_coverage[0]..untouched[0]).contains(&fringe[0]),
            "premise, {clip:?}: the sampled column must be partially covered, expected a red \
         channel strictly between {} (full strength) and {} (untouched), got {}",
            at_full_coverage[0],
            untouched[0],
            fringe[0],
        );

        assert_eq!(
            feathered_samples.partially_covered, folded_samples.partially_covered,
            "{clip:?}: DstOut's destination factor already absorbs 1 - coverage, so a second \
         blend source must not reach it: correcting it would apply the \
         correction twice"
        );
        assert_eq!(
            feathered_samples.fully_covered, folded_samples.fully_covered,
            "{clip:?}: DstOut at full coverage must be untouched by a second blend source"
        );
    }
}

/// Independent coverage survives transparent source paint and sequential operations.
fn portable_transparent_clear_plus_and_overlap(
    _native: &HeadlessRenderer,
    renderer: &HeadlessRenderer,
) {
    for (mode, source, destination, count, expected) in [
        (
            BlendMode::Clear,
            Color::rgba(0, 0, 0, 0),
            Color::WHITE,
            1,
            [0.5; 4],
        ),
        (
            BlendMode::Clear,
            Color::rgba(0, 0, 0, 0),
            Color::WHITE,
            2,
            [0.25; 4],
        ),
        (
            BlendMode::Plus,
            Color::rgba(204, 204, 204, 255),
            Color::rgba(204, 204, 204, 255),
            1,
            [0.9, 0.9, 0.9, 1.0],
        ),
    ] {
        let mut canvas = Canvas::new();
        off_the_grid(&mut canvas);
        let full = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
        canvas.draw_rect(full, &Paint::fill(destination).with_anti_alias(false));
        canvas.clip_rect_with(
            Rect::from_xywh(2.5, 0.0, 5.5, 8.0),
            ClipOp::Intersect,
            Clip::AntiAlias,
        );
        for _ in 0..count {
            canvas.draw_rect(
                full,
                &Paint::fill(source)
                    .with_anti_alias(false)
                    .with_blend_mode(mode),
            );
        }
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let pixels = renderer
            .render_scene(&builder.build(), (8, 8))
            .expect("portable coverage render");
        let offset = (4 * 8 + 2) * 4;
        let actual = pixels[offset..offset + 4].try_into().expect("RGBA pixel");
        assert_pixel(
            actual,
            expected,
            &format!("{mode:?} count={count}, half coverage"),
        );
    }
    // Group compositing must use the same clamp-before-coverage definition.
    let full = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
    let color = Color::rgb(204, 204, 204);
    let mut canvas = Canvas::new();
    off_the_grid(&mut canvas);
    canvas.draw_rect(full, &Paint::fill(color).with_anti_alias(false));
    canvas.clip_rect_with(
        Rect::from_xywh(2.5, 0.0, 5.5, 8.0),
        ClipOp::Intersect,
        Clip::AntiAlias,
    );
    canvas.save_layer(
        Some(full),
        &Paint::fill(Color::WHITE).with_blend_mode(BlendMode::Plus),
    );
    canvas.draw_rect(full, &Paint::fill(color).with_anti_alias(false));
    canvas.restore();
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene(&builder.build(), (8, 8))
        .expect("group saturated Plus render");
    let fringe = (4 * 8 + 2) * 4;
    assert_pixel(
        pixels[fringe..fringe + 4].try_into().expect("RGBA pixel"),
        [0.9, 0.9, 0.9, 1.0],
        "group saturated Plus fringe",
    );
    let outside = 4 * 8 * 4;
    assert_eq!(
        &pixels[outside..outside + 4],
        &[204, 204, 204, 255],
        "group Plus excluded destination"
    );
}

/// Varying source alpha must not stand in for independent clip coverage.
fn portable_fractional_src_gradient_preserves_destination(
    _native: &HeadlessRenderer,
    renderer: &HeadlessRenderer,
) {
    let mut canvas = Canvas::new();
    off_the_grid(&mut canvas);
    let full = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
    canvas.draw_rect(full, &Paint::fill(Color::WHITE).with_anti_alias(false));
    canvas.clip_rect_with(
        Rect::from_xywh(2.5, 0.0, 5.5, 8.0),
        ClipOp::Intersect,
        Clip::AntiAlias,
    );
    canvas.draw_rect(
        full,
        &Paint::fill(Color::WHITE)
            .with_anti_alias(false)
            .with_blend_mode(BlendMode::Src)
            .with_shader(Shader::LinearGradient {
                from: Offset::new(0.0, 0.0),
                to: Offset::new(0.0, 8.0),
                ramp: straight_srgb([Color::rgba(255, 0, 0, 0), Color::rgba(255, 0, 0, 255)]),
                tile_mode: TileMode::Clamp,
            }),
    );
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene(&builder.build(), (8, 8))
        .expect("portable gradient render");
    for y in [1usize, 4, 6] {
        let alpha = (y as f32 + 0.5) / 8.0;
        let offset = (y * 8 + 2) * 4;
        let actual = pixels[offset..offset + 4].try_into().expect("RGBA pixel");
        assert_pixel(
            actual,
            [0.5 + 0.5 * alpha, 0.5, 0.5, 0.5 + 0.5 * alpha],
            "Src varying alpha at half clip coverage",
        );
    }
}

/// Intrinsic gradient AA supplies geometry coverage even without a clip chain.
fn portable_intrinsic_gradient_clear_ignores_source_alpha(
    _native: &HeadlessRenderer,
    renderer: &HeadlessRenderer,
) {
    let render = |family, rounded, clipped, mode, color| {
        let mut canvas = Canvas::new();
        // The fringe reads a gradient's partial edge coverage, off the grid (ADR-0425 §3).
        off_the_grid(&mut canvas);
        let full = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
        canvas.draw_rect(full, &Paint::fill(Color::WHITE).with_anti_alias(false));
        if clipped {
            canvas.clip_rect_with(
                Rect::from_xywh(3.0, 3.0, 9.0, 9.0),
                ClipOp::Intersect,
                Clip::HardEdge,
            );
        }
        let ramp = ColorRamp::from([color, color]);
        let shader = match family {
            0 => Shader::LinearGradient {
                from: Offset::ZERO,
                to: Offset::new(16.0, 0.0),
                ramp,
                tile_mode: TileMode::Clamp,
            },
            1 => Shader::RadialGradient {
                center: Offset::new(8.0, 8.0),
                radius: 16.0,
                ramp,
                tile_mode: TileMode::Clamp,
                focal: None,
                focal_radius: None,
            },
            _ => Shader::SweepGradient {
                center: Offset::new(8.0, 8.0),
                ramp,
                tile_mode: TileMode::Clamp,
                start_angle: 0.0,
                end_angle: std::f64::consts::TAU,
            },
        };
        let paint = Paint::fill(Color::WHITE)
            .with_anti_alias(false)
            .with_blend_mode(mode)
            .with_shader(shader);
        let bounds = Rect::from_xywh(2.5, 2.0, 11.0, 12.0);
        if rounded {
            canvas.draw_rrect(RRect::from_rect_circular(bounds, 3.0), &paint);
        } else {
            canvas.draw_rect(bounds, &paint);
        }
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        renderer
            .render_scene(&builder.build(), (16, 16))
            .expect("intrinsic coverage render")
    };
    for family in 0..3 {
        for rounded in [false, true] {
            for clipped in [false, true] {
                let reference = render(family, rounded, clipped, BlendMode::SrcOver, Color::BLACK);
                let cleared = render(
                    family,
                    rounded,
                    clipped,
                    BlendMode::Clear,
                    Color::rgba(0, 0, 0, 0),
                );
                if !clipped {
                    let fringe = reference[(8 * 16 + 2) * 4];
                    assert!(
                        (32..224).contains(&fringe),
                        "family {family}, rounded {rounded}: partial intrinsic coverage required: {fringe}"
                    );
                }
                // Corners exercise derivative quads; the odd hard clip also
                // checks that aligning the scratch origin cannot widen writes.
                for (pixel, (expected, actual)) in reference
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(cleared.as_chunks::<4>().0)
                    .enumerate()
                {
                    for channel in actual {
                        assert!(
                            channel.abs_diff(expected[0]) <= 2,
                            "family {family}, rounded {rounded}, clipped {clipped}, pixel ({}, {}): Clear {channel}, reference {}",
                            pixel % 16,
                            pixel / 16,
                            expected[0],
                        );
                    }
                    let (x, y) = (pixel % 16, pixel / 16);
                    if clipped && (!(3..12).contains(&x) || !(3..12).contains(&y)) {
                        assert_eq!(actual, &[255; 4], "outside hard clip at ({x}, {y})");
                    }
                }
            }
        }
    }
}

/// Two cropped gradient operations keep their order around an ordinary draw.
fn cropped_gradient_clear_runs_preserve_barrier_and_order(
    _native: &HeadlessRenderer,
    renderer: &HeadlessRenderer,
) {
    let mut canvas = Canvas::new();
    // Each Clear covers pixel 2 by half, a partial edge coverage read off the grid
    // (ADR-0425 §3).
    off_the_grid(&mut canvas);
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        &Paint::fill(Color::RED).with_anti_alias(false),
    );
    let clear = Paint::fill(Color::WHITE)
        .with_blend_mode(BlendMode::Clear)
        .with_shader(Shader::LinearGradient {
            from: Offset::ZERO,
            to: Offset::new(32.0, 0.0),
            ramp: ColorRamp::from([Color::rgba(0, 0, 0, 0), Color::rgba(0, 0, 0, 0)]),
            tile_mode: TileMode::Clamp,
        });
    let bounds = RRect::from_rect_circular(Rect::from_xywh(2.5, 2.0, 20.0, 28.0), 1.0);
    canvas.draw_rrect(bounds, &clear);
    canvas.draw_rect(
        Rect::from_xywh(16.0, 0.0, 16.0, 32.0),
        &Paint::fill(Color::GREEN).with_anti_alias(false),
    );
    canvas.draw_rrect(bounds, &clear);
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    let pixels = renderer
        .render_scene(&builder.build(), (32, 32))
        .expect("cropped ordered gradients");
    let sample = |x: usize| -> [u8; 4] {
        pixels[(16 * 32 + x) * 4..(16 * 32 + x) * 4 + 4]
            .try_into()
            .expect("RGBA pixel")
    };
    assert_pixel(
        sample(2),
        [0.25, 0.0, 0.0, 0.25],
        "two independent half-coverage Clears",
    );
    assert_eq!(
        sample(18),
        [0; 4],
        "second gradient clears the intervening green draw"
    );
    assert_eq!(
        sample(26),
        [0, 255, 0, 255],
        "crop preserves green outside both gradients"
    );
}

/// Fragment clip sampling remains in attachment coordinates after a cropped isolation.
fn cropped_fragment_clip_origin_matches_attachment(
    _native: &HeadlessRenderer,
    portable: &HeadlessRenderer,
) {
    let color = Color::rgba(0, 0, 255, 128);
    let ramp = ColorRamp::from([color, color]);
    let shaders = [
        None,
        Some(Shader::LinearGradient {
            from: Offset::ZERO,
            to: Offset::new(32.0, 0.0),
            ramp: ramp.clone(),
            tile_mode: TileMode::Clamp,
        }),
        Some(Shader::RadialGradient {
            center: Offset::new(16.0, 16.0),
            radius: 32.0,
            ramp: ramp.clone(),
            tile_mode: TileMode::Clamp,
            focal: None,
            focal_radius: None,
        }),
        Some(Shader::SweepGradient {
            center: Offset::new(16.0, 16.0),
            ramp,
            tile_mode: TileMode::Clamp,
            start_angle: 0.0,
            end_angle: std::f64::consts::TAU,
        }),
    ];
    for (family, shader) in shaders.into_iter().enumerate() {
        let mut canvas = Canvas::new();
        off_the_grid(&mut canvas);
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
            &Paint::fill(Color::WHITE).with_anti_alias(false),
        );
        canvas.clip_rect_with(
            Rect::from_xywh(10.5, 8.5, 8.0, 8.0),
            ClipOp::Intersect,
            Clip::AntiAlias,
        );
        let mut paint = Paint::fill(color)
            .with_anti_alias(false)
            .with_blend_mode(BlendMode::Src);
        let bounds = if let Some(shader) = shader {
            // The paint's alpha scales its shader: an opaque paint draws the
            // gradient's `color` as the solid family draws it.
            paint = paint.with_shader(shader);
            paint.color = Color::WHITE;
            Rect::from_xywh(9.0, 7.0, 12.0, 12.0)
        } else {
            Rect::from_xywh(10.0, 8.0, 10.0, 10.0)
        };
        canvas.draw_rect(bounds, &paint);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let pixels = portable
            .render_scene(&builder.build(), (32, 32))
            .expect("cropped clip render");
        let sample = |x: usize| -> [u8; 4] {
            pixels[(12 * 32 + x) * 4..(12 * 32 + x) * 4 + 4]
                .try_into()
                .expect("RGBA pixel")
        };
        let alpha = 128.0 / 255.0;
        assert_pixel(
            sample(10),
            [0.5, 0.5, 0.5 + 0.5 * alpha, 0.5 + 0.5 * alpha],
            &format!("family {family} cropped fringe"),
        );
        assert_eq!(
            sample(13),
            [0, 0, 128, 128],
            "family {family} full coverage"
        );
        assert_eq!(sample(9), [255; 4], "family {family} excluded pixel");
    }
}

/// Over a destination of alpha one half, which tells a factor of the destination's alpha from
/// one, a partly covered pixel holds the mode at full strength mixed with what was there by its
/// coverage: on a device that blends from two sources and on one that does not.
///
/// Red-check: draw `SourceFactor::DestinationAlpha` with the state of `SourceFactor::One`.
/// ```diff
/// src/pipelines/variants.rs
/// -            SourceFactor::DestinationAlpha => wgpu::BlendFactor::DstAlpha,
/// +            SourceFactor::DestinationAlpha => wgpu::BlendFactor::One,
/// ```
fn a_fringe_over_a_translucent_destination_is_mixed_by_its_coverage(
    native: &HeadlessRenderer,
    portable: &HeadlessRenderer,
) {
    let destination = Color::rgba(200, 120, 60, 128);
    let source = Color::rgba(30, 220, 80, 128);
    let mut failures = Vec::new();
    for mode in flui_painting::testing::EVERY_BLEND_MODE
        .iter()
        .copied()
        .filter(|mode| BlendSources::Two.draws_in_place(*mode))
    {
        let full = Rect::from_xywh(0.0, 0.0, 8.0, 8.0);
        let mut canvas = Canvas::new();
        off_the_grid(&mut canvas);
        canvas.draw_rect(
            full,
            &Paint::fill(Color::rgba(0, 0, 0, 0))
                .with_anti_alias(false)
                .with_blend_mode(BlendMode::Clear),
        );
        canvas.draw_rect(full, &Paint::fill(destination).with_anti_alias(false));
        canvas.clip_rect_with(
            Rect::from_xywh(2.5, 0.0, 5.5, 8.0),
            ClipOp::Intersect,
            Clip::AntiAlias,
        );
        canvas.draw_rect(
            full,
            &Paint::fill(source)
                .with_anti_alias(false)
                .with_blend_mode(mode),
        );
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        let scene = builder.build();
        for (device, renderer) in [("two sources", native), ("one source", portable)] {
            let pixels = renderer
                .render_scene(&scene, (8, 8))
                .expect("translucent destination render");
            for (x, coverage) in [(0usize, 0.0), (2, 0.5), (4, 1.0)] {
                let offset = (4 * 8 + x) * 4;
                let actual = pixels[offset..offset + 4].try_into().expect("RGBA pixel");
                let expected = coverage_correct_for(mode, source, destination, coverage);
                if std::panic::catch_unwind(|| assert_pixel(actual, expected, "")).is_err() {
                    failures.push((mode, device, coverage, actual, to_rgba8(expected)));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "translucent destination modes failed: {failures:?}"
    );
}

/// A shape drawn from triangles has the same edge under a clip mask, where the mask lets it
/// whole, as under no clip, and in a gradient as in a colour: the isolation takes the four samples
/// the shape's own pass takes (ADR-0454 §4).
///
/// Red-check: isolate at one sample in `draw_tess_apart` or in `draw_gradients_apart`, and an
/// edge pixel is whole or none.
/// ```diff
/// src/replay/flush/coverage.rs
/// -            TessellatedEdges::from_present(batch.edges == TessEdges::Free),
/// +            TessellatedEdges::Absent,
/// ```
/// ```diff
/// src/replay/flush/coverage.rs
/// -                    TessellatedEdges::from_present(run.mesh().is_some()),
/// +                    TessellatedEdges::Absent,
/// ```
fn an_isolated_edge_is_as_smooth_as_one_in_a_shared_pass(
    native: &HeadlessRenderer,
    portable: &HeadlessRenderer,
) {
    const SIZE: u32 = 48;
    // The mask lets everything left of here through, and cuts the shape further right.
    const INSIDE: usize = 24;
    let render =
        |renderer: &HeadlessRenderer, path: &Path, paint: &Paint, is_masked: bool| -> Vec<u8> {
            let mut canvas = Canvas::new();
            off_the_grid(&mut canvas);
            canvas.draw_rect(
                Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
                &Paint::fill(Color::rgba(200, 120, 60, 200)).with_anti_alias(false),
            );
            if is_masked {
                // Two rounded clips are past what one slot holds where each cuts the shape: one by
                // its side, the other by a corner.
                for (right, radius) in [(34.5, 4.0), (36.0, 16.0)] {
                    let cut = Rect::from_ltrb(2.0, 2.0, right, 46.0);
                    canvas.clip_rrect_with(
                        RRect::from_rect_circular(cut, radius),
                        ClipOp::Intersect,
                        Clip::AntiAlias,
                    );
                }
            }
            canvas.draw_path(path, paint);
            let mut builder = SceneBuilder::new();
            builder.add_picture(canvas.finish());
            let pixels = renderer
                .render_scene(&builder.build(), (SIZE, SIZE))
                .expect("the slope renders");
            let (rows, _) = pixels.as_chunks::<{ SIZE as usize * 4 }>();
            rows.iter()
                .flat_map(|row| row[4 * 4..INSIDE * 4].to_vec())
                .collect()
        };
    let mut slope = Path::new();
    slope.move_to(Point::new(8.3, 10.2));
    slope.line_to(Point::new(44.0, 14.6));
    slope.line_to(Point::new(44.0, 38.0));
    slope.line_to(Point::new(12.7, 34.4));
    slope.close();
    // Corners enough for a mesh that stays on the GPU.
    let mut disc = Path::new();
    for corner in 0..300_u32 {
        let (sin, cos) = (f64::from(corner) * std::f64::consts::TAU / 300.0).sin_cos();
        let point = Point::new(26.4 + 18.0 * cos, 24.2 + 14.0 * sin);
        if corner == 0 {
            disc.move_to(point);
        } else {
            disc.line_to(point);
        }
    }
    disc.close();
    // Every stop is the colour, so a gradient draws what the colour draws.
    let shader = Shader::LinearGradient {
        from: Offset::ZERO,
        to: Offset::new(f64::from(SIZE), 0.0),
        ramp: ColorRamp::from([SOURCE, SOURCE]),
        tile_mode: TileMode::Clamp,
    };
    let mut failures = Vec::new();
    for mode in [
        BlendMode::Src,
        BlendMode::Clear,
        BlendMode::SrcOut,
        BlendMode::Plus,
    ] {
        for (shape, path, color) in [
            ("fill", &slope, Paint::fill(SOURCE)),
            ("stroke", &slope, Paint::stroke(SOURCE, 3.0)),
            ("resident mesh", &disc, Paint::fill(SOURCE)),
        ] {
            // The mark keeps a path on triangles where its mode has tiles.
            let color = color.with_blend_mode(mode).with_shared_edges(true);
            let mut gradient = color.clone().with_shader(shader.clone());
            gradient.color = Color::WHITE;
            for (device, renderer) in [("two sources", native), ("one source", portable)] {
                let expected = render(renderer, path, &color, false);
                for (ink, paint, is_masked) in [
                    ("colour", &color, true),
                    ("gradient", &gradient, false),
                    ("gradient", &gradient, true),
                ] {
                    let furthest =
                        std::iter::zip(&expected, &render(renderer, path, paint, is_masked))
                            .map(|(expected, actual)| expected.abs_diff(*actual))
                            .max();
                    if furthest > Some(2) {
                        failures.push((mode, shape, ink, is_masked, device, furthest));
                    }
                }
            }
        }
    }
    assert!(failures.is_empty(), "isolated edges differ: {failures:?}");
}

/// Coverage-blend contract, read back from the GPU: dst-out independence of the
/// second blend source, and feathered edges for modes that cannot absorb coverage.
#[test]
fn coverage_blend_reads_back_as_specified() {
    let Some(native) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let portable = pollster::block_on(native.without_dual_source_blending())
        .expect("adapter must answer with fewer features");
    type CoverageCase = fn(&HeadlessRenderer, &HeadlessRenderer);
    let cases: [(&str, CoverageCase); 10] = [
        (
            "isolated edges of triangles",
            an_isolated_edge_is_as_smooth_as_one_in_a_shared_pass,
        ),
        (
            "folded Porter-Duff modes",
            every_mode_drawn_in_place_matches_the_coverage_correct_definition,
        ),
        (
            "translucent destination Porter-Duff",
            a_fringe_over_a_translucent_destination_is_mixed_by_its_coverage,
        ),
        (
            "cropped fragment clip origin",
            cropped_fragment_clip_origin_matches_attachment,
        ),
        (
            "cropped gradient ordering",
            cropped_gradient_clear_runs_preserve_barrier_and_order,
        ),
        (
            "intrinsic gradient transparent Clear",
            portable_intrinsic_gradient_clear_ignores_source_alpha,
        ),
        (
            "fractional Src with gradient alpha",
            portable_fractional_src_gradient_preserves_destination,
        ),
        (
            "transparent Clear, overlap and Plus",
            portable_transparent_clear_plus_and_overlap,
        ),
        (
            "DstOut independent of optional feature",
            dst_out_renders_the_same_with_and_without_a_second_blend_source,
        ),
        (
            "fractional Porter-Duff modes",
            modes_that_cannot_absorb_coverage_feather_their_partially_covered_edge,
        ),
    ];
    let mut failures = Vec::new();
    for (name, case) in cases {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| case(&native, &portable)))
            .is_err()
        {
            failures.push(name);
        }
    }
    assert!(
        failures.is_empty(),
        "coverage readbacks failed: {failures:?}"
    );
}
