//! GPU timestamp measurement of the 2D SDF fragment shaders (ADR-0459).
//!
//! Times the single 2D ordered geometry pass through a slot's `GpuTimestamps`
//! ring (`GpuFrameTime`, no readback copy in the timed command buffer) across
//! three fragment-bound workloads:
//!
//! 1. Unclipped circular `draw_rrect` instances (`clip_id == 0`) in a segment
//!    that carries a clip table (`RECT_INSTANCED` + `include/clip.wgsl`).
//! 2. Circular `draw_rrect` instances under an anti-aliased circular
//!    `ClipRRect` (`clip_id == 1`, `clip_kind == 1`).
//! 3. Tessellated mesh triangles filled by `LINEAR_GRADIENT` (`is_mesh == true`,
//!    `clip_id == 0`).

use std::{rc::Rc, time::Duration};

use flui_foundation::{
    FrameEpoch, FrameStamp, GpuFrameTime, PresentationAddress, PresentationId, SystemClock,
    UiRuntimeId,
    geometry::{DeviceSize, Offset, Point, RRect, Rect},
};
use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder, SceneSnapshot};
use flui_painting::{
    Canvas, DisplayList,
    paint::{Paint, Path, Shader},
    styling::Color,
};

use crate::{
    executor::{
        FrameOutcome, FrameStatus, RasterCommand, RasterExecutor, RasterSender, SendOutcome,
        SlotConfig, SlotTarget,
    },
    gpu_context::GpuContext,
};

const FULL_HD: (i32, i32) = (1920, 1080);
const BENCH_FULL_SHAPES: usize = 2_000;
const BENCH_FULL_SAMPLES: usize = 30;
const CI_GPU_SHAPES: usize = 400;
const CI_GPU_SAMPLES: usize = 10;
const CI_CPU_SHAPES: usize = 32;
const CI_CPU_SAMPLES: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct WorkloadSpec {
    size: (i32, i32),
    shapes: usize,
    warmup: u64,
    samples: usize,
}

impl WorkloadSpec {
    const BENCH_FULL: Self = Self {
        size: FULL_HD,
        shapes: BENCH_FULL_SHAPES,
        warmup: 5,
        samples: BENCH_FULL_SAMPLES,
    };

    const CI_GPU: Self = Self {
        size: FULL_HD,
        shapes: CI_GPU_SHAPES,
        warmup: 3,
        samples: CI_GPU_SAMPLES,
    };

    const CI_CPU: Self = Self {
        size: (128, 72),
        shapes: CI_CPU_SHAPES,
        warmup: 2,
        samples: CI_CPU_SAMPLES,
    };

    fn select(device_type: wgpu::DeviceType, full_bench: bool) -> Self {
        if matches!(device_type, wgpu::DeviceType::Cpu) {
            Self::CI_CPU
        } else if full_bench {
            Self::BENCH_FULL
        } else {
            Self::CI_GPU
        }
    }
}

#[test]
fn sdf_workload_presets_match_documented_bars() {
    assert_eq!(
        WorkloadSpec::select(wgpu::DeviceType::DiscreteGpu, true),
        WorkloadSpec {
            size: (1920, 1080),
            shapes: 2_000,
            warmup: 5,
            samples: 30,
        }
    );
    assert_eq!(
        WorkloadSpec::select(wgpu::DeviceType::IntegratedGpu, false),
        WorkloadSpec {
            size: (1920, 1080),
            shapes: 400,
            warmup: 3,
            samples: 10,
        }
    );
    assert_eq!(
        WorkloadSpec::select(wgpu::DeviceType::Cpu, true),
        WorkloadSpec {
            size: (128, 72),
            shapes: 32,
            warmup: 2,
            samples: 6,
        }
    );
}

fn scene_of(list: &DisplayList) -> Scene {
    let mut builder = SceneBuilder::new();
    builder.add_picture(list.clone());
    builder.build()
}

fn unclipped_rrects_in_clipped_segment(size: (i32, i32), count: usize) -> DisplayList {
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let mut canvas = Canvas::new();
    // One small clipped draw populates slot 1 of the segment's clip table, so
    // the segment replays through `RECT_INSTANCED` rather than the unclipped
    // pipeline while the full-screen draws below carry `clip_id == 0`.
    let corner = Rect::from_xywh(0.0, 0.0, 16.0, 16.0);
    canvas.save();
    canvas.clip_rrect(RRect::from_rect_circular(corner, 4.0));
    canvas.draw_rrect(
        RRect::from_rect_circular(corner, 4.0),
        &Paint::fill(Color::rgba(20, 40, 80, 32)),
    );
    canvas.restore();

    let paint = Paint::fill(Color::rgba(40, 120, 200, 32));
    for i in 0..count {
        let inset = f64::from((i % 8) as u32) * 0.5;
        let rect = Rect::from_xywh(
            inset,
            inset,
            (w - 2.0 * inset).max(4.0),
            (h - 2.0 * inset).max(4.0),
        );
        canvas.draw_rrect(RRect::from_rect_circular(rect, 24.0), &paint);
    }
    canvas.finish()
}

fn rrects_under_circular_clip(size: (i32, i32), count: usize) -> DisplayList {
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let full = Rect::from_xywh(0.0, 0.0, w, h);
    let mut canvas = Canvas::new();
    canvas.save();
    canvas.clip_rrect(RRect::from_rect_circular(full, 32.0));
    let paint = Paint::fill(Color::rgba(40, 180, 120, 32));
    for i in 0..count {
        let inset = f64::from((i % 8) as u32) * 0.5;
        let rect = Rect::from_xywh(
            inset,
            inset,
            (w - 2.0 * inset).max(4.0),
            (h - 2.0 * inset).max(4.0),
        );
        canvas.draw_rrect(RRect::from_rect_circular(rect, 24.0), &paint);
    }
    canvas.restore();
    canvas.finish()
}

/// `quads` non-rectangular four-vertex polygons (`2 * quads` mesh triangles)
/// shaded by `LINEAR_GRADIENT` (`is_mesh == true`, `clip_id == 0`).
fn mesh_linear_gradients(size: (i32, i32), quads: usize) -> DisplayList {
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let mut canvas = Canvas::new();
    let paint = Paint::fill(Color::WHITE).with_shader(Shader::simple_linear(
        Offset::new(0.0, 0.0),
        Offset::new(w, h),
        vec![Color::rgba(220, 80, 60, 32), Color::rgba(60, 120, 220, 32)],
    ));
    for i in 0..quads {
        let skew = 6.0 + f64::from((i % 8) as u32) * 0.5;
        let mut path = Path::new();
        path.move_to(Point::new(skew, 0.0));
        path.line_to(Point::new(w, skew));
        path.line_to(Point::new(w - skew, h));
        path.line_to(Point::new(0.0, h - skew));
        path.close();
        canvas.draw_path(&path, &paint);
    }
    canvas.finish()
}

fn measure_scene_gpu_times(
    executor: &mut RasterExecutor<GpuContext>,
    sender: &RasterSender,
    spec: &WorkloadSpec,
    list: &DisplayList,
) -> Vec<Duration> {
    let timed = executor
        .backend()
        .domain()
        .device()
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY);
    let slot = sender.mint_slot().expect("a slot id is available");
    let address = PresentationAddress {
        ui_runtime_id: UiRuntimeId::new(1),
        presentation_id: PresentationId::new(1),
    };
    let receipt = sender
        .send(RasterCommand::Attach {
            slot,
            address,
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(spec.size.0, spec.size.1),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        })
        .expect("offscreen attach succeeds");
    let SendOutcome::Configured(generation) = receipt else {
        panic!("positive offscreen size configures the slot: {receipt:?}");
    };

    let total_epochs = spec.warmup + spec.samples as u64 + 1;
    let mut outcomes: Vec<FrameOutcome> = Vec::new();
    let mut raw_times: Vec<GpuFrameTime> = Vec::new();
    for epoch in 1..=total_epochs {
        sender
            .send(RasterCommand::Frame {
                slot,
                snapshot: SceneSnapshot::new(
                    FrameStamp::new(address, FrameEpoch::from_raw(epoch), generation),
                    DamageRegion::Full(FullReason::FirstFrame),
                    scene_of(list),
                ),
            })
            .expect("frame command accepted");
        let _ = executor.step();
        outcomes.clear();
        sender.drain_outcomes(slot, &mut outcomes);
        assert_eq!(
            outcomes.len(),
            1,
            "epoch {epoch} settles one outcome: {outcomes:?}"
        );
        assert_eq!(outcomes[0].status, FrameStatus::Presented);
        executor
            .backend()
            .domain()
            .device()
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("GPU poll completes");
        sender.drain_gpu_times(slot, &mut raw_times);
    }

    let first_timed_epoch = spec.warmup + 1;
    let last_timed_epoch = spec.warmup + spec.samples as u64;
    let samples: Vec<Duration> = raw_times
        .into_iter()
        .filter(|entry| {
            let e = entry.epoch.get();
            e >= first_timed_epoch && e <= last_timed_epoch
        })
        .map(|entry| entry.gpu)
        .collect();
    if timed {
        assert_eq!(
            samples.len(),
            spec.samples,
            "every timed frame publishes its GPU timestamp"
        );
        assert!(
            samples.iter().all(|d| *d > Duration::ZERO),
            "every timed frame records positive GPU execution duration: {samples:?}"
        );
    }
    let _ = sender.send(RasterCommand::Detach { slot });
    let _ = executor.step();
    samples
}

#[test]
fn sdf_fragment_workloads_publish_gpu_timestamps() {
    let context = match pollster::block_on(GpuContext::offscreen(
        wgpu::Features::DUAL_SOURCE_BLENDING | wgpu::Features::TIMESTAMP_QUERY,
    )) {
        Ok(context) => context,
        Err(error) => {
            crate::tests::support::resolve_unavailable_gpu(
                &error.to_string(),
                crate::tests::support::is_gpu_required(),
            );
            return;
        }
    };
    let info = context.adapter_info();
    let full_bench = std::env::var_os("FLUI_SDF_BENCH_FULL").is_some();
    let spec = WorkloadSpec::select(info.device_type, full_bench);
    let has_timestamps = context
        .domain()
        .device()
        .features()
        .contains(wgpu::Features::TIMESTAMP_QUERY);
    let (mut executor, sender) = RasterExecutor::new(context, Rc::new(SystemClock), || {}, || {});

    let unclipped_list = unclipped_rrects_in_clipped_segment(spec.size, spec.shapes);
    let clipped_list = rrects_under_circular_clip(spec.size, spec.shapes);
    let mesh_gradient_list = mesh_linear_gradients(spec.size, spec.shapes / 2);

    eprintln!(
        "sdf_shader_cost adapter={} ({:?}, {:?}), target={}x{}, shapes={}, samples={}, timestamps={}",
        info.name,
        info.backend,
        info.device_type,
        spec.size.0,
        spec.size.1,
        spec.shapes,
        spec.samples,
        has_timestamps,
    );

    for (label, list) in [
        ("rect_instanced_clip_id_0", &unclipped_list),
        ("rect_instanced_circular_clip", &clipped_list),
        ("linear_gradient_mesh_triangles", &mesh_gradient_list),
    ] {
        let mut samples = measure_scene_gpu_times(&mut executor, &sender, &spec, list);
        if !samples.is_empty() {
            samples.sort_unstable();
            let median = samples[samples.len() / 2];
            let min = samples[0];
            let p90 = samples[(samples.len() * 9) / 10];
            eprintln!(
                "  {label}: median={:.1} us, min={:.1} us, p90={:.1} us ({} frames)",
                median.as_secs_f64() * 1e6,
                min.as_secs_f64() * 1e6,
                p90.as_secs_f64() * 1e6,
                samples.len(),
            );
        }
    }
}
