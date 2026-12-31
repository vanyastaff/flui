//! The renderer of a test's window ([`WindowRenderer`]): the image it keeps, held against the
//! same version drawn by a renderer that has kept nothing.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use flui_foundation::RasterCounters;
use flui_foundation::geometry::RRect;
use flui_layer::testing::{Present, WindowFrame};
use flui_layer::{FullReason, SceneBackground, SceneBuilder, TextureUpdates};
use flui_painting::{
    FontCollection,
    paint::{
        FilterLength, FilterQuality, FragmentProgram, FragmentShader, Image, ImageFilter,
        ImageShader, PathFillType, Shader, TextureId, TileMode,
    },
    styling::OpaqueColor,
    typography::{TextSpan, TextStyle},
};

use super::*;
use crate::testing::{WindowRenderer, WindowRenderers};
use crate::tests::path_tiles_readback::polygon;
use crate::tests::support::{
    INJECTED_AT_EVENT, PanicAtEvent, is_gpu_required, renderer_or_skip, resolve_unavailable_gpu,
    shaped_paragraph,
};

const WHOLE: DamageRegion = DamageRegion::Full(FullReason::FirstFrame);

/// Renderers of windows, or `None` on a host with no usable GPU.
fn renderers_or_skip() -> Option<WindowRenderers> {
    match pollster::block_on(WindowRenderers::try_new()) {
        Ok(renderers) => Some(renderers),
        Err(error) => {
            resolve_unavailable_gpu(&error.to_string(), is_gpu_required());
            None
        }
    }
}

fn open(renderers: &WindowRenderers) -> WindowRenderer {
    renderers.open((SIDE, SIDE)).expect("a window's renderer")
}

/// Presents `version` with `textures`.
fn present_with(
    renderer: &mut WindowRenderer,
    version: &SceneVersion,
    damage: DamageRegion,
    textures: &TextureUpdates,
) -> RasterCounters {
    renderer
        .present(WindowFrame::new(version, damage, textures))
        .expect("the frame draws")
}

fn present(
    renderer: &mut WindowRenderer,
    version: &SceneVersion,
    damage: DamageRegion,
) -> RasterCounters {
    present_with(renderer, version, damage, &TextureUpdates::default())
}

fn kept(renderer: &WindowRenderer) -> Vec<u8> {
    let image = renderer.kept().expect("the image reads back");
    assert_eq!((image.width, image.height), (SIDE, SIDE));
    image.rgba
}

/// `version` drawn whole by a renderer opened for it.
fn cold(renderers: &WindowRenderers, version: &SceneVersion) -> Vec<u8> {
    let mut opened = open(renderers);
    present(&mut opened, version, WHOLE);
    kept(&opened)
}

/// Over frames that recolour, move, change nothing and change the background, the image a window's
/// renderer keeps is the version drawn whole: by a renderer of its own kind that kept nothing, and
/// by the headless renderer a golden is drawn with.
///
/// Red-check: clear the image of a window to nothing, as a standing image is.
/// ```diff
/// src/gpu_context/standing.rs
/// - StandingUse::TestWindow => ClearColor::offscreen(scene.background()),
/// + StandingUse::TestWindow => ClearColor::NOTHING,
/// ```
/// Red-check: draw no frame whose damage is a region.
/// ```diff
/// src/testing/window_renderer.rs
/// + if matches!(frame.damage, DamageRegion::Region(_)) {
/// +     return Ok((RasterCounters::default(), None));
/// + }
///   let scene = Scene::from_version(frame.version.clone());
/// ```
#[test]
fn a_window_s_renderer_draws_what_a_cold_one_draws() {
    let (Some(renderers), Some(headless)) = (renderers_or_skip(), renderer_or_skip()) else {
        return;
    };
    let mut window = open(&renderers);
    let mut row = Row::new([Color::RED; 4]);
    let mut frames = vec![(row.version(), WHOLE)];
    for color in [Color::BLUE, Color::GREEN, Color::BLUE] {
        let damage = row.recolor(2, color);
        frames.push((row.version(), damage));
    }
    let damage = row.place(1, 100.0);
    assert!(matches!(damage, DamageRegion::Region(_)), "{damage:?}");
    frames.push((row.version(), damage));
    frames.push((row.version(), DamageRegion::Unchanged));
    let mut writer = row.owner.writer();
    writer.set_background(SceneBackground::for_window(OpaqueColor::BLACK, false));
    row.owner.apply(SURFACE).expect("a background applies");
    frames.push((row.version(), row.owner.patch_damage()));

    for (step, (version, damage)) in frames.iter().enumerate() {
        present(&mut window, version, *damage);
        let image = kept(&window);
        assert!(
            image == cold(&renderers, version),
            "frame {step}: not the image of a renderer that kept nothing"
        );
        let golden = headless
            .render_scene(&Scene::from_version(version.clone()), (SIDE, SIDE))
            .expect("a capture");
        assert!(image == golden, "frame {step}: not the image of a golden");
    }
    assert_eq!(px(&kept(&window), 120, 120), [0, 0, 0, 255]);
}

/// A damage that misses what changed leaves the old pixels in the image kept, and the version
/// drawn from nothing shows them for what they are.
///
/// Red-check: draw every frame of a window's renderer whole.
/// ```diff
/// src/testing/window_renderer.rs
/// - let (mut counters, mut printed) = self.draw(&scene, frame.damage, prints)?;
/// + let whole = DamageRegion::Full(flui_layer::FullReason::FirstFrame);
/// + let (mut counters, mut printed) = self.draw(&scene, whole, prints)?;
/// ```
#[test]
fn a_stale_kept_image_parts_from_the_cold_frame() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let mut window = open(&renderers);
    let mut row = Row::new([Color::RED; 4]);
    present(&mut window, &row.version(), WHOLE);
    let missed = row.recolor(0, Color::BLUE);
    assert!(matches!(missed, DamageRegion::Region(_)), "{missed:?}");
    let told = row.recolor(3, Color::BLUE);
    present(&mut window, &row.version(), told);

    let (image, whole) = (kept(&window), cold(&renderers, &row.version()));
    let colours = |pixels: &[u8]| [0, 3].map(|index| px(pixels, centre(index).0, centre(index).1));
    assert_eq!(colours(&image), [RED, BLUE]);
    assert_eq!(colours(&whole), [BLUE, BLUE]);
}

/// Partial frames that fill a scene with dense paths leave the edges a whole frame draws: a
/// window's fills are tiles however many they are, where a golden's of such a scene are
/// triangles.
///
/// Red-check: let a window's image choose how its fills are drawn, and the cold frame draws
/// triangles where the partial one followed the tiles of the first.
/// ```diff
/// src/gpu_context/standing.rs
/// - StandingUse::TestWindow => FrameProtocol::shown_itself()
/// -     .with_fills(crate::record::batches::FillRoute::Tiles),
/// + StandingUse::TestWindow => FrameProtocol::shown_itself(),
/// ```
#[test]
fn an_image_does_not_depend_on_how_its_fills_were_first_drawn() {
    let (Some(renderers), Some(headless)) = (renderers_or_skip(), renderer_or_skip()) else {
        return;
    };
    let mut window = open(&renderers);
    let mut row = Row::new([Color::RED; 4]);
    present(&mut window, &row.version(), WHOLE);

    let mut canvas = Canvas::new();
    for copy in 0..400_u32 {
        let corners: Vec<(f64, f64)> = (0..120_u32)
            .map(|corner| {
                let angle = f64::from(corner) * std::f64::consts::PI / 60.0;
                let radius = if corner % 2 == 0 { 7.0 } else { 4.0 };
                let (x, y) = (f64::from(copy % 20), f64::from(copy / 20));
                (
                    8.0 + x + radius * angle.cos(),
                    8.0 + y + radius * angle.sin(),
                )
            })
            .collect();
        canvas.draw_path(
            &polygon(&corners, PathFillType::NonZero),
            &Paint::fill(Color::rgba(40, 200, 90, 30)),
        );
    }
    let mut writer = row.owner.writer();
    publish_drawn(&mut writer, row.boxes[1], 1, canvas.finish());
    row.owner.apply(SURFACE).expect("the fills apply");
    let damage = row.owner.patch_damage();
    assert!(matches!(damage, DamageRegion::Region(_)), "{damage:?}");
    present(&mut window, &row.version(), damage);

    let image = kept(&window);
    assert!(image == cold(&renderers, &row.version()));
    let golden = headless
        .render_scene(&Scene::from_version(row.version()), (SIDE, SIDE))
        .expect("a capture");
    assert!(image != golden, "precondition: so many fills are triangles");
}

/// What a frame did is what the frame path of a window slot counts for it, frame by frame: the
/// nodes walked, the chunks recorded and replayed, the passes of a region. A frame of nothing new
/// did nothing.
///
/// Red-check: answer a window's frame with `RasterCounters::default()`.
/// ```diff
/// src/testing/window_renderer.rs
/// - let (counters, _) = self.drawn_or_refused(frame, false)?;
/// - Ok(counters)
/// + self.drawn_or_refused(frame, false)?;
/// + Ok(RasterCounters::default())
/// ```
#[test]
fn present_counts_what_the_capture_counted() {
    let (Some(renderers), Some(headless)) = (renderers_or_skip(), renderer_or_skip()) else {
        return;
    };
    let mut window = open(&renderers);
    let mut capture = headless.retained_capture((SIDE, SIDE)).expect("capture");
    capture.require_intermediate();
    let work = |counters: &RasterCounters| {
        [
            counters.nodes_entered,
            counters.cull_tests,
            counters.chunks_recorded,
            counters.recording_cache_hits,
            counters.region_passes,
        ]
    };
    let mut row = Row::new([Color::RED; 4]);
    let mut damage = WHOLE;
    let mut replayed = 0;
    for index in [0, 1, 0, 1, 0, 1] {
        let counters = present(&mut window, &row.version(), damage);
        apply(&mut capture, damage);
        capture
            .render_scene(&Scene::from_version(row.version()))
            .expect("the capture draws");
        assert_eq!(work(&counters), work(&capture.counters()), "box {index}");
        assert_ne!(counters.nodes_entered, 0);
        replayed += counters.recording_cache_hits;
        damage = if index == 0 {
            row.recolor(index, Color::BLUE)
        } else {
            WHOLE
        };
    }
    assert_ne!(replayed, 0, "a recording kept is replayed");
    let idle = present(&mut window, &row.version(), DamageRegion::Unchanged);
    assert_eq!(work(&idle), [0; 5]);
}

/// A renderer opened beside a window's on the same device draws, reads back and goes, and the
/// window's keeps its image and its recordings.
///
/// A renderer that shared the window's slot would draw over the image the window keeps.
#[test]
fn a_cold_draw_leaves_the_window_s_renderer_alone() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let mut window = open(&renderers);
    let mut alone = open(&renderers);
    let row = Row::new([Color::RED; 4]);
    let other = Row::new([Color::GREEN; 4]);
    for _ in 0..=DRAWS_TO_ADMIT {
        present(&mut window, &row.version(), WHOLE);
        present(&mut alone, &row.version(), WHOLE);
    }
    let image = kept(&window);
    assert!(cold(&renderers, &other.version()) != image);
    assert!(kept(&window) == image, "the image kept is the window's");

    let beside = present(&mut window, &row.version(), WHOLE);
    let undisturbed = present(&mut alone, &row.version(), WHOLE);
    assert_ne!(beside.recording_cache_hits, 0);
    assert_eq!(
        (beside.recording_cache_hits, beside.chunks_recorded),
        (
            undisturbed.recording_cache_hits,
            undisturbed.chunks_recorded
        )
    );
}

/// A version of one list drawing `texture`.
fn texture_version(texture: TextureId) -> SceneVersion {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut canvas = Canvas::new();
    canvas.draw_texture(
        texture,
        Rect::from_xywh(0.0, 0.0, 32.0, 32.0),
        None,
        FilterQuality::None,
        1.0,
    );
    let version = writer.next_content_version().expect("a content version");
    let mut content = BoundaryContent::builder();
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(2),
        0,
        version,
        canvas.finish(),
    )));
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(content.finish()),
    });
    owner.apply(SURFACE).expect("the scene applies");
    owner.current().clone()
}

/// The images of a frame's external textures are drawn by it, and a later image replaces one.
///
/// Red-check: apply no textures in `present`.
/// ```diff
/// src/testing/window_renderer.rs
/// - if !frame.textures.is_empty() {
/// -     RasterBackend::apply_textures(&mut self.context, self.slot, frame.textures.clone())?;
/// - }
/// ```
#[test]
fn a_frame_draws_the_newest_image_of_a_texture() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let texture = TextureId::new(7);
    let version = texture_version(texture);
    let mut window = open(&renderers);
    for colour in [BLUE, GREEN] {
        let image = Image::from_rgba8(1, 1, colour.to_vec());
        let textures = TextureUpdates::from_frames(vec![(texture, image)]);
        present_with(&mut window, &version, WHOLE, &textures);
        assert_eq!(px(&kept(&window), 16, 16), colour);
    }
}

/// A frame the engine drew without a list that panicked is refused, with the panic's words, each
/// time it is presented; the renderer keeps no image of it and draws the next one whole, with
/// the textures it had.
///
/// Red-check: leave the panic of a list left out untaken in `present`.
/// ```diff
/// src/testing/window_renderer.rs
/// - let panic = self.context.take_left_out_panic(self.slot);
/// + let panic: Option<CaughtPanic> = None;
/// ```
/// Red-check: keep the slot of a refused frame, and the renderer keeps an image without the list.
/// ```diff
/// src/testing/window_renderer.rs
/// - self.start_over();
///   Err(refused)
/// ```
#[test]
fn a_list_left_out_for_its_panic_refuses_the_frame() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let mut window = open(&renderers);
    let texture = TextureId::new(7);
    let textures =
        TextureUpdates::from_frames(vec![(texture, Image::from_rgba8(1, 1, GREEN.to_vec()))]);
    let textured = texture_version(texture);
    present_with(&mut window, &textured, WHOLE, &textures);

    let nobody_s = texture_version(TextureId::new(99_999));
    let panics = Arc::new(AtomicUsize::new(0));
    let subscriber = PanicAtEvent::each(
        "a recording scope left out for its own fault",
        Arc::clone(&panics),
    );
    tracing::subscriber::with_default(subscriber, || {
        for time in ["first", "second"] {
            let refused = window
                .present(WindowFrame::new(
                    &nobody_s,
                    WHOLE,
                    &TextureUpdates::default(),
                ))
                .expect_err("a frame without its list")
                .to_string();
            assert!(refused.contains(INJECTED_AT_EVENT), "{time}: {refused}");
            assert!(window.kept().is_err(), "{time}");
        }
    });

    present(&mut window, &textured, DamageRegion::Unchanged);
    assert_eq!(px(&kept(&window), 16, 16), GREEN);
}

/// Before its first frame a renderer has no image, and a window of no size has no renderer.
#[test]
fn a_renderer_that_drew_nothing_keeps_no_image() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    assert!(open(&renderers).kept().is_err());
    let refused = renderers.open((0, SIDE)).expect_err("no width");
    assert!(
        matches!(refused, crate::Error::InvalidTargetSize { width: 0, .. }),
        "{refused:?}"
    );
}

/// A frame that unwound out of `present`, since the subscriber told of its panic panicked too,
/// costs the next frame nothing.
///
/// Red-check: take the panic held at the start of `present` away, and the next frame is refused
/// for it.
/// ```diff
/// src/testing/window_renderer.rs
/// - if self.context.take_left_out_panic(self.slot).is_some() {
/// -     // Of a frame that unwound out of this call: a subscriber told of it panicked too.
/// -     self.start_over();
/// - }
/// ```
#[test]
fn a_frame_that_unwound_is_not_the_next_one_s_refusal() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let mut window = open(&renderers);
    let nobody_s = texture_version(TextureId::new(99_999));
    let panics = Arc::new(AtomicUsize::new(0));
    // Said of the scope left out, then of the entry its panic keeps out of later frames.
    let subscriber = PanicAtEvent::each("recording ", Arc::clone(&panics));
    let unwound = tracing::subscriber::with_default(subscriber, || {
        flui_foundation::panic::catch(|| {
            window
                .present(WindowFrame::new(
                    &nobody_s,
                    WHOLE,
                    &TextureUpdates::default(),
                ))
                .is_ok()
        })
    });
    assert!(unwound.is_err(), "precondition: the frame unwound");
    assert_eq!(panics.load(Ordering::Relaxed), 2);

    let version = Row::new([Color::GREEN; 4]).version();
    present(&mut window, &version, DamageRegion::Unchanged);
    assert_eq!(kept(&window), cold(&renderers, &version));
}

/// Letters, an image, a path, a gradient, a rounded box, a clip, a group and a blur, whose words,
/// colour and corners are its own.
fn page(fonts: &FontCollection, words: &str, color: Color, corners: usize) -> Scene {
    let mut canvas = Canvas::new();
    let words = TextSpan::new(words).with_style(TextStyle::new().with_font_size(12.0));
    let words = shaped_paragraph(fonts, words);
    canvas.draw_paragraph(&words, Offset::new(2.0, 2.0), color);
    let corner = |at: usize| {
        let angle = 0.3 + at as f64 * std::f64::consts::TAU / corners as f64;
        (40.0 + 9.0 * angle.cos(), 40.0 + 9.0 * angle.sin())
    };
    let path = (0..corners).map(corner).collect::<Vec<(f64, f64)>>();
    canvas.draw_path(&polygon(&path, PathFillType::NonZero), &Paint::fill(color));
    canvas.draw_image(
        Image::solid_color(4, 4, color),
        Rect::from_xywh(4.0, 24.0, 8.0, 8.0),
        None,
    );
    canvas.draw_rect(
        Rect::from_xywh(20.0, 20.0, 12.0, 6.0),
        &Paint::fill(Color::WHITE).with_shader(Shader::linear_gradient(
            Offset::new(20.0, 0.0),
            Offset::new(32.0, 0.0),
            [color, Color::WHITE],
            TileMode::Clamp,
        )),
    );
    canvas.save_layer_opacity(None, 0.5);
    canvas.clip_rrect(RRect::from_rect_circular(
        Rect::from_xywh(8.0, 8.0, 20.0, 20.0),
        5.0,
    ));
    canvas.draw_rect(Rect::from_xywh(6.0, 6.0, 9.0, 9.0), &Paint::fill(color));
    canvas.draw_rect(Rect::from_xywh(10.0, 10.0, 9.0, 9.0), &Paint::fill(color));
    canvas.restore();

    let mut blurred = Canvas::new();
    blurred.draw_rect(Rect::from_xywh(44.0, 8.0, 9.0, 9.0), &Paint::fill(color));
    let mut builder = SceneBuilder::new();
    builder.add_picture(canvas.finish());
    builder.push_image_filter(ImageFilter::blur(FilterLength::new(2.0)));
    builder.add_picture(blurred.finish());
    builder.pop();
    builder.build()
}

/// What `renderer` records to draw `scene` whole.
fn recorded(renderer: &mut WindowRenderer, scene: &Scene) -> String {
    let textures = TextureUpdates::default();
    renderer
        .present_recorded(WindowFrame::new(scene.version(), WHOLE, &textures))
        .expect("the frame draws")
}

/// A scene is recorded in one text by a renderer that drew nothing before and by one whose glyph
/// atlas, image and path caches hold other scenes; and a renderer that records draws the image one
/// that only draws does.
///
/// Red-check: print a glyph's texel.
/// ```diff
/// src/record/command_ir/printed.rs
/// - self.glyphs(depth, &segment.glyph_batch.instances[range], |glyph| {
/// -     (glyph.color(), glyph.clip_id(), [0.0; 2])
/// - });
/// + self.each(depth, &segment.glyph_batch.instances[range]);
/// ```
/// Red-check: print the atlas texels an image is read at.
/// ```diff
/// src/record/command_ir/printed.rs
///   let image = number_of(&mut self.images, &draw.key);
/// + self.line(depth, format_args!("{:?}", draw.instance.src_uv));
/// ```
#[test]
fn a_raster_record_survives_what_was_drawn_before() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let fonts = FontCollection::new();
    let shown = page(&fonts, "Raster", Color::BLUE, 5);
    let mut fresh = open(&renderers);
    let expected = recorded(&mut fresh, &shown);
    for drawn in [
        "Glyph x6",
        "PathTiles",
        "CachedImage",
        "LinearGradient",
        "Layer opacity=0.5",
        "Filter",
        "pass Blur",
        "  clip 1: ",
    ] {
        assert!(expected.contains(drawn), "no {drawn} in:\n{expected}");
    }

    let mut warm = open(&renderers);
    for (words, color, corners) in [("other", Color::RED, 7), ("words", Color::GREEN, 6)] {
        let other = recorded(&mut warm, &page(&fonts, words, color, corners));
        assert_ne!(other, expected);
    }
    let again = recorded(&mut warm, &shown);
    for (ours, theirs) in expected.lines().zip(again.lines()) {
        assert_eq!(ours, theirs);
    }
    assert_eq!(expected.lines().count(), again.lines().count());
    assert_eq!(kept(&warm), cold(&renderers, shown.version()));
}

/// One changed colour changes one line of the record, which holds the colour drawn.
///
/// Red-check: print the runs of a segment without their instances.
/// ```diff
/// src/record/command_ir/printed.rs
/// - self.instances(depth, segment, &run.kind, instances);
/// + let _ = instances;
/// ```
#[test]
fn a_raster_record_parts_at_the_draw_that_differs() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let mut row = Row::new([Color::RED; 4]);
    let textures = TextureUpdates::default();
    let record = |version: &SceneVersion| {
        open(&renderers)
            .present_recorded(WindowFrame::new(version, WHOLE, &textures))
            .expect("the frame draws")
    };
    let before = record(&row.version());
    let _damage = row.recolor(2, Color::BLUE);
    let after = record(&row.version());

    let parted: Vec<(&str, &str)> = (before.lines().zip(after.lines()))
        .filter(|(ours, theirs)| ours != theirs)
        .collect();
    let [(ours, theirs)] = parted.as_slice() else {
        panic!("one line differs: {parted:?}\n{before}");
    };
    assert!(ours.contains("color: [1.0, 0.0, 0.0, 1.0]"), "{ours}");
    assert!(theirs.contains("color: [0.0, 0.0, 1.0, 1.0]"), "{theirs}");
}

/// The record says which instances a scissor cuts: the second of three boxes moves from one clip to
/// the other, and the two scissors stand in it as before.
///
/// Red-check: print the scissors of a run before its instances, not each before those it cuts.
/// ```diff
/// src/record/command_ir/printed.rs
/// - let mut last = None;
/// - for (instances, scissor) in spans {
/// -     if last != Some(scissor) {
/// -         self.line(depth, format_args!("scissor {}", Scissor(scissor)));
/// -         last = Some(scissor);
/// -     }
/// -     self.instances(depth, segment, &run.kind, instances);
/// - }
/// + let mut last = None;
/// + for (_, scissor) in &spans {
/// +     if last != Some(*scissor) {
/// +         self.line(depth, format_args!("scissor {}", Scissor(*scissor)));
/// +         last = Some(*scissor);
/// +     }
/// + }
/// + for (instances, _) in spans {
/// +     self.instances(depth, segment, &run.kind, instances);
/// + }
/// ```
#[test]
fn a_raster_record_says_what_each_scissor_cuts() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let record = |in_first: usize| {
        let mut canvas = Canvas::new();
        for (clip, boxes) in [(30.0, 0..in_first), (40.0, in_first..3)] {
            canvas.save();
            canvas.clip_rect(Rect::from_xywh(0.0, 0.0, clip, clip));
            for at in boxes {
                let place = Rect::from_xywh(4.0 + 9.0 * at as f64, 25.0, 8.0, 20.0);
                canvas.draw_rect(place, &Paint::fill(Color::RED));
            }
            canvas.restore();
        }
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        recorded(&mut open(&renderers), &builder.build())
    };
    let (one, two) = (record(1), record(2));
    let scissors = |text: &str| {
        (text.lines().map(str::trim))
            .filter(|line| line.starts_with("scissor RootRect"))
            .map(str::to_owned)
            .collect::<Vec<String>>()
    };
    assert_eq!(scissors(&one).len(), 2, "{one}");
    assert_eq!(scissors(&one), scissors(&two));
    let mut sorted = [&one, &two].map(|text| text.lines().collect::<Vec<&str>>());
    for lines in &mut sorted {
        lines.sort_unstable();
    }
    assert_eq!(sorted[0], sorted[1], "the same lines, in another order");
    assert_ne!(one, two);
}

/// Two draws the engine records apart print apart: which of two external textures each quad shows,
/// the triangles a gradient fills, how an image is read, and the slot a program reads an image from.
///
/// Red-check: print an external texture without its number.
/// ```diff
/// src/record/command_ir/printed.rs
/// - "application#{number} {sampling:?} {blend:?} {filter:?} {instance:?}"
/// + "application {sampling:?} {blend:?} {filter:?} {instance:?}"
/// ```
/// Red-check: print a gradient without its triangles.
/// ```diff
/// src/record/command_ir/printed.rs
/// - format!("vertices={:016x}", hasher.finish())
/// + format!("vertices={:016x}", 0)
/// ```
/// Red-check: print an image without its read bits.
/// ```diff
/// src/record/command_ir/printed.rs
/// - draw.instance.clip_and_read[1]
/// + 0
/// ```
/// Red-check: print the images of a program without their slots.
/// ```diff
/// src/record/command_ir/printed.rs
/// - write!(f, " [{slot}: {}]", ImageText(image))?;
/// + write!(f, " [{}]", ImageText(image))?;
/// ```
#[test]
fn a_raster_record_tells_what_each_draw_reads() {
    let Some(renderers) = renderers_or_skip() else {
        return;
    };
    let ids = [1, 2].map(TextureId::new);
    let frame = |colour: [u8; 4]| Image::from_rgba8(1, 1, colour.to_vec());
    let textures = TextureUpdates::from_frames(vec![(ids[0], frame(RED)), (ids[1], frame(GREEN))]);
    let record = |draw: &dyn Fn(&mut Canvas)| {
        let mut canvas = Canvas::new();
        draw(&mut canvas);
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        open(&renderers)
            .present_recorded(WindowFrame::new(
                builder.build().version(),
                WHOLE,
                &textures,
            ))
            .expect("the frame draws")
    };
    let whole = Rect::from_xywh(4.0, 4.0, 20.0, 20.0);
    let shown = |order: [usize; 3]| {
        record(&|canvas| {
            for (at, texture) in order.into_iter().enumerate() {
                let place = Rect::from_xywh(4.0 + 10.0 * at as f64, 4.0, 8.0, 8.0);
                canvas.draw_texture(ids[texture], place, None, FilterQuality::None, 1.0);
            }
        })
    };
    assert_ne!(shown([0, 1, 0]), shown([0, 1, 1]), "which texture");

    let gradient = |corners: &[(f64, f64)]| {
        let shader = Shader::linear_gradient(
            Offset::new(4.0, 0.0),
            Offset::new(24.0, 0.0),
            [Color::RED, Color::BLUE],
            TileMode::Clamp,
        );
        let path = polygon(corners, PathFillType::NonZero);
        record(&|canvas| {
            canvas.draw_path(
                &path,
                &Paint::fill(Color::WHITE)
                    .with_shared_edges(true)
                    .with_shader(shader.clone()),
            );
        })
    };
    let bent = |inner: f64| {
        [
            (4.0, 4.0),
            (24.0, 4.0),
            (inner, 12.0),
            (24.0, 24.0),
            (4.0, 24.0),
        ]
    };
    assert_ne!(
        gradient(&bent(14.0)),
        gradient(&bent(10.0)),
        "the triangles"
    );

    let texels = Image::solid_color(4, 4, Color::RED);
    let read = |quality| {
        record(&|canvas| {
            let paint = Paint::fill(Color::WHITE).with_filter_quality(quality);
            canvas.draw_image(texels.clone(), whole, Some(&paint));
        })
    };
    let [low, high] = [FilterQuality::Low, FilterQuality::High].map(read);
    let reads = |text: &str| (text.split_once("read=")).map(|(_, bits)| bits.trim_end().to_owned());
    assert!(reads(&low).is_some(), "{low}");
    assert_ne!(reads(&low), reads(&high), "how it is read");

    let slot = |slot: usize| {
        let source = "fn flui_fragment(_at: vec2<f32>, uv: vec2<f32>) -> vec4<f32> \
                      { return flui_image(0u, uv) + flui_image(1u, uv); }";
        let program = FragmentProgram::try_new("pair", source, 0).expect("a program");
        let image = ImageShader::from_image(texels.clone(), TileMode::Clamp, TileMode::Clamp);
        let shader = (FragmentShader::try_new(program, Vec::new()))
            .and_then(|shader| shader.try_image(slot, image))
            .expect("a slot of the program");
        let paint = Paint::fill(Color::WHITE).with_shader(Shader::Fragment(shader));
        record(&|canvas| canvas.draw_rect(whole, &paint))
    };
    assert_ne!(slot(0), slot(1), "the slot");
}
