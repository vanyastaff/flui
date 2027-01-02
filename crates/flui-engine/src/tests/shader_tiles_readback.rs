//! A path filled or stroked in an image or an application's program, drawn as the tiles of its
//! solid self (ADR-0555): the image of the rectangle under the coverage of the path, the `uv` of
//! the contour's box at every scale, every blend mode, and the tiles there in a frame that draws
//! its other fills from triangles.

use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_layer::{Layer, LayerTree, PictureLayer, Scene, TransformLayer};
use flui_painting::{
    Canvas,
    paint::{
        BlendMode, BlurStyle, FilterQuality, FragmentProgram, Image, ImageShader, MaskFilter,
        Paint, Path, PathFillType, Shader, TileMode,
    },
    styling::Color,
};

use super::{
    blend_oracle::coverage_correct,
    gradient_tiles_readback::{NEAR, star, stroke, worst},
    path_tiles_readback::{Bench, SIZE, polygon},
};
use crate::{painter::FramePainter, record::batches::FillRoute, shaders::ALL_BLEND_MODES};

/// An image of soft waves, a texel to a pixel of the target, repeated.
fn waves() -> Shader {
    let wave = |at: u32, turns: f64| {
        let turn = f64::from(at) / 64.0 * turns * std::f64::consts::TAU;
        (128.0 + 100.0 * turn.sin()) as u8
    };
    let texels: Vec<u8> = (0..64_u32 * 64)
        .flat_map(|at| {
            let (x, y) = (at % 64, at / 64);
            [wave(x, 1.0), wave(y, 1.0), wave(x + y, 1.0), 255]
        })
        .collect();
    Shader::image(
        ImageShader::from_image(
            Image::from_rgba8(64, 64, texels),
            TileMode::Repeat,
            TileMode::Repeat,
        )
        .with_filter_quality(FilterQuality::Low),
    )
}

/// A gradient across a slant, from black to white.
fn slanted() -> Shader {
    Shader::linear_gradient(
        Offset::new(20.0, 10.0),
        Offset::new(110.0, 100.0),
        [Color::BLACK, Color::WHITE],
        TileMode::Clamp,
    )
}

/// A program that shows its `uv`.
fn uv_program() -> Shader {
    let source = "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
        return vec4<f32>(uv, 0.25, 1.0);
    }";
    let program = FragmentProgram::try_new("uv", source, 0).expect("a valid program");
    Shader::fragment(program.shader())
}

/// A program and an image whose every fragment is `color`.
fn flat(color: Color) -> [(&'static str, Shader); 2] {
    let [r, g, b, a] = color.to_rgba_f32_array();
    let source = format!(
        "fn flui_fragment(_at: vec2<f32>, _uv: vec2<f32>) -> vec4<f32> {{
            return vec4<f32>({r:?}, {g:?}, {b:?}, {a:?});
        }}"
    );
    let program = FragmentProgram::try_new("flat", source, 0).expect("a valid program");
    let texels = color.to_rgba8().repeat(4);
    [
        ("program", Shader::fragment(program.shader())),
        (
            "image",
            Shader::image(ImageShader::from_image(
                Image::from_rgba8(2, 2, texels),
                TileMode::Clamp,
                TileMode::Clamp,
            )),
        ),
    ]
}

/// An image over a path is the image over a rectangle under the coverage of the path's solid
/// tiles, for a fill and a stroke, at rest, under a turn with an uneven scale and under one so
/// uneven that the tiles lean with the path, and no pass draws at four samples for it. A gradient
/// is too, which another shader takes back to the path's space.
#[test]
fn a_path_in_an_image_is_its_solid_self_in_the_image() {
    let Some(mut bench) = Bench::new("image tiles") else {
        return;
    };
    let star = star(64.0, 64.0);
    let mut rectangle = Path::new();
    rectangle.add_rect(Rect::from_ltrb(-400.0, -400.0, 500.0, 500.0));
    let placed = |painter: &mut FramePainter, uneven: f32, path: &Path, paint: &Paint| {
        painter.save();
        if uneven > 0.0 {
            painter.translate(Offset::new(70.8, 59.1));
            painter.scale(1.0, uneven);
            painter.rotate(0.7);
            painter.scale(1.2, 0.8);
            painter.translate(Offset::new(-64.0, -64.0));
        }
        painter.draw_path(path, paint);
        painter.restore();
    };
    for (uneven, shader) in [0.0, 1.0, 0.3, 2.6]
        .into_iter()
        .flat_map(|uneven| [(uneven, waves()), (uneven, slanted())])
    {
        let ink = Paint::fill(Color::WHITE).with_shader(shader.clone());
        let (_, ink) = bench.frame(|painter| placed(painter, uneven, &rectangle, &ink));
        for paint in [Paint::fill(Color::WHITE), stroke(7.0)] {
            let what = format!("{:?} under {uneven} in {shader:?}", paint.style);
            let (_, share) = bench.frame(|painter| placed(painter, uneven, &star, &paint));
            let shaded = paint.clone().with_shader(shader.clone());
            let (work, drawn) = bench.frame(|painter| placed(painter, uneven, &star, &shaded));
            assert_eq!(work.multisample_passes, 0, "{what}: {work:?}");
            let (worst, covered) = worst(&drawn, &ink, &share);
            assert!(covered > 500, "{what}: {covered} pixels");
            assert!(worst <= NEAR, "{what}: {worst} away");
        }
    }
}

/// The `uv` of a program spans the box of the contour, a stroke's width included, and clamps at
/// its sides: the same on both sides of the scale where a path takes tiles of another size, whose
/// box of the ink reaches another way past the contour.
#[test]
fn a_program_reads_the_box_of_the_contour_at_every_scale() {
    let Some(mut bench) = Bench::new("program tiles") else {
        return;
    };
    // A box with a hole: an outline no other route draws, whose sides are known.
    let framed = {
        let mut path = polygon(
            &[(5.0, 6.0), (45.0, 6.0), (45.0, 46.0), (5.0, 46.0)],
            PathFillType::EvenOdd,
        );
        path.move_to(Point::new(20.0, 20.0));
        path.line_to(Point::new(30.0, 20.0));
        path.line_to(Point::new(25.0, 30.0));
        path.close();
        path
    };
    // `x` takes this much of `y`: past 0.58 the tiles lean with the path.
    for (scale, lean) in [
        (0.9, 0.0),
        (1.0, 0.0),
        (1.9, 0.0),
        (2.1, 0.0),
        (0.9, 1.3),
        (1.0, -0.9),
    ] {
        for (paint, past) in [
            (Paint::fill(Color::WHITE), 0.0),
            (Paint::stroke(Color::WHITE, 6.0), 3.0),
        ] {
            let what = format!("{:?} at {scale} leaned by {lean}", paint.style);
            let mut draw = |paint: &Paint| {
                bench.frame(|painter| {
                    painter.save();
                    painter.scale(scale, scale);
                    painter.transform(&Matrix4::skew_2d(f64::from(lean).atan(), 0.0));
                    painter.draw_path(&framed, paint);
                    painter.restore();
                })
            };
            let (_, share) = draw(&paint);
            let (work, drawn) = draw(&paint.clone().with_shader(uv_program()));
            assert_eq!(work.multisample_passes, 0, "{what}: {work:?}");
            let place = |at: usize| (at as f32 + 0.5) / scale;
            let span =
                |place: f32, low: f32, high: f32| ((place - low) / (high - low)).clamp(0.0, 1.0);
            let side = SIZE as usize;
            let mut covered = 0;
            for (at, (drawn, share)) in drawn.iter().zip(&share).enumerate() {
                let share = f32::from(share[3]);
                covered += usize::from(share > 0.0);
                let (x, y) = (place(at % side), place(at / side));
                let uv = [
                    span(x - lean * y, 5.0 - past, 45.0 + past),
                    span(y, 6.0 - past, 46.0 + past),
                    0.25,
                    1.0,
                ];
                for (channel, value) in uv.into_iter().enumerate() {
                    let away = (f32::from(drawn[channel]) - value * share).abs();
                    let (x, y) = (at % side, at / side);
                    assert!(
                        away <= NEAR,
                        "{what}: channel {channel} of ({x}, {y}) is {away} away"
                    );
                }
            }
            assert!(covered > 500, "{what}: {covered} pixels");
        }
    }
}

/// Under every mode a path in an image or a program mixes what it is drawn on with the mode's
/// colour by the coverage of its solid tiles.
#[test]
fn a_shaded_path_blends_under_every_mode_by_the_coverage_of_its_tiles() {
    let Some(mut bench) = Bench::new("shader tiles under every mode") else {
        return;
    };
    let source = Color::rgba(0, 220, 40, 128);
    let star = star(64.0, 64.0);
    let (_, share) = bench.frame(|painter| painter.draw_path(&star, &Paint::fill(Color::WHITE)));
    let edges = share.iter().filter(|share| (1..255).contains(&share[3]));
    assert!(edges.count() > 200, "the star has edges");
    for (name, shader) in flat(source) {
        for below in [Color::rgb(200, 120, 60), Color::rgba(200, 120, 60, 150)] {
            for mode in ALL_BLEND_MODES {
                // What the mode makes where the path covers a pixel whole, which the target
                // stores before the coverage weighs it.
                let [over, under] = [1.0, 0.0].map(|share| {
                    coverage_correct(mode, source, below, share).map(|channel| channel.min(1.0))
                });
                let paint = Paint::fill(Color::WHITE)
                    .with_shader(shader.clone())
                    .with_blend_mode(mode);
                let everywhere = Rect::from_ltrb(0.0, 0.0, f64::from(SIZE), f64::from(SIZE));
                let backdrop = Paint::fill(below).with_blend_mode(BlendMode::Src);
                let (_, drawn) = bench.frame(|painter| {
                    painter.draw_rect(everywhere, &backdrop);
                    painter.draw_path(&star, &paint);
                });
                for (at, (drawn, share)) in drawn.iter().zip(&share).enumerate() {
                    let share = f32::from(share[3]) / 255.0;
                    let expected: [f32; 4] = std::array::from_fn(|channel| {
                        255.0 * (under[channel] + share * (over[channel] - under[channel]))
                    });
                    for channel in 0..4 {
                        let away = (f32::from(drawn[channel]) - expected[channel]).abs();
                        assert!(
                            away <= 3.0,
                            "{name}, {mode:?} over {below:?}: pixel {at}, covered {share}, is \
                             {drawn:?} and not {expected:?}",
                        );
                    }
                }
            }
        }
    }
}

/// The scene of one star in `paint` among a dense star of `points` corners in one colour.
fn beside_dense_stars(points: u32, paint: &Paint) -> Scene {
    let mut canvas = Canvas::new();
    let dense: Vec<(f64, f64)> = (0..points)
        .map(|corner| {
            let angle = f64::from(corner) * std::f64::consts::TAU / f64::from(points);
            let radius = if corner % 2 == 0 { 12.0 } else { 7.0 };
            (14.0 + radius * angle.cos(), 14.0 + radius * angle.sin())
        })
        .collect();
    let solid = Paint::fill(Color::rgb(30, 30, 30));
    canvas.draw_path(&polygon(&dense, PathFillType::NonZero), &solid);
    canvas.draw_path(&star(70.0, 70.0), paint);
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
    Scene::new(tree)
}

/// Draws `scene` through the recordings kept between frames, and answers how many of them it
/// took up.
fn kept_frame(bench: &mut Bench, scene: &Scene, route: FillRoute) -> (usize, Vec<[u8; 4]>) {
    let mut hits = 0;
    let (_, pixels) = bench.frame(|painter| {
        painter.follow_fills(Some(route));
        let mut dispatcher = crate::layers::dispatcher::LayerDispatcher::new(painter);
        hits = crate::layers::recorder::record_scene(
            scene.version(),
            None,
            crate::record::cache::CachePolicy::Enabled,
            &mut dispatcher,
        )
        .expect("scene records")
        .recording_cache_hits;
    });
    (hits as usize, pixels)
}

/// A frame that draws its solid fills from triangles still draws a shaded path by its tiles, and cuts
/// the mask of a blurred one from them, in the first frame that sees it too, whose tiles are on no
/// page yet.
///
/// Red-check: prepare the tile pages under `FillRoute::Tiles` alone (`FramePainter`).
/// ```diff
/// src/painter.rs
/// -                        uploaded = paths
/// -                            .prepare_tiles_at(slot, generation, &mut uploads, sheet_layout)
/// -                            .map(|bytes| total + bytes);
/// +                        uploaded = Ok(total);
/// ```
#[test]
fn a_shaded_or_a_blurred_path_has_its_tiles_in_a_frame_of_triangles() {
    let solid = Paint::fill(Color::WHITE);
    let soft = MaskFilter::blur(BlurStyle::Normal, 1.5).expect("a blur");
    let paints = [
        ("image", solid.clone().with_shader(waves())),
        ("program", solid.clone().with_shader(uv_program())),
        ("blur", solid.with_mask_filter(soft)),
    ];
    for (name, paint) in paints {
        let Some(mut bench) = Bench::new("shader tiles beside triangles") else {
            return;
        };
        let scene = beside_dense_stars(200, &paint);
        let (_, expected) = kept_frame(&mut bench, &scene, FillRoute::Tiles);
        let Some(mut bench) = Bench::new("shader tiles beside triangles") else {
            return;
        };
        for frame in 0..3 {
            let (_, drawn) = kept_frame(&mut bench, &scene, FillRoute::Triangles);
            assert_eq!(bench.painter.fills_drawn(), FillRoute::Triangles);
            let side = SIZE as usize;
            for (at, (drawn, expected)) in drawn.iter().zip(&expected).enumerate() {
                let (x, y) = (at % side, at / side);
                if x > 28 || y > 28 {
                    assert_eq!(drawn, expected, "{name}, frame {frame}: ({x}, {y})");
                }
            }
        }
    }
}

/// A frame that draws its solid fills from triangles uploads the tiles of its shaded path and
/// leaves those of the others where they wait: beside a dense star it costs what the two cost
/// apart.
///
/// Red-check: prepare every staged tile under `FillRoute::Triangles` (`FramePainter`).
/// ```diff
/// src/painter.rs
/// -                let mut uploaded = Ok(0);
/// +                let mut uploaded = paths.prepare_tiles(&mut uploads, sheet_layout);
/// ```
#[test]
fn a_frame_of_triangles_uploads_the_tiles_of_its_shaded_paths_alone() {
    let points: Vec<(f64, f64)> = (0..400)
        .map(|corner| {
            let angle = f64::from(corner) * std::f64::consts::TAU / 400.0;
            let radius = if corner % 2 == 0 { 12.0 } else { 7.0 };
            (14.0 + radius * angle.cos(), 14.0 + radius * angle.sin())
        })
        .collect();
    let dense = polygon(&points, PathFillType::NonZero);
    let uploaded = |solid: bool, shaded: bool, route: FillRoute| {
        let mut bench = Bench::new("tiles a frame of triangles uploads")?;
        let (work, _) = bench.frame(|painter| {
            painter.follow_fills(Some(route));
            if solid {
                painter.draw_path(&dense, &Paint::fill(Color::rgb(30, 30, 30)));
            }
            if shaded {
                let paint = Paint::fill(Color::WHITE).with_shader(uv_program());
                painter.draw_path(&star(70.0, 70.0), &paint);
            }
        });
        Some(work.uploaded_bytes)
    };
    let of = |solid, shaded| uploaded(solid, shaded, FillRoute::Triangles);
    let (Some(solid), Some(shaded), Some(both)) =
        (of(true, false), of(false, true), of(true, true))
    else {
        return;
    };
    let tiles = uploaded(true, false, FillRoute::Tiles).expect("a device is there");
    assert!(tiles > 2 * solid, "the star is dense: {tiles} and {solid}");
    assert!(both <= solid + shaded, "{both} of {solid} and {shaded}");
}

/// The pixels a shaded path may change are those its solid self may, under a turn with an uneven
/// scale too: the damage of a frame and the order of its draws are read from this box.
///
/// Red-check: grow the box of `ShaderFillGeometry::Tiles` by nothing in
/// `DrawSegment::visit_shader_fill_box`.
/// ```diff
/// src/record/ink.rs
/// -                let grown = MAX_HALF_BOX * placed.unit * placed.lean.reach();
/// +                let grown = 0.0 * placed.unit;
/// ```
#[test]
fn the_ink_of_a_shaded_path_is_that_of_its_solid_self() {
    let Some(mut bench) = Bench::new("ink of shader tiles") else {
        return;
    };
    let mut ink = |paint: &Paint| {
        let painter = &mut bench.painter;
        painter.begin_frame().expect("the frame begins");
        painter.save();
        painter.translate(Offset::new(70.8, 59.1));
        painter.rotate(0.7);
        painter.scale(1.2, 0.8);
        painter.draw_path(&star(0.0, 0.0), paint);
        painter.restore();
        let boxes = painter.drawn_ink();
        painter.finish_frame();
        boxes
    };
    for paint in [Paint::fill(Color::WHITE), stroke(7.0)] {
        let solid = ink(&paint);
        let shaded = ink(&paint.clone().with_shader(waves()));
        assert_eq!((solid.len(), shaded.len()), (1, 1), "{:?}", paint.style);
        for (solid, shaded) in solid[0].into_iter().zip(shaded[0]) {
            assert!((solid - shaded).abs() < 0.01, "{solid} and {shaded}");
        }
    }
}

/// Tiles that lean with a shaded path reach further past its contour along the path's own axes, and
/// the box of its ink holds every pixel they colour.
///
/// Red-check: leave out how far a leaned pixel reaches.
/// ```diff
/// src/record/ink.rs
/// -                let grown = MAX_HALF_BOX * placed.unit * placed.lean.reach();
/// +                let grown = MAX_HALF_BOX * placed.unit;
/// ```
#[test]
fn the_ink_of_a_leaned_path_holds_its_pixels() {
    let Some(mut bench) = Bench::new("ink of leaned shader tiles") else {
        return;
    };
    let paint = Paint::fill(Color::WHITE).with_shader(uv_program());
    // Axes of nearly one length, 50 degrees apart, at a scale whose pixels are three quarters of a
    // tile unit: at two corners of the square both axes of a pixel's box count.
    let (sin, cos) = 50.0_f64.to_radians().sin_cos();
    let axes = [
        [1.32, 0.0, 1.333 * cos, 1.333 * sin],
        [1.32, 0.0, -1.333 * cos, 1.333 * sin],
        [1.333 * sin, 1.333 * cos, 0.0, 1.32],
    ];
    for ([xx, xy, yx, yy], place) in axes
        .into_iter()
        .flat_map(|axes| (0..16).map(move |place| (axes, f64::from(place) / 16.0)))
    {
        let mut boxes = Vec::new();
        let (_, pixels) = bench.frame(|painter| {
            painter.save();
            painter.translate(Offset::new(64.0 + place, 64.0 - place));
            painter.transform(&Matrix4::new(
                xx, xy, 0.0, 0.0, yx, yy, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ));
            let side = 20.0 + place;
            let square = [(-side, -side), (side, -side), (side, side), (-side, side)];
            let mut square = polygon(&square, PathFillType::EvenOdd);
            square.move_to(Point::new(0.0, 0.0));
            square.line_to(Point::new(2.0, 0.0));
            square.line_to(Point::new(1.0, 2.0));
            square.close();
            painter.draw_path(&square, &paint);
            painter.restore();
            boxes = painter.drawn_ink();
        });
        let [left, top, right, bottom] = boxes[0];
        let side = SIZE as usize;
        for (at, _) in pixels.iter().enumerate().filter(|(_, pixel)| pixel[3] > 0) {
            let (x, y) = ((at % side) as f32 + 0.5, (at / side) as f32 + 0.5);
            assert!(
                (left..=right).contains(&x) && (top..=bottom).contains(&y),
                "({x}, {y}) is past {:?} under {xx}, {xy}, {yx}, {yy} at {place}",
                boxes[0]
            );
        }
    }
}

/// A recording kept between frames names the tiles of its shaded path: once the path cache let
/// them go it is recorded again, and draws what it drew.
///
/// Red-check: leave the shader fills out of `ChunkRecording::path_placements`.
/// ```diff
/// src/record/cache/capture.rs
/// -            .chain(tiled)
/// ```
#[test]
fn a_kept_recording_of_a_shaded_path_is_recorded_again_once_its_tiles_are_gone() {
    use crate::resources::memory::{DrawTick, MemoryClass, MemoryHolder as _};
    let Some(mut bench) = Bench::new("kept shader tiles") else {
        return;
    };
    let mut canvas = Canvas::new();
    canvas.draw_path(
        &star(64.0, 64.0),
        &Paint::fill(Color::WHITE).with_shader(waves()),
    );
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
    let scene = Scene::new(tree);

    let mut kept = 0;
    let mut before = Vec::new();
    for _ in 0..4 {
        (kept, before) = kept_frame(&mut bench, &scene, FillRoute::Tiles);
    }
    assert!(kept > 0, "the recording is kept");
    let cache = &mut bench.painter.batcher.path_cache;
    let _ = cache.evict_oldest(MemoryClass::Cache, DrawTick::from_count(u64::MAX), u64::MAX);
    assert!(cache.is_empty());
    let (kept, after) = kept_frame(&mut bench, &scene, FillRoute::Tiles);
    assert_eq!(kept, 0, "a recording of tiles that are gone is no use");
    assert!(before == after, "the path is drawn as before");
}

/// A paint without anti-aliasing asks for whole pixels, in an image and a program too: every pixel
/// of its fill and its stroke is the shader's colour or untouched.
#[test]
fn a_path_without_anti_aliasing_keeps_whole_pixels_in_a_shader() {
    let Some(mut bench) = Bench::new("aliased shader paths") else {
        return;
    };
    let color = Color::rgb(20, 200, 90);
    for (name, shader) in flat(color) {
        for paint in [Paint::fill(Color::WHITE), stroke(7.0)] {
            let what = format!("{name}, {:?}", paint.style);
            let paint = paint.with_shader(shader.clone()).with_anti_alias(false);
            let (_, drawn) = bench.frame(|painter| painter.draw_path(&star(64.0, 64.0), &paint));
            let [r, g, b, a] = color.to_rgba8();
            let covered = drawn.iter().filter(|pixel| pixel[3] != 0);
            let mut pixels = 0;
            for pixel in covered {
                assert_eq!(*pixel, [r, g, b, a], "{what}");
                pixels += 1;
            }
            assert!(pixels > 1500, "{what}: {pixels} pixels");
        }
    }
}

/// Switching between incompatible `ShaderFill` pipeline layouts inside one
/// `DrawRun::ShaderFill` must rebind group 1 (after a `Pen`/area draw whose
/// layout has no group 1) and group 3 (`SHEET_GROUP`, after a non-tile fill or
/// a switch between `Image` and `Program` tile fills).
#[test]
fn mixed_shader_fills_rebind_incompatible_texture_and_tile_sheet_groups() {
    let Some(mut bench) = Bench::new("mixed shader fills") else {
        return;
    };
    let image_shader = waves();
    let program_shader = uv_program();
    let image_paint = Paint::fill(Color::WHITE).with_shader(image_shader);
    let program_paint = Paint::fill(Color::WHITE).with_shader(program_shader);

    let mut area_builder = flui_painting::AreaMesh::builder();
    area_builder
        .area(&[vec![[56.0, 56.0], [72.0, 56.0], [72.0, 72.0], [56.0, 72.0]]])
        .expect("a square area");
    let area = area_builder.finish();

    let shape = star(32.0, 32.0);

    // 1) Image(Box) -> Area (no group 1) -> Image(Box) sharing the same group 1 bind group.
    let (_, box_after_area) = bench.frame(|painter| {
        painter.draw_rect(Rect::from_xywh(4.0, 4.0, 24.0, 24.0), &image_paint);
        painter.draw_area_mesh(&area, Color::BLUE);
        painter.draw_rect(Rect::from_xywh(96.0, 4.0, 24.0, 24.0), &image_paint);
    });
    let left_box = box_after_area[(16 * SIZE + 16) as usize];
    let right_box = box_after_area[(16 * SIZE + 108) as usize];
    assert_ne!(left_box[3], 0, "left image box must draw");
    assert_ne!(right_box[3], 0, "right image box after area must draw");

    // 2) Image(Tiles) -> Image(Box) (no group 3) -> Image(Tiles) sharing the same tile pages,
    //    and Image(Tiles) -> Program(Tiles) sharing the same tile pages.
    let (_, tiles_mixed) = bench.frame(|painter| {
        painter.draw_path(&shape, &image_paint);
        painter.draw_rect(Rect::from_xywh(4.0, 96.0, 20.0, 20.0), &image_paint);
        painter.save();
        painter.translate(Offset::new(64.0, 0.0));
        painter.draw_path(&shape, &image_paint);
        painter.restore();
        painter.save();
        painter.translate(Offset::new(64.0, 64.0));
        painter.draw_path(&shape, &program_paint);
        painter.restore();
    });
    let first_star = tiles_mixed[(32 * SIZE + 32) as usize];
    let second_star = tiles_mixed[(32 * SIZE + 96) as usize];
    let program_star = tiles_mixed[(96 * SIZE + 96) as usize];
    assert_ne!(first_star[3], 0, "first tiled image star must draw");
    assert_ne!(second_star[3], 0, "tiled image star after box must draw");
    assert_ne!(
        program_star[3], 0,
        "tiled program star after tiled image star must draw"
    );
}
