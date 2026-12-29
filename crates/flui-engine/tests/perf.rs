//! The GPU work of a warm 2D frame, held by `flui_testing::perf::Baselines`
//! in `crates/flui-engine/perf/baseline/` (ADR-0396): a frame with no path
//! takes no four-sample pass, and a frame of paths draws them in its content
//! passes at four samples with no downgrade (ADR-0454 §2 and §3).
//!
//! The module `window_frames` holds what a window's renderer does for a scene of 1 000 chunks:
//! its first frame, two partial ones and a scroll.

#![cfg(feature = "testing")]

use std::sync::Arc;

use flui_engine::testing::{FrameEncoder, FramePainter, record_scene_version};
use flui_engine::wgpu;
use flui_foundation::GpuWork;
use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, Rect};
use flui_layer::{
    BackdropFilterLayer, ClipRectLayer, GroupComposite, ImageFilterLayer, Layer, LayerTree,
    OpacityLayer, PictureLayer, Scene, TransformLayer,
};
use flui_painting::{
    Canvas, DisplayList,
    paint::{BlendMode, Clip, DashPattern, FilterLength, Image, ImageFilter, Paint, Path},
    styling::Color,
};
use flui_testing::perf::Baselines;

#[path = "perf/window_frames.rs"]
mod window_frames;

const SIZE: u32 = 512;
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Every scenario that may hold a file, kept sorted.
const SCENARIOS: &[&str] = &[
    "blend_group_frame",
    "mixed_list_frame",
    "path_free_frame",
    "path_heavy_frame",
    "resident_path_mesh",
    "window_first_frame",
    "window_panel_under_chunks",
    "window_recolored_chunk",
    "window_scrolled_one_screen",
];

fn baselines() -> Baselines {
    Baselines::new(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("perf/baseline"),
        SCENARIOS,
    )
}

/// The directory holds a file for each scenario of [`SCENARIOS`] and no other,
/// and each one parses.
#[test]
fn every_baseline_file_is_a_scenario() {
    baselines().assert_files_are_scenarios();
}

fn try_device_and_queue() -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle().with_env());
    let adapter = match pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        apply_limit_buckets: false,
        ..Default::default()
    })) {
        Ok(adapter) => adapter,
        Err(error) => {
            assert!(
                std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                "FLUI_REQUIRE_GPU is set, but no GPU adapter was available: {error}"
            );
            eprintln!("perf skipped: no GPU adapter ({error})");
            return None;
        }
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("engine perf device"),
        ..Default::default()
    }))
    .expect("the perf device");
    Some((Arc::new(device), Arc::new(queue)))
}

fn paragraph() -> Arc<flui_painting::ShapedParagraph> {
    use flui_foundation::TextDirection;
    use flui_painting::{
        TextPainter,
        typography::{TextSpan, TextStyle},
    };
    let mut text = TextPainter::new()
        .with_text(
            TextSpan::new("Frame counts hold").with_style(TextStyle::new().with_font_size(16.0)),
        )
        .with_text_direction(TextDirection::Ltr);
    text.layout(
        &mut flui_painting::TextContext::new(&flui_painting::FontCollection::new()),
        0.0,
        400.0,
    )
    .expect("the scenario's text lays out");
    let mut canvas = Canvas::new();
    text.paint(&mut canvas, Offset::ZERO);
    canvas
        .finish()
        .iter()
        .find_map(|command| match &command.op {
            flui_painting::DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("laid out text records a paragraph")
}

/// Rects, text and an image: the content no path draws.
fn path_free_content() -> DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
        &Paint::fill(Color::WHITE),
    );
    for row in 0..8 {
        for column in 0..8 {
            canvas.draw_rect(
                Rect::from_xywh(
                    8.0 + f64::from(column) * 60.0,
                    40.0 + f64::from(row) * 30.0,
                    52.0,
                    22.0,
                ),
                &Paint::fill(Color::rgb(30 * row as u8, 20 * column as u8, 160)),
            );
        }
    }
    canvas.draw_paragraph(&paragraph(), Offset::new(8.0, 8.0), Color::BLACK);
    let texels = (0..32 * 32)
        .flat_map(|i: u32| [(i % 256) as u8, 128, (255 - i % 256) as u8, 255])
        .collect::<Vec<u8>>();
    canvas.draw_image(
        Image::from_rgba8(32, 32, texels),
        Rect::from_xywh(400.0, 300.0, 64.0, 64.0),
        None,
    );
    canvas.finish()
}

fn layered(tree: &mut LayerTree, layer: Layer, content: DisplayList) {
    let root = tree.root();
    let node = tree.push_child(root, layer);
    tree.push_child(node, Layer::from(PictureLayer::new(content)));
}

fn small_rects(y: f64, color: Color) -> DisplayList {
    let mut canvas = Canvas::new();
    for column in 0..6 {
        canvas.draw_rect(
            Rect::from_xywh(16.0 + f64::from(column) * 70.0, y, 50.0, 40.0),
            &Paint::fill(color),
        );
    }
    canvas.finish()
}

/// A frame of rects, text, an image, an opacity layer and a blur filter.
fn path_free_scene() -> Scene {
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(path_free_content())));
    layered(
        &mut tree,
        Layer::from(OpacityLayer::new(0.5)),
        small_rects(300.0, Color::RED),
    );
    layered(
        &mut tree,
        Layer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
            3.0,
        )))),
        small_rects(380.0, Color::BLUE),
    );
    Scene::new(tree)
}

/// A page under one group that multiplies at half opacity, and a mask of it below: the clip, the
/// isolated group and the `DstIn` group `RenderMask` paints.
fn blend_group_scene() -> Scene {
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(path_free_content())));
    layered(
        &mut tree,
        Layer::from(OpacityLayer::group(
            GroupComposite::new(0.5, BlendMode::Multiply).isolated(),
            Offset::ZERO,
        )),
        small_rects(300.0, Color::RED),
    );
    let clip = tree.push_child(
        root,
        Layer::from(ClipRectLayer::new(
            Rect::from_xywh(16.0, 380.0, 400.0, 40.0),
            Clip::HardEdge,
        )),
    );
    let content = tree.push_child(
        clip,
        Layer::from(OpacityLayer::group(
            GroupComposite::IDENTITY.isolated(),
            Offset::ZERO,
        )),
    );
    tree.push_child(
        content,
        Layer::from(PictureLayer::new(small_rects(380.0, Color::BLUE))),
    );
    let mask = tree.push_child(
        content,
        Layer::from(OpacityLayer::group(
            GroupComposite::new(1.0, BlendMode::DstIn),
            Offset::ZERO,
        )),
    );
    tree.push_child(
        mask,
        Layer::from(PictureLayer::new(small_rects(390.0, Color::BLACK))),
    );
    Scene::new(tree)
}

/// The paths of the heavy frame: 200 icon fills under 256 px², 50 large
/// concave fills, 200 strokes from 0.5 to 3 px wide and dashed strokes.
fn paths() -> DisplayList {
    let mut canvas = Canvas::new();
    for icon in 0..200_u32 {
        let x = 4.0 + f64::from(icon % 25) * 20.0;
        let y = 4.0 + f64::from(icon / 25) * 20.0;
        let mut path = Path::new();
        path.move_to(Point::new(x, y));
        path.line_to(Point::new(x + 14.0, y + 3.0));
        path.line_to(Point::new(x + 4.0, y + 14.0));
        path.close();
        canvas.draw_path(&path, &Paint::fill(Color::rgb(200, 40, 40)));
    }
    for fill in 0..50_u32 {
        let x = f64::from(fill % 10) * 50.0;
        let y = 170.0 + f64::from(fill / 10) * 40.0;
        let mut path = Path::new();
        path.move_to(Point::new(x, y));
        path.line_to(Point::new(x + 120.0, y + 10.0));
        path.line_to(Point::new(x + 60.0, y + 30.0));
        path.line_to(Point::new(x + 110.0, y + 90.0));
        path.line_to(Point::new(x + 5.0, y + 70.0));
        path.close();
        canvas.draw_path(&path, &Paint::fill(Color::rgba(40, 160, 40, 128)));
    }
    for stroke in 0..200_u32 {
        let width = 0.5 + f64::from(stroke % 6) * 0.5;
        let y = 380.0 + f64::from(stroke % 40) * 3.0;
        let x = f64::from(stroke / 40) * 100.0;
        let mut path = Path::new();
        path.move_to(Point::new(x, y));
        path.line_to(Point::new(x + 90.0, y + 7.0));
        let mut paint = Paint::stroke(Color::rgb(30, 30, 200), width);
        if stroke % 10 == 0 {
            paint.dash_pattern = Some(DashPattern::new(vec![6.0, 4.0], 0.0));
        }
        canvas.draw_path(&path, &paint);
    }
    canvas.finish()
}

/// The path-free frame's content with the paths over it, an opacity layer of
/// paths and a backdrop blur.
fn path_heavy_scene() -> Scene {
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(path_free_content())));
    tree.push_child(root, Layer::from(PictureLayer::new(paths())));
    let mut layer_paths = Canvas::new();
    let mut wedge = Path::new();
    wedge.move_to(Point::new(300.0, 300.0));
    wedge.line_to(Point::new(480.0, 330.0));
    wedge.line_to(Point::new(340.0, 470.0));
    wedge.close();
    layer_paths.draw_path(&wedge, &Paint::fill(Color::BLUE));
    layered(
        &mut tree,
        Layer::from(OpacityLayer::new(0.5)),
        layer_paths.finish(),
    );
    tree.push_child(
        root,
        Layer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(4.0)),
            BlendMode::SrcOver,
            Rect::from_xywh(64.0, 64.0, 160.0, 120.0),
        )),
    );
    Scene::new(tree)
}

/// The work of the third of three frames of `scene`, into a cleared texture.
fn warm_frame(device: &Arc<wgpu::Device>, queue: &Arc<wgpu::Queue>, scene: &Scene) -> GpuWork {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("engine perf target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(device),
        Arc::clone(queue),
        FORMAT,
        (SIZE, SIZE),
    );
    let mut work = GpuWork::default();
    for _ in 0..3 {
        painter.begin_frame().expect("the frame begins");
        record_scene_version(&mut painter, scene.version()).expect("the scene records");
        let mut encoder = FrameEncoder::new(device, None);
        painter
            .render_to_texture(&texture, &mut encoder)
            .expect("the frame renders");
        work = encoder.work();
        let _ = queue.submit(encoder.finish());
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        painter.finish_frame();
    }
    work
}

/// The keys the files of the frames a [`FramePainter`] draws hold; a scenario of a window's
/// renderer holds every raster key (`flui_testing::raster_counters`).
fn counts(work: &GpuWork) -> [(&'static str, u64); 6] {
    [
        ("draws", work.draws),
        ("multisample_passes", work.multisample_passes),
        ("render_passes", work.render_passes),
        ("sample_downgrades", work.sample_downgrades),
        ("texture_copies", work.texture_copies),
        ("texture_creations", work.texture_creations),
    ]
}

/// A warm frame of rects, text, an image, a layer and a filter takes no
/// four-sample pass and creates no texture.
#[test]
fn path_free_frame() {
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let work = warm_frame(&device, &queue, &path_free_scene());
    let _held = baselines().hold("path_free_frame", &counts(&work));
    assert_eq!(work.multisample_passes, 0, "no path, no four-sample pass");
    assert_eq!(work.sample_downgrades, 0);
    assert_eq!(work.texture_creations, 0, "a warm frame creates no texture");
}

/// A warm frame of one group and one mask creates no texture, and copies the page once: for the group
/// under `Multiply`, since the device is asked for no second blend source (ADR-0527). The mask copies
/// nothing.
#[test]
fn blend_group_frame() {
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let work = warm_frame(&device, &queue, &blend_group_scene());
    let _held = baselines().hold("blend_group_frame", &counts(&work));
    assert_eq!(work.texture_copies, 1, "the group multiplies a copy");
    assert_eq!(work.texture_creations, 0, "a warm frame creates no texture");
}

/// A warm frame of 450 paths, a layer and a backdrop filter draws its
/// fills, strokes and dashes at one sample and creates no texture.
#[test]
fn path_heavy_frame() {
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let work = warm_frame(&device, &queue, &path_heavy_scene());
    let _held = baselines().hold("path_heavy_frame", &counts(&work));
    assert_eq!(work.multisample_passes, 0, "the paths draw at one sample");
    assert_eq!(work.sample_downgrades, 0);
    assert_eq!(work.texture_creations, 0, "a warm frame creates no texture");
}

fn polygon_of_vertices(cx: f64, cy: f64, r: f64, sides: usize) -> Path {
    let mut path = Path::new();
    for i in 0..sides {
        let angle = std::f64::consts::TAU * (i as f64) / (sides as f64);
        let p = Point::new(cx + r * angle.cos(), cy + r * angle.sin());
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    path.close();
    path
}

/// Warm frame counts for 100-, 256-, 1 000- and 10 000-vertex paths drawn
/// under a fresh translation on each frame (ADR-0466 §3): 100 vertices stays
/// baked while 256, 1 000 and 10 000 vertices promote to GPU-resident meshes
/// and upload only 40 bytes per warm frame.
#[test]
fn resident_path_mesh() {
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("resident path perf target"),
        size: wgpu::Extent3d {
            width: SIZE,
            height: SIZE,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let mut measured: Vec<(&'static str, u64)> = Vec::new();
    for (label, sides) in [
        ("v100_uploaded_bytes", 100_usize),
        ("v256_uploaded_bytes", 256),
        ("v1000_uploaded_bytes", 1_000),
        ("v10000_uploaded_bytes", 10_000),
    ] {
        let mut painter = FramePainter::with_shared_device(
            Arc::clone(&device),
            Arc::clone(&queue),
            FORMAT,
            (SIZE, SIZE),
        );
        let path = polygon_of_vertices(128.0, 128.0, 64.0, sides);
        // The fill says it shares edges, so it is drawn from the mesh this
        // scenario measures and not as tiles (ADR-0512 §5).
        let paint = Paint::fill(Color::rgb(200, 60, 40)).with_shared_edges(true);
        let mut work = GpuWork::default();
        for frame in 0..3_u32 {
            let mut canvas = Canvas::new();
            canvas.save();
            canvas.translate(f64::from(frame) * 4.0, 0.0);
            canvas.draw_path(&path, &paint);
            canvas.restore();
            let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
            let root = tree.root();
            tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
            let scene = Scene::new(tree);
            painter.begin_frame().expect("the frame begins");
            record_scene_version(&mut painter, scene.version()).expect("the scene records");
            let mut encoder = FrameEncoder::new(&device, None);
            painter
                .render_to_texture(&texture, &mut encoder)
                .expect("the frame renders");
            work = encoder.work();
            let _ = queue.submit(encoder.finish());
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
            painter.finish_frame();
        }
        measured.push((label, work.uploaded_bytes));
    }
    let _held = baselines().hold("resident_path_mesh", &measured);
    assert!(measured[0].1 > 40, "100-vertex path stays baked");
    assert_eq!(measured[1].1, 40, "256-vertex path uploads 40 bytes");
    assert_eq!(measured[2].1, 40, "1 000-vertex path uploads 40 bytes");
    assert_eq!(measured[3].1, 40, "10 000-vertex path uploads 40 bytes");
}

/// A list of twelve cards, each a rounded box, a picture, a line of text, an
/// icon path and a divider: every row brings each kind of draw back.
fn mixed_list_scene() -> Scene {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(SIZE), f64::from(SIZE)),
        &Paint::fill(Color::WHITE),
    );
    let picture = Image::from_rgba8(32, 32, [90, 128, 200, 255].repeat(32 * 32));
    let text = paragraph();
    for row in 0..12 {
        let y = 4.0 + f64::from(row) * 42.0;
        canvas.draw_rrect(
            RRect::from_rect_circular(Rect::from_xywh(4.0, y, 504.0, 38.0), 8.0),
            &Paint::fill(Color::rgb(230, 230, 240)),
        );
        canvas.draw_image(
            picture.clone(),
            Rect::from_xywh(8.0, y + 3.0, 32.0, 32.0),
            None,
        );
        canvas.draw_paragraph(&text, Offset::new(48.0, y + 8.0), Color::BLACK);
        let mut icon = Path::new();
        icon.move_to(Point::new(480.0, y + 8.0));
        icon.line_to(Point::new(496.0, y + 19.0));
        icon.line_to(Point::new(480.0, y + 30.0));
        icon.close();
        canvas.draw_path(&icon, &Paint::fill(Color::rgb(90, 90, 90)));
        canvas.draw_rect(
            Rect::from_xywh(4.0, y + 39.0, 504.0, 1.0),
            &Paint::fill(Color::rgb(200, 200, 200)),
        );
    }
    let mut tree = LayerTree::new(Layer::from(TransformLayer::at_rest(Matrix4::IDENTITY)));
    let root = tree.root();
    tree.push_child(root, Layer::from(PictureLayer::new(canvas.finish())));
    Scene::new(tree)
}

/// A warm frame of a list whose rows each hold every kind of draw takes a
/// number of draw calls its rows do not set (ADR-0488).
#[test]
fn mixed_list_frame() {
    let Some((device, queue)) = try_device_and_queue() else {
        return;
    };
    let work = warm_frame(&device, &queue, &mixed_list_scene());
    let _held = baselines().hold("mixed_list_frame", &counts(&work));
    assert!(work.draws <= 8, "{} draws for twelve rows", work.draws);
    assert_eq!(work.texture_creations, 0, "a warm frame creates no texture");
}
