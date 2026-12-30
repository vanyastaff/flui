//! Shapes under a blend mode in the pass of what is around them (ADR-0527): what they cost, and
//! their pixels against `Color::blend`, one operation after another.

use super::{clip_frames::Stage, *};
use crate::{
    shaders::keys::{BlendSources, lays_a_mask},
    tests::{
        blend_oracle::{blend_by_formula, premultiplied},
        support::Numbers,
    },
};
use flui_foundation::geometry::{Offset, Point, RRect, Vec2};
use flui_painting::{
    VertexMesh,
    paint::{
        BlendMode, Clip, ColorFilter, CoverageClass, Image, ImageRepeat, Paint, Path, Shader,
        TileMode, VertexBlendMode, VertexMode,
    },
    styling::{Color, ColorRamp},
    testing::EVERY_BLEND_MODE,
};

const SIDE: u32 = 96;

/// A stage on each kind of device the adapter has.
fn stages() -> Vec<(BlendSources, Stage)> {
    [(BlendSources::Two, true), (BlendSources::One, false)]
        .into_iter()
        .filter_map(|(sources, two)| {
            Some((sources, Stage::with_two_blend_sources(two, (SIDE, SIDE))?))
        })
        .collect()
}

/// How a shape reaches the pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// A rectangle on whole pixels: two triangles.
    Box,
    /// A rectangle turned by a hundredth of a radian, a third of a pixel at its corners: a path.
    TurnedBox,
    /// A path of six straight sides.
    Path,
    /// The path in a gradient of one colour.
    GradientPath,
    Rounded,
    /// A rectangle in a gradient of one colour, which smooths its edges itself.
    Gradient,
    /// Triangles of the application, which four samples smooth.
    Mesh,
    /// An image of one colour, on whole pixels.
    Image,
    /// The image through a colour filter that leaves its colour, in passes of its own.
    FilteredImage,
    /// A layer that holds the rectangle.
    Layer,
}

const KINDS: [Kind; 10] = [
    Kind::Box,
    Kind::TurnedBox,
    Kind::Path,
    Kind::GradientPath,
    Kind::Rounded,
    Kind::Gradient,
    Kind::Mesh,
    Kind::Image,
    Kind::FilteredImage,
    Kind::Layer,
];

/// `area` without what lies right of and below the point 8 pixels into it: the outline of
/// [`Kind::Path`].
fn corner_path(area: Rect<f64>) -> Path {
    let corner = area.top_left() + Vec2::new(8.0, 8.0);
    let mut path = Path::new();
    path.move_to(Point::new(area.left(), area.top()));
    for (x, y) in [
        (area.right(), area.top()),
        (area.right(), corner.y),
        (corner.x, corner.y),
        (corner.x, area.bottom()),
        (area.left(), area.bottom()),
    ] {
        path.line_to(Point::new(x, y));
    }
    path.close();
    path
}

fn mesh(corners: Vec<Point<f64>>, indices: Vec<u32>) -> VertexMesh {
    VertexMesh::new(VertexMode::Triangles, corners, None, None, indices)
}

/// Draws a shape of `kind` over `area`, of whole pixels, in `color` under `mode`.
fn draw(painter: &mut FramePainter, kind: Kind, area: Rect<f64>, color: Color, mode: BlendMode) {
    let paint = Paint::fill(color).with_blend_mode(mode);
    let graded = || {
        let white = Paint::fill(Color::WHITE).with_blend_mode(mode);
        white.with_shader(Shader::LinearGradient {
            from: Offset::new(area.left(), 0.0),
            to: Offset::new(area.right(), 0.0),
            ramp: ColorRamp::from([color, color]),
            tile_mode: TileMode::Clamp,
        })
    };
    // Off the grid by less than a sampled pixel sees.
    let between = area.translate(Vec2::new(0.25, 0.25));
    let image = || Image::from_rgba8(4, 4, color.to_rgba8().repeat(16));
    match kind {
        Kind::Box => painter.draw_rect(area, &paint),
        Kind::TurnedBox => {
            let (width, height) = (area.width(), area.height());
            painter.save();
            painter.translate(Offset::new(area.center().x, area.center().y));
            painter.rotate(0.01);
            painter.draw_rect(
                Rect::from_xywh(-width / 2.0, -height / 2.0, width, height),
                &paint,
            );
            painter.restore();
        }
        Kind::Path => painter.draw_path(&corner_path(between), &paint),
        Kind::GradientPath => painter.draw_path(&corner_path(between), &graded()),
        Kind::Rounded => painter.draw_rrect(RRect::from_rect_circular(between, 3.0), &paint),
        Kind::Gradient => painter.draw_rect(area, &graded()),
        Kind::Image => painter.draw_image(&image(), area, mode),
        Kind::FilteredImage => {
            let filter = ColorFilter::Matrix(flui_painting::paint::ColorMatrix::identity());
            painter.draw_image_region(
                &image(),
                Rect::from_xywh(0.0, 0.0, 4.0, 4.0),
                area,
                None,
                ImageRepeat::NoRepeat,
                Some(filter),
                Some(&Paint::fill(Color::WHITE).with_blend_mode(mode)),
            );
        }
        Kind::Layer => {
            let whole = Paint::fill(Color::WHITE).with_blend_mode(mode);
            painter.save_layer(Some(area), &whole);
            painter.draw_rect(area, &Paint::fill(color));
            painter.restore_layer();
        }
        Kind::Mesh => painter.draw_vertices(
            &mesh(
                vec![
                    area.top_left(),
                    area.top_right(),
                    area.bottom_right(),
                    area.bottom_left(),
                ],
                vec![0, 1, 2, 0, 2, 3],
            ),
            VertexBlendMode::Modulate,
            &paint,
        ),
    }
}

fn pixel(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * SIDE + x) * 4) as usize;
    [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
}

/// A shape of any kind under any mode a device draws in place shares the pass of what is before
/// and after it: no copy, no texture and, but for triangles of the application, a gradient over a
/// path and the paths of a mode whose coverage no pipeline of one source keeps apart, one sample.
///
/// Red-check: draw a shape under another mode than `SrcOver` apart, or answer
/// `TessEdges::Free` for a rectangle on whole pixels.
/// ```diff
/// src/record/batches.rs
/// -if !target.blends.draws_in_place(key.blend_mode()) {
/// +if key.blend_mode() != BlendMode::SrcOver {
/// ```
/// ```diff
/// src/record/batches/shapes.rs
/// -crate::record::command_ir::TessEdges::OnPixels,
/// +crate::record::command_ir::TessEdges::Free,
/// ```
#[test]
fn a_shape_under_a_mode_drawn_in_place_shares_the_pass_of_its_neighbours() {
    for (sources, mut stage) in stages() {
        for &mode in EVERY_BLEND_MODE {
            if !sources.draws_in_place(mode) {
                continue;
            }
            let in_the_pass = |kind: &Kind| !matches!(kind, Kind::Layer);
            for kind in KINDS.into_iter().filter(in_the_pass) {
                let class = mode.coverage_class();
                // A gradient's edge is mixed by the portable compositor under `Plus`, and on a
                // device with one source under each mode that keeps coverage apart, but for a box over whole
                // pixels under a mode of a mask, which has no edge.
                let is_mixed_apart = class == CoverageClass::Saturating
                    || (sources == BlendSources::One && class != CoverageClass::Absorbing);
                let has_no_edge = kind == Kind::Gradient && lays_a_mask(mode);
                if matches!(kind, Kind::Gradient | Kind::GradientPath)
                    && is_mixed_apart
                    && !has_no_edge
                {
                    continue;
                }
                // A gradient over a path is tiles under `SrcOver` alone.
                let is_tiled = match kind {
                    Kind::Mesh => false,
                    Kind::GradientPath => mode == BlendMode::SrcOver,
                    _ => !is_mixed_apart || has_no_edge,
                };
                let mut frame = || {
                    stage
                        .frame(|painter| {
                            let whole = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
                            painter.draw_rect(whole, &Paint::fill(Color::rgba(40, 90, 170, 200)));
                            for at in 0..4 {
                                let area = Rect::from_xywh(24.0 * f64::from(at), 8.0, 20.0, 40.0);
                                let color = Color::rgba(200, 120, 60, 160);
                                draw(painter, kind, area, color, mode);
                            }
                            let last = Rect::from_xywh(0.0, 32.0, 96.0, 8.0);
                            painter.draw_rect(last, &Paint::fill(Color::rgba(9, 200, 9, 120)));
                        })
                        .expect("the frame renders")
                        .work
                };
                // The first frame takes the glyph and ramp textures the painter keeps.
                frame();
                let work = frame();
                let name = format!("{sources:?} {mode:?} {kind:?}: {work:?}");
                assert_eq!(work.texture_copies, 0, "{name}");
                assert_eq!(work.texture_creations, 0, "{name}");
                if is_tiled || matches!(kind, Kind::Box | Kind::Image | Kind::FilteredImage) {
                    assert_eq!(work.render_passes, 1, "{name}");
                    assert_eq!(work.multisample_passes, 0, "{name}");
                } else {
                    assert_eq!(work.multisample_passes, 1, "{name}");
                }
            }
        }
    }
}

/// An image, a filtered one and a layer need no copy of what is under
/// them where the device draws their mode in place, whole or cut smoothly by a clip.
///
/// Red-check: answer `mode.is_advanced()` for whether the quad of a layer reads what is beneath
/// it.
/// ```diff
/// src/record/command_ir/external.rs
/// +let reads_beneath = blend.is_advanced();
///  if reads_beneath && coloring.filter.is_some() {
/// ```
#[test]
fn a_layer_under_a_mode_drawn_in_place_copies_nothing() {
    for (sources, mut stage) in stages() {
        for &mode in EVERY_BLEND_MODE {
            for (kind, is_cut) in [Kind::Image, Kind::FilteredImage, Kind::Layer]
                .into_iter()
                .flat_map(|kind| [(kind, false), (kind, true)])
            {
                let class = mode.coverage_class();
                let copies = !sources.draws_in_place(mode)
                    || (is_cut
                        && (class == CoverageClass::Saturating
                            || (sources == BlendSources::One
                                && class != CoverageClass::Absorbing)));
                let work = stage
                    .frame(|painter| {
                        let whole = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
                        painter.draw_rect(whole, &Paint::fill(Color::rgba(40, 90, 170, 200)));
                        if is_cut {
                            let clip = Rect::from_xywh(8.25, 8.25, 72.0, 80.0);
                            painter
                                .clip_rrect(RRect::from_rect_circular(clip, 4.0), Clip::AntiAlias);
                        }
                        let color = Color::rgba(200, 120, 60, 160);
                        draw(painter, kind, whole, color, mode);
                    })
                    .expect("the frame renders")
                    .work;
                assert_eq!(
                    work.texture_copies > 0,
                    copies,
                    "{sources:?} {mode:?} {kind:?}, cut {is_cut}: {work:?}"
                );
            }
        }
    }
}

/// Where a round clip leaves a part of a pixel, an image and a layer leave the rest of what is
/// under them and that part of their mode's result, under every mode.
///
/// Red-check: leave `coverage` out of `destination_weight` in `include/fragment_weighted.wgsl`.
/// ```diff
/// src/shaders/include/fragment_weighted.wgsl
/// -sources.destination_weight = vec4<f32>(1.0 - coverage) + coverage * weight;
/// +sources.destination_weight = weight;
/// ```
#[test]
fn a_clip_through_a_pixel_mixes_what_an_image_leaves_with_what_was_there() {
    let color = Color::rgba(200, 120, 60, 160);
    let under = Color::rgba(90, 170, 220, 200);
    let whole = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
    for (sources, mut stage) in stages() {
        let mut frame = |under: Color, kind, color, mode| {
            stage
                .frame(|painter| {
                    let paint = Paint::fill(under).with_blend_mode(BlendMode::Src);
                    painter.draw_rect(whole, &paint);
                    let clip = Rect::from_xywh(8.0, 8.0, 80.0, 80.0);
                    painter.clip_rrect(RRect::from_rect_circular(clip, 40.0), Clip::AntiAlias);
                    draw(painter, kind, whole, color, mode);
                })
                .expect("the frame renders")
                .pixels
        };
        // What the clip leaves of each pixel, by a white box over black.
        let shares = frame(Color::BLACK, Kind::Box, Color::WHITE, BlendMode::SrcOver);
        let is_cut = |&(x, y): &(u32, u32)| (40..216).contains(&pixel(&shares, x, y)[0]);
        let mut places: Vec<_> = (8..48)
            .flat_map(|y| (8..48).map(move |x| (x, y)))
            .filter(is_cut)
            .collect();
        assert!(places.len() >= 30, "{sources:?}: {}", places.len());
        // Outside the clip, and within it.
        places.extend([(2, 2), (48, 48)]);
        for &mode in EVERY_BLEND_MODE {
            // The layer, the clip's share and, on a device with one source, the copies each round once.
            // A mode that divides makes the rounding of what is under it larger.
            let tolerance = if sources.draws_in_place(mode) {
                3.0
            } else {
                5.0
            };
            let destination = premultiplied(under, 1.0);
            let inside = blend_by_formula(mode, premultiplied(color, 1.0), destination);
            for kind in [Kind::Image, Kind::FilteredImage, Kind::Layer] {
                let pixels = frame(under, kind, color, mode);
                for &(x, y) in &places {
                    let share = f32::from(pixel(&shares, x, y)[0]) / 255.0;
                    for (channel, got) in pixel(&pixels, x, y).into_iter().enumerate() {
                        let expected = 255.0
                            * (destination[channel] * (1.0 - share) + inside[channel] * share);
                        assert!(
                            (f32::from(got) - expected).abs() <= tolerance,
                            "{sources:?} {mode:?} {kind:?} at ({x}, {y}), channel {channel}: \
                             {got} where {expected}, the clip leaves {share}"
                        );
                    }
                }
            }
        }
    }
}

/// Operations of every kind and mode at random over each other, half of the frames under a
/// rounded clip, leave what `Color::blend` gives for them one after another. The sampled pixels
/// lie at least three pixels from every edge.
///
/// Red-check: let every run join an earlier one of its kind in `RunOrder::join`, those that read
/// what is beneath them included.
/// ```diff
/// src/record/run_order.rs
/// -let joins = joins(segment, &run.kind);
/// +let joins = true;
/// ```
#[test]
fn operations_of_every_mode_in_any_order_leave_what_color_blend_does() {
    const OPERATIONS: u32 = 10;
    // Each operation rounds its result to 8 bits, and none makes the error of what is under it
    // larger but for the modes that divide by it, which are not drawn here.
    const TOLERANCE: f32 = OPERATIONS as f32 / 2.0 + 1.0;
    let modes: Vec<BlendMode> = EVERY_BLEND_MODE
        .iter()
        .copied()
        .filter(|mode| {
            !matches!(
                mode,
                BlendMode::ColorDodge
                    | BlendMode::ColorBurn
                    | BlendMode::SoftLight
                    | BlendMode::Hue
                    | BlendMode::Saturation
                    | BlendMode::Color
                    | BlendMode::Luminosity
            )
        })
        .collect();
    for (sources, mut stage) in stages() {
        for seed in 1..=48 {
            let mut random = Numbers::new(seed);
            let clip = (seed % 2 == 0).then_some(Rect::from_xywh(8.25, 8.25, 72.0, 80.0));
            let operations: Vec<_> = (0..OPERATIONS)
                .map(|_| {
                    let mut cell = |bound: u32| f64::from(random.below(bound) * 8);
                    let area = Rect::from_xywh(cell(8), cell(8), 16.0 + cell(5), 16.0 + cell(5));
                    let mut channel = || random.below(256) as u8;
                    let color = Color::rgba(channel(), channel(), channel(), channel());
                    let kind = KINDS[random.below(KINDS.len() as u32) as usize];
                    let mode = modes[random.below(modes.len() as u32) as usize];
                    (kind, area, color, mode)
                })
                .collect();
            let pixels = stage
                .frame(|painter| {
                    if let Some(clip) = clip {
                        painter.clip_rrect(RRect::from_rect_circular(clip, 4.0), Clip::AntiAlias);
                    }
                    for &(kind, area, color, mode) in &operations {
                        draw(painter, kind, area, color, mode);
                    }
                })
                .expect("the frame renders")
                .pixels;
            for (x, y) in (0..144).map(|at| (at % 12 * 8 + 4, at / 12 * 8 + 4)) {
                let point = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                let mut expected = [0.0, 0.0, 0.0, 1.0];
                for &(kind, area, color, mode) in &operations {
                    let corner = area.top_left() + Vec2::new(8.0, 8.0);
                    let is_cut = matches!(kind, Kind::Path | Kind::GradientPath)
                        && point.x > corner.x
                        && point.y > corner.y;
                    if area.contains(point)
                        && !is_cut
                        && clip.is_none_or(|clip| clip.contains(point))
                    {
                        expected = blend_by_formula(mode, premultiplied(color, 1.0), expected);
                    }
                }
                let got = pixel(&pixels, x, y);
                assert!(
                    got.iter()
                        .zip(expected)
                        .all(|(got, expected)| (f32::from(*got) - expected * 255.0).abs()
                            <= TOLERANCE),
                    "{sources:?}, seed {seed}, ({x}, {y}): {got:?} where {:?} after {operations:#?}",
                    expected.map(|channel| channel * 255.0)
                );
            }
        }
    }
}

/// Only the draw whose edge must be mixed apart takes passes of its own: its neighbours in a run
/// of their kind under a smooth clip stay in the passes before and after it.
///
/// Red-check: answer `EdgeBlend::Folded` for every mode, and each neighbour is isolated.
/// ```diff
/// src/record/command_ir.rs
///  fn of(mode: BlendMode) -> Self {
/// +if true {
/// +return Self::Folded;
/// +}
/// ```
#[test]
fn a_draw_mixed_apart_takes_no_neighbour_into_passes_of_its_own() {
    for (sources, mut stage) in stages() {
        for kind in [Kind::Gradient, Kind::Mesh] {
            let mut passes = |neighbours: u32| {
                stage
                    .frame(|painter| {
                        let clip = Rect::from_xywh(4.25, 4.25, 88.0, 88.0);
                        painter.clip_rrect(RRect::from_rect_circular(clip, 9.0), Clip::AntiAlias);
                        let at = |index: u32| {
                            Rect::from_xywh(f64::from(index * 4), f64::from(index * 4), 24.0, 24.0)
                        };
                        let glass = Color::rgba(200, 120, 60, 160);
                        for index in 0..neighbours {
                            draw(painter, kind, at(index), glass, BlendMode::SrcOver);
                        }
                        draw(painter, kind, at(9), glass, BlendMode::Plus);
                        for index in 0..neighbours {
                            draw(painter, kind, at(10 + index), glass, BlendMode::SrcOver);
                        }
                    })
                    .expect("the frame renders")
                    .work
                    .render_passes
            };
            assert_eq!(passes(8), passes(1), "{sources:?} {kind:?}");
        }
    }
}

/// A mesh whose triangles lie over each other blends one after another under a mode drawn in
/// place, as it does under `SrcOver`.
#[test]
fn the_triangles_of_a_mesh_blend_one_after_another() {
    for (sources, mut stage) in stages() {
        for mode in [BlendMode::Screen, BlendMode::Multiply, BlendMode::Modulate] {
            if !sources.draws_in_place(mode) {
                continue;
            }
            let color = Color::rgba(200, 120, 60, 160);
            let under = Color::rgba(90, 170, 220, 255);
            let pixels = stage
                .frame(|painter| {
                    let whole = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
                    painter.draw_rect(whole, &Paint::fill(under));
                    let corners = vec![
                        Point::new(8.0, 8.0),
                        Point::new(88.0, 8.0),
                        Point::new(8.0, 88.0),
                    ];
                    painter.draw_vertices(
                        &mesh(corners, vec![0, 1, 2, 0, 1, 2]),
                        VertexBlendMode::Modulate,
                        &Paint::fill(color).with_blend_mode(mode),
                    );
                })
                .expect("the frame renders")
                .pixels;
            let source = premultiplied(color, 1.0);
            let once = blend_by_formula(mode, source, premultiplied(under, 1.0));
            let twice = blend_by_formula(mode, source, once);
            let got = pixel(&pixels, 24, 24);
            assert!(
                got.iter()
                    .zip(twice)
                    .all(|(got, twice)| (f32::from(*got) - twice * 255.0).abs() <= 2.0),
                "{sources:?} {mode:?}: {got:?} where {:?}",
                twice.map(|channel| channel * 255.0)
            );
        }
    }
}

/// A stroke that crosses itself blends once where it does, under a mode drawn in place.
///
/// Red-check: answer `SingleCoverage::NotNeeded` for an opaque `Multiply` stroke.
/// ```diff
/// src/record/batches.rs
/// -mode if mode == BlendMode::SrcOver || !blends.draws_in_place(mode) => {
/// +mode if mode == BlendMode::SrcOver || mode == BlendMode::Multiply || !blends.draws_in_place(mode) => {
/// ```
#[test]
fn a_stroke_that_crosses_itself_blends_once() {
    for (sources, mut stage) in stages() {
        for mode in [BlendMode::Screen, BlendMode::Multiply, BlendMode::Xor] {
            for alpha in [160, 255] {
                let color = Color::rgba(200, 120, 60, alpha);
                let under = Color::rgba(90, 170, 220, 255);
                let pixels = stage
                    .frame(|painter| {
                        let whole = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
                        painter.draw_rect(whole, &Paint::fill(under));
                        let mut cross = Path::new();
                        cross.move_to(Point::new(48.0, 8.0));
                        cross.line_to(Point::new(48.0, 88.0));
                        cross.line_to(Point::new(88.0, 88.0));
                        cross.line_to(Point::new(88.0, 48.0));
                        cross.line_to(Point::new(8.0, 48.0));
                        painter.draw_path(
                            &cross,
                            &Paint::stroke(color, 12.0)
                                .with_blend_mode(mode)
                                .with_shared_edges(true),
                        );
                    })
                    .expect("the frame renders")
                    .pixels;
                assert_eq!(
                    pixel(&pixels, 48, 48),
                    pixel(&pixels, 48, 24),
                    "{sources:?} {mode:?} alpha {alpha}"
                );
            }
        }
    }
}

/// Copies of a shape whose triangles stay on the GPU, one right after another and one past a
/// shape between them, are an operation each where each is mixed in passes of its own: a pixel
/// on the edge of the clip is cleared by as many of them.
///
/// Red-check: answer `false` in `is_mixed_alone`, and the first two are cleared as one.
/// ```diff
/// src/record/command_ir.rs
/// -EdgeBlend::of(mode) != EdgeBlend::Folded
/// +false
/// ```
#[test]
fn copies_of_a_shape_mixed_apart_are_an_operation_each() {
    let round = |x: f64| {
        let mut path = Path::new();
        for at in 0..300 {
            let angle = std::f64::consts::TAU * f64::from(at) / 300.0;
            let point = Point::new(x + 20.0 * angle.cos(), 48.0 + 20.0 * angle.sin());
            if at == 0 {
                path.move_to(point);
            } else {
                path.line_to(point);
            }
        }
        path.close();
        path
    };
    let (left, right) = (round(24.0), round(72.0));
    for (sources, mut stage) in stages() {
        let mut frame = |paths: &[&Path]| {
            stage
                .next_frame(|painter| {
                    let whole = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
                    painter.draw_rect(whole, &Paint::fill(Color::WHITE));
                    let clip = Rect::from_xywh(16.0, 16.0, 64.0, 64.0);
                    painter.clip_rrect(RRect::from_rect_circular(clip, 32.0), Clip::AntiAlias);
                    let clear = Paint::fill(Color::BLACK)
                        .with_blend_mode(BlendMode::Clear)
                        .with_shared_edges(true);
                    for path in paths {
                        painter.draw_path(path, &clear);
                    }
                })
                .expect("the frame renders")
                .pixels
        };
        // A shape's triangles stay on the GPU from its second frame on.
        frame(&[&left, &right]);
        frame(&[&left, &right]);
        let once = frame(&[&left]);
        let thrice = frame(&[&left, &left, &right, &left]);
        let mut cut = 0;
        for (x, y) in (36..60).flat_map(|y| (12..36).map(move |x| (x, y))) {
            let [once, ..] = pixel(&once, x, y);
            if (64..192).contains(&once) {
                cut += 1;
                let expected = 255.0 * (f32::from(once) / 255.0).powi(3);
                let [thrice, ..] = pixel(&thrice, x, y);
                assert!(
                    (f32::from(thrice) - expected).abs() <= 2.0,
                    "{sources:?}, ({x}, {y}): {once} after one, {thrice} after three"
                );
            }
        }
        assert!(cut >= 6, "{sources:?}: {cut} pixels on the clip's edge");
        assert_eq!(stage.resident_paths(), 2, "{sources:?}");
    }
}

/// A gradient over whole pixels leaves under every mode what the same one leaves inside a larger box
/// with an edge, also where it has no colour: past the ends of a decal, and outside the cone of two
/// circles. Under a mode that lays a mask, one with a colour everywhere takes no passes of its own.
///
/// Red-check: take a decal, or two circles apart, for a gradient with a colour everywhere.
///
/// ```diff
/// src/record/batches/gradients/geometry.rs
/// -is_spread && self.tile_mode != TileMode::Decal
/// +is_spread
/// ```
///
/// ```diff
/// src/record/batches/gradients/geometry.rs
/// -x == from_x && y == from_y && from_radius == 0.0
/// +(x, y, from_radius) == (x, y, from_radius) || from_x == from_y
/// ```
///
/// Red-check: forget the clip that cuts it.
///
/// ```diff
/// src/record/command_ir.rs
/// -run.is_cut_smoothly() || self.form != GradientForm::WholePixels
/// +self.form != GradientForm::WholePixels
/// ```
///
/// Red-check: draw the quad with an edge.
///
/// ```diff
/// src/record/batches/gradients/dispatch.rs
/// -has_no_edge,
/// -) else {
/// +false,
/// +) else {
/// ```
#[test]
fn a_gradient_over_whole_pixels_blends_as_inside_a_larger_box() {
    let area = Rect::from_xywh(16.0, 24.0, 56.0, 40.0);
    let ramp = || ColorRamp::from([Color::rgba(200, 120, 60, 230), Color::rgba(40, 90, 220, 20)]);
    let linear = |tile_mode| Shader::LinearGradient {
        from: Offset::new(30.0, 30.0),
        to: Offset::new(55.0, 40.0),
        ramp: ramp(),
        tile_mode,
    };
    let radial = |focal: Option<Offset<f64>>| Shader::RadialGradient {
        center: Offset::new(40.0, 44.0),
        radius: 12.0,
        ramp: ramp(),
        tile_mode: TileMode::Clamp,
        focal,
        focal_radius: None,
    };
    let sweep = Shader::SweepGradient {
        center: Offset::new(40.0, 44.0),
        ramp: ramp(),
        tile_mode: TileMode::Clamp,
        start_angle: 0.5,
        end_angle: 4.0,
    };
    let shaders = [
        ("linear", linear(TileMode::Clamp), true),
        ("mirrored", linear(TileMode::Mirror), true),
        ("decal", linear(TileMode::Decal), false),
        ("radial", radial(None), true),
        ("cone", radial(Some(Offset::new(66.0, 44.0))), false),
        ("sweep", sweep, true),
    ];
    for (sources, mut stage) in stages() {
        for (name, shader, is_spread) in &shaders {
            for (&mode, is_cut) in
                (EVERY_BLEND_MODE.iter()).flat_map(|mode| [(mode, false), (mode, true)])
            {
                let paint = || {
                    let white = Paint::fill(Color::WHITE).with_blend_mode(mode);
                    white.with_shader(shader.clone())
                };
                let mut frame = |is_inside: bool| {
                    let frame = stage.frame(|painter| {
                        let under = Rect::from_xywh(8.0, 8.0, 40.0, 80.0);
                        painter.draw_rect(under, &Paint::fill(Color::rgba(90, 170, 220, 200)));
                        if is_cut {
                            let cut = Rect::from_xywh(20.3, 28.3, 45.0, 30.0);
                            painter
                                .clip_rrect(RRect::from_rect_circular(cut, 9.0), Clip::AntiAlias);
                        }
                        if is_inside {
                            painter.clip_rect(area, Clip::HardEdge);
                            let larger = RRect::from_rect_circular(area.inflate(12.0, 12.0), 6.0);
                            painter.draw_rrect(larger, &paint());
                        } else {
                            painter.draw_rect(area, &paint());
                        }
                    });
                    frame.expect("the frame renders")
                };
                let (alone, inside) = (frame(false), frame(true));
                let at = format!("{sources:?} {name} {mode:?}, cut: {is_cut}");
                let farthest = (alone.pixels.iter())
                    .zip(&inside.pixels)
                    .map(|(alone, inside)| alone.abs_diff(*inside))
                    .max();
                assert!(farthest <= Some(1), "{at}: {farthest:?} levels");
                let is_mixed_apart = !lays_a_mask(mode) && sources.needs_portable(mode);
                let is_in_the_pass =
                    *is_spread && !is_cut && !is_mixed_apart && sources.draws_in_place(mode);
                if is_in_the_pass {
                    assert_eq!(alone.work.render_passes, 1, "{at}");
                }
            }
        }
    }
}

/// Gradients of one kind with an edge and without one stand beside each other under a mode of a mask, in
/// either order, and each is drawn over its own box.
///
/// Red-check: draw both by one call.
///
/// ```diff
/// src/record/command_ir.rs
/// -self.blend == next.blend && self.mesh().is_none() && self.form == next.form && is_plain
/// +self.blend == next.blend && self.mesh().is_none() && is_plain
/// ```
#[test]
fn gradients_with_an_edge_and_without_draw_beside_each_other() {
    let boxes: Vec<_> = (0..6)
        .map(|at| {
            (
                f64::from(at % 3) * 30.0 + 4.0,
                f64::from(at / 3) * 40.0 + 6.0,
            )
        })
        .map(|(left, top)| Rect::from_xywh(left, top, 24.0, 28.0))
        .collect();
    let ramp = [Color::rgba(200, 120, 60, 230), Color::rgba(40, 90, 220, 20)];
    for (sources, mut stage) in stages() {
        for mode in [BlendMode::Modulate, BlendMode::DstIn, BlendMode::SrcIn] {
            for rounded in [0, 1] {
                let mut frame = |shown: std::ops::Range<usize>| {
                    let frame = stage.frame(|painter| {
                        let page = Rect::from_xywh(0.0, 0.0, 96.0, 96.0);
                        painter.draw_rect(page, &Paint::fill(Color::rgb(90, 170, 220)));
                        for at in shown {
                            let area = boxes[at];
                            let shader = Shader::simple_linear(
                                Offset::new(area.left(), area.top()),
                                Offset::new(area.right(), area.bottom()),
                                ColorRamp::from(ramp),
                            );
                            let white = Paint::fill(Color::WHITE).with_blend_mode(mode);
                            let paint = white.with_shader(shader);
                            if at % 2 == rounded {
                                painter.draw_rrect(RRect::from_rect_circular(area, 7.0), &paint);
                            } else {
                                painter.draw_rect(area, &paint);
                            }
                        }
                    });
                    frame.expect("the frame renders").pixels
                };
                // Each box alone, and the page around them.
                let page = frame(0..0);
                let alone: Vec<_> = (0..6).map(|at| frame(at..at + 1)).collect();
                let together = frame(0..6);
                for (x, y) in (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))) {
                    let point = Point::new(f64::from(x) + 0.5, f64::from(y) + 0.5);
                    let shown = boxes.iter().position(|area| area.contains(point));
                    let expected = shown.map_or(&page, |at| &alone[at]);
                    assert_eq!(
                        pixel(&together, x, y),
                        pixel(expected, x, y),
                        "{sources:?} {mode:?} {rounded}, ({x}, {y}) of {shown:?}"
                    );
                }
            }
        }
    }
}
