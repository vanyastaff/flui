//! Text-throughput benchmark: paragraphs recorded, rasterised, and submitted.
//!
//! The question: how long the engine takes to turn a text-heavy list screen (`ROWS` = 40
//! paragraphs, each over its own row background) into a completed frame, with the atlas warm and
//! with new digits to rasterise every frame, to compare a change to the engine's text path before
//! and after it.
//!
//! The scene interleaves each paragraph with a row background, so every paragraph's glyphs must be
//! ordered against geometry, and renders end to end through `FramePainter` (record → encode →
//! submit → wait). The paragraphs are shaped once, outside the timed loop, as a widget tree's
//! `TextPainter` caches would have them: what is measured is the engine's cost per glyph, not the
//! shaper's.
//!
//! Two shapes:
//! - `steady_state`: every glyph is already in the atlas — the per-frame cost of text that did
//!   not change.
//! - `cold_rows`: each frame's paragraphs carry digits the atlas has not seen at those subpixel
//!   positions while the letters stay warm — the raster + upload cost of a list that scrolled to
//!   new content.
//!
//! GPU-guarded: skipped when no adapter is present. Run with
//! `cargo bench -p flui-engine --features testing --bench text_throughput`.

use std::hint::black_box;
use std::sync::Arc;

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use flui_engine::testing::{FrameEncoder, FramePainter};
use flui_foundation::TextDirection;
use flui_foundation::geometry::{Point, Rect};
use flui_painting::parley_text::ParagraphSpec;
use flui_painting::styling::Color;
use flui_painting::{FontCollection, ShapedParagraph, TextContext, paint::Paint};

#[cfg(target_os = "windows")]
const BACKENDS: wgpu::Backends = wgpu::Backends::DX12;
#[cfg(target_os = "macos")]
const BACKENDS: wgpu::Backends = wgpu::Backends::METAL;
#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
const BACKENDS: wgpu::Backends = wgpu::Backends::VULKAN;

const WIDTH: u32 = 800;
const HEIGHT: u32 = 1200;
/// Rows on screen: a dense list.
const ROWS: usize = 40;
const ROW_HEIGHT: f32 = 28.0;
const FONT_SIZE: f32 = 16.0;

fn try_create_gpu() -> Option<(Arc<wgpu::Device>, Arc<wgpu::Queue>)> {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: BACKENDS,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
            .ok()?;
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("text-bench-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::downlevel_defaults(),
                memory_hints: wgpu::MemoryHints::Performance,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                trace: wgpu::Trace::Off,
                default_queue: wgpu::QueueDescriptor::default(),
            })
            .await
            .ok()?;
        Some((Arc::new(device), Arc::new(queue)))
    })
}

/// One row's text: distinct per row so the scene carries a realistic glyph
/// variety rather than one cached word.
fn row_text(row: usize, salt: usize) -> String {
    format!(
        "Row {row:02} · item {salt:04} — quick brown fox jumps over the lazy dog {}",
        (row * 7 + salt) % 97
    )
}

fn shape(text_ctx: &mut TextContext, text: &str) -> Arc<ShapedParagraph> {
    let spans = [(text.to_owned(), None)];
    Arc::new(
        text_ctx
            .shape(&ParagraphSpec {
                font_weight_adjustment: 0,
                spans: &spans,
                inline_boxes: &[],
                default_style: None,
                font_size: FONT_SIZE,
                max_width: Some(WIDTH as f32 - 32.0),
                min_width: 0.0,
                text_align: flui_painting::typography::TextAlign::Start,
                line_height: None,
                direction: TextDirection::Ltr,
                max_lines: None,
                wrap: true,
                overflow: flui_painting::typography::TextOverflow::Visible,
                max_height: None,
            })
            .expect("benchmark text has valid shaping inputs")
            .to_shaped(),
    )
}

/// Number of glyphs across `layouts`, for the throughput denominator.
fn glyph_count(layouts: &[Arc<ShapedParagraph>]) -> u64 {
    layouts
        .iter()
        .map(|l| l.text().chars().filter(|c| !c.is_whitespace()).count() as u64)
        .sum()
}

fn record_frame(painter: &mut FramePainter, layouts: &[Arc<ShapedParagraph>]) {
    let background = Paint::fill(Color::rgb(245, 245, 245));
    let stripe = Paint::fill(Color::rgb(230, 230, 230));
    painter.draw_rect(
        Rect::from_xywh(0.0, 0.0, f64::from(WIDTH as f32), f64::from(HEIGHT as f32)),
        &background,
    );
    for (row, layout) in layouts.iter().enumerate() {
        let y = row as f32 * ROW_HEIGHT;
        if row % 2 == 0 {
            painter.draw_rect(
                Rect::from_xywh(
                    0.0,
                    f64::from(y),
                    f64::from(WIDTH as f32),
                    f64::from(ROW_HEIGHT),
                ),
                &stripe,
            );
        }
        painter.draw_paragraph(
            layout,
            Point::new(16.0, f64::from(y + 4.0)),
            Color::rgb(33, 33, 33),
        );
    }
}

fn submit_frame(
    painter: &mut FramePainter,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view: &wgpu::TextureView,
) {
    let mut enc = FrameEncoder::new(device, Some("text-bench-frame"));
    let result = painter.render_to_view(view, &mut enc);
    queue.submit(enc.finish());
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    painter.finish_frame();
    black_box(result).expect("the frame must render");
}

fn text_throughput(c: &mut Criterion) {
    let Some((device, queue)) = try_create_gpu() else {
        println!("skipping text benches: no GPU available");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("text-bench-target"),
        size: wgpu::Extent3d {
            width: WIDTH,
            height: HEIGHT,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let mut painter = FramePainter::with_shared_device(
        Arc::clone(&device),
        Arc::clone(&queue),
        format,
        (WIDTH, HEIGHT),
    );

    let mut text_ctx = TextContext::new(&FontCollection::new());
    let steady: Vec<Arc<ShapedParagraph>> = (0..ROWS)
        .map(|row| shape(&mut text_ctx, &row_text(row, 0)))
        .collect();
    let glyphs = glyph_count(&steady);

    // Warm the pipelines and the atlas with the steady scene.
    record_frame(&mut painter, &steady);
    submit_frame(&mut painter, &device, &queue, &view);

    let mut group = c.benchmark_group("text_throughput");
    group.throughput(Throughput::Elements(glyphs));
    group.bench_function("steady_state", |b| {
        b.iter(|| {
            record_frame(&mut painter, black_box(&steady));
            submit_frame(&mut painter, &device, &queue, &view);
        });
    });

    // Cold atlas: a fresh salt per frame yields digits the atlas has not seen
    // at exactly these subpixel positions, while the letters stay warm — the
    // shape of a list that scrolled to new content. Layouts are shaped
    // outside the timing (`iter_batched` setup) so only raster + upload is
    // added to the steady cost.
    let mut salt = 1usize;
    group.bench_function("cold_rows", |b| {
        b.iter_batched(
            || {
                salt += 1;
                (0..ROWS)
                    .map(|row| shape(&mut text_ctx, &row_text(row, salt * 131 + row)))
                    .collect::<Vec<_>>()
            },
            |layouts| {
                record_frame(&mut painter, &layouts);
                submit_frame(&mut painter, &device, &queue, &view);
            },
            criterion::BatchSize::SmallInput,
        );
    });
    group.finish();
}

criterion_group!(benches, text_throughput);
criterion_main!(benches);
