//! The frames a presentation produced, read from its runtime's frame telemetry through a capture,
//! in the timeline over it and its Chrome export. Real frames: each runtime is a headless host
//! pumped under the capture's subscriber.
#![cfg(all(feature = "profiling", feature = "timeline"))]

use std::time::Duration;

use flui_devtools::{Capture, FrameOutcome, ProducedFrame, Timeline, TimelineEventKind};
use flui_sdk::foundation::{PresentationId, UiRuntimeId};
use flui_sdk::widgets::SizedBox;
use flui_testing::host::{HeadlessHost, HeadlessWindow};

/// A host whose window shows one box, pumped through `frames` frames.
fn pumped_host(frames: u32) -> HeadlessHost {
    let mut host = HeadlessHost::new(HeadlessWindow::new(64, 64));
    host.attach(&SizedBox::new(32.0, 32.0))
        .expect("the box attaches");
    for _ in 0..frames {
        host.request_frame();
        let _outcome = host.pump(Duration::from_millis(16));
    }
    host
}

/// The runtime and presentation of every presentation segment the capture saw.
fn segment_partitions(timeline: &Timeline) -> Vec<(Option<UiRuntimeId>, Option<PresentationId>)> {
    let mut partitions: Vec<_> = timeline
        .events_of(TimelineEventKind::Segment)
        .into_iter()
        .map(|event| (event.runtime, event.presentation))
        .collect();
    partitions.sort_by_key(|(runtime, presentation)| {
        (
            runtime.map(UiRuntimeId::as_u64),
            presentation.map(PresentationId::as_u64),
        )
    });
    partitions.dedup();
    partitions
}

/// Each frame a presentation produced is an event of its own, in the process of the runtime
/// that produced it, named by its whole address and carrying the ids as packed numbers. The ids
/// are the runtime's own: the same ones its frame and segment spans name.
///
/// Fails when the capture does not admit the `frame_telemetry` event (or the `enabled!` gate the
/// runtime asks before tracing it), and when the runtime writes its ids as text.
#[test]
fn a_produced_frame_lands_in_its_runtimes_process() {
    let capture = Capture::new();
    let timeline = Timeline::over(&capture);
    crate::profiler::capturing(&capture, || {
        let _first = pumped_host(1);
        let _second = pumped_host(1);
    });
    timeline.record_instant("names no runtime");

    let produced = timeline.events_of(TimelineEventKind::ProducedFrame);
    let mut partitions: Vec<_> = produced
        .iter()
        .map(|event| (event.runtime, event.presentation))
        .collect();
    partitions.sort_by_key(|(runtime, presentation)| {
        (
            runtime.map(UiRuntimeId::as_u64),
            presentation.map(PresentationId::as_u64),
        )
    });
    partitions.dedup();
    assert_eq!(
        partitions,
        segment_partitions(&timeline),
        "every presentation that ran a segment produced frames, under its own ids: {produced:?}"
    );
    assert_eq!(partitions.len(), 2, "two runtimes, one presentation each");
    for event in &produced {
        let (runtime, presentation) = (
            event.runtime.expect("a produced frame names its runtime"),
            event
                .presentation
                .expect("a produced frame names its presentation"),
        );
        let number = event.args["frame_id"]
            .as_u64()
            .expect("a frame is a number");
        assert_eq!(
            event.name,
            format!("Frame {number} [{runtime} {presentation}]"),
            "the name holds the frame's whole address"
        );
        assert_eq!(event.args["ui_runtime"], runtime.as_u64());
        assert_eq!(event.args["present_outcome"], "presented");
        assert!(event.args["input_count"].is_u64(), "{event:?}");
    }

    let trace: serde_json::Value =
        serde_json::from_str(&timeline.export_chrome_trace()).expect("the export is JSON");
    let events = trace["traceEvents"].as_array().expect("traceEvents");
    let process_name = |pid: &serde_json::Value| {
        events
            .iter()
            .find(|event| event["name"] == "process_name" && event["pid"] == *pid)
            .map(|event| event["args"]["name"].clone())
            .expect("every process is named")
    };
    let mut exported: Vec<_> = events
        .iter()
        .filter(|event| event["ph"] == "X" && event["cat"] == "ProducedFrame")
        .map(|event| {
            (
                process_name(&event["pid"]),
                event["args"]["presentation"].clone(),
            )
        })
        .collect();
    exported.dedup();
    let expected: Vec<_> = partitions
        .iter()
        .map(|(runtime, presentation)| {
            (
                serde_json::json!(format!(
                    "FLUI runtime {:#x}",
                    runtime.expect("named").as_u64()
                )),
                serde_json::json!(presentation.expect("named").as_u64()),
            )
        })
        .collect();
    exported.sort_by_key(|(process, _)| process.to_string());
    let mut expected = expected;
    expected.sort_by_key(|(process, _)| process.to_string());
    assert_eq!(exported, expected);
}

/// A produced frame carries the timings, outcome and inputs of its telemetry, and a GPU time
/// joins the frame its runtime, presentation and number name: that frame's trace event carries
/// it as `gpu_us`, and every other frame carries none (ADR-0388). The headless sink measures no
/// GPU time, so the time is traced here in the runtime's `frame_gpu_time` shape, naming a frame
/// the runtime really produced.
///
/// Fails when the capture does not admit the `frame_gpu_time` event, or joins it by frame number
/// alone.
#[test]
fn a_timed_frame_carries_its_gpu_time_into_the_trace() {
    let capture = Capture::new();
    let timeline = Timeline::over(&capture);
    crate::profiler::capturing(&capture, || {
        let _first = pumped_host(2);
        let _second = pumped_host(1);
    });
    let produced = capture.produced_frames();
    let timed: ProducedFrame = produced
        .first()
        .cloned()
        .expect("the first host produced frames");
    assert!(
        produced
            .iter()
            .any(|frame| frame.runtime() != timed.runtime() && frame.number() == timed.number()),
        "another runtime's frame has the same number: {produced:?}"
    );
    for frame in &produced {
        assert_eq!(frame.outcome(), FrameOutcome::Presented);
        assert!(frame.segment() >= frame.build(), "{frame:?}");
        assert_eq!(frame.gpu_time(), None, "no time has arrived yet");
    }
    crate::profiler::capturing(&capture, || {
        tracing::trace!(
            target: "flui.frame",
            event = "frame_gpu_time",
            ui_runtime_id = timed.runtime().as_u64(),
            presentation = timed.presentation().as_u64(),
            frame_id = timed.number().get(),
            epoch = 1_u64,
            gpu_us = 420_u64,
            "frame GPU time"
        );
    });

    let trace: serde_json::Value =
        serde_json::from_str(&timeline.export_chrome_trace()).expect("the export is JSON");
    let gpu: Vec<_> = trace["traceEvents"]
        .as_array()
        .expect("traceEvents")
        .iter()
        .filter(|event| event["cat"] == "ProducedFrame")
        .map(|event| {
            (
                event["pid"].clone(),
                event["args"]["frame_id"].as_u64(),
                event["args"]["gpu_us"].as_u64(),
            )
        })
        .filter(|(_, _, gpu)| gpu.is_some())
        .collect();
    assert_eq!(gpu.len(), 1, "one frame was timed: {gpu:?}");
    assert_eq!(gpu[0].1, Some(timed.number().get()));
    assert_eq!(gpu[0].2, Some(420));
    assert_eq!(
        capture
            .produced_frames_of(timed.runtime())
            .first()
            .and_then(ProducedFrame::gpu_time),
        Some(Duration::from_micros(420))
    );
}

#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn raster_executor_gpu_telemetry_flows_into_runtime_frame_report_and_devtools() {
    use std::sync::Arc;

    use flui_engine::{
        Error as EngineError, GpuContext, RasterExecutor,
        executor::{FrameStatus, RasterCommand, RasterSender, SlotConfig, SlotId, SlotTarget},
        wgpu,
    };
    use flui_painting::{
        paint::{FragmentProgram, Paint, Shader},
        styling::Color,
    };
    use flui_runtime::{
        sink::{FrameSettlement, FrameSink, Settled, SubmitVerdict},
        ui_runtime::UiRuntime,
    };
    use flui_sdk::{
        foundation::{
            FrameEpoch, FrameStamp, ManualClock, PresentationAddress,
            geometry::{DeviceSize, Rect},
        },
        painting::{CustomPaintContext, CustomPainter},
        widgets::{CustomPaint, Text},
    };
    use flui_testing::FrameReport;

    #[derive(Debug)]
    struct ShaderAndBoxPainter {
        program: FragmentProgram,
    }

    impl CustomPainter for ShaderAndBoxPainter {
        fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
            let size = ctx.size();
            ctx.canvas().draw_rect(
                Rect::from_xywh(0.0, 0.0, size.width.max(64.0), size.height.max(64.0)),
                &Paint::fill(Color::WHITE).with_shader(Shader::fragment(self.program.shader())),
            );
        }

        fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
            false
        }
    }

    struct ThreadedGpuSink {
        sender: RasterSender,
        slot: SlotId,
        address: PresentationAddress,
        size: (u32, u32),
    }

    impl FrameSink for ThreadedGpuSink {
        fn surface_size(&mut self) -> (u32, u32) {
            self.size
        }

        fn in_flight_limit(&mut self) -> std::num::NonZeroUsize {
            std::num::NonZeroUsize::new(2).expect("non-zero limit")
        }

        fn submit(
            &mut self,
            epoch: FrameEpoch,
            publication: flui_layer::ScenePublication,
        ) -> SubmitVerdict {
            let generation = self
                .sender
                .slot_status(self.slot)
                .expect("slot attached")
                .required_generation;
            self.sender
                .send(RasterCommand::Frame {
                    slot: self.slot,
                    snapshot: flui_layer::SceneSnapshot::from_version(
                        FrameStamp::new(self.address, epoch, generation),
                        publication.base,
                        flui_layer::DamageRegion::Full(flui_layer::FullReason::FirstFrame),
                        publication.scene,
                    ),
                })
                .expect("queue frame on RasterExecutor");
            SubmitVerdict::Queued
        }

        fn take_gpu_times(&mut self, into: &mut Vec<flui_sdk::foundation::GpuFrameTime>) {
            let _ = self.sender.drain_gpu_times(self.slot, into);
        }
    }

    let display = Arc::new(flui_engine::testing::FakeDisplay);
    let init = match pollster::block_on(GpuContext::bootstrap(display, None)) {
        Ok(init) => init,
        Err(EngineError::NoSupportedGpu { .. } | EngineError::GpuUnavailable) => {
            assert!(
                std::env::var_os("FLUI_REQUIRE_GPU").is_none(),
                "FLUI_REQUIRE_GPU is set, but GpuContext::bootstrap found no adapter"
            );
            return;
        }
        Err(other) => panic!("GpuContext::bootstrap failed: {other}"),
    };

    let (settled_tx, settled_rx) = std::sync::mpsc::channel::<()>();
    let (_executor_handle, sender) = RasterExecutor::spawn(
        init.context,
        Arc::new(flui_sdk::foundation::SystemClock),
        move || {
            let _ = settled_tx.send(());
        },
        None,
    )
    .expect("spawn threaded RasterExecutor");

    let mut clock = ManualClock::new();
    let mut runtime = UiRuntime::for_test();

    let program = FragmentProgram::try_new(
        "e2e_telemetry_shader",
        "fn flui_fragment(_fc: vec2<f32>, uv: vec2<f32>) -> vec4<f32> {
            return vec4<f32>(uv.x, 0.4, uv.y, 1.0);
        }",
        0,
    )
    .expect("valid fragment shader");
    let root = CustomPaint::new()
        .painter(ShaderAndBoxPainter { program })
        .child(Text::new("End-to-end GPU telemetry"));
    runtime
        .attach_root_widget(&root)
        .expect("attach root widget");

    let address = PresentationAddress {
        ui_runtime_id: runtime.id(),
        presentation_id: runtime.presentation_id(),
    };
    let slot = sender.mint_slot().expect("mint offscreen slot");
    sender
        .send(RasterCommand::Attach {
            slot,
            address,
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(160, 120),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::default(),
        })
        .expect("attach offscreen slot");
    // Wait for attach turn to finish.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while sender
        .slot_status(slot)
        .is_none_or(|s| s.phase != flui_engine::executor::SlotPhase::Attached)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for threaded RasterExecutor slot attach"
        );
        std::thread::sleep(Duration::from_millis(2));
    }

    let mut sink = ThreadedGpuSink {
        sender: sender.clone(),
        slot,
        address,
        size: (160, 120),
    };

    let capture = Capture::new();
    let timeline = Timeline::over(&capture);
    let mut executor_outcomes = Vec::new();

    crate::profiler::capturing(&capture, || {
        let _pump = runtime.pump(&mut clock, &mut sink);
        settled_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("threaded RasterExecutor settles frame");
        assert_eq!(sender.drain_outcomes(slot, &mut executor_outcomes), 1);
        let outcome = executor_outcomes[0];
        assert_eq!(outcome.status, FrameStatus::Presented);
        let applied = runtime.settle_frame(
            FrameSettlement::new(outcome.address, outcome.epoch, SubmitVerdict::Presented)
                .counters(outcome.counters),
        );
        assert_eq!(applied, Settled::Applied);
    });

    let expected = executor_outcomes[0]
        .counters
        .expect("GPU frame must produce RasterCounters");
    assert!(
        expected.gpu.draws >= 2,
        "shader fill + glyph batch: {expected:?}"
    );
    assert!(expected.gpu.pipeline_binds >= 2, "{expected:?}");
    assert!(expected.gpu.render_passes >= 1, "{expected:?}");
    assert!(
        expected.pipeline_builds >= 1,
        "un-precompiled FragmentProgram must report mid-frame pipeline_builds: {expected:?}"
    );
    assert!(
        expected.glyph_atlas_occupancy_permille > 0,
        "shaped Text must populate glyph_atlas_occupancy_permille: {expected:?}"
    );
    assert!(expected.raster_cpu_us > 0, "{expected:?}");

    // 1. Verify UiRuntime / FrameSnapshot carries exact RasterCounters.
    let snapshot = runtime
        .latest_frame_snapshot(runtime.presentation_id())
        .expect("recorded FrameSnapshot");
    assert_eq!(snapshot.raster, Some(expected));

    // 2. Verify flui_testing::FrameReport carries exact RasterCounters.
    let mut report = FrameReport::default();
    report.record_snapshot(&snapshot);
    assert_eq!(report.raster, Some(expected));

    // 3. Verify flui_devtools::Capture ProducedFrame carries exact RasterCounters,
    //    each holder's bytes included.
    let produced = capture.produced_frames_of(runtime.id());
    assert_eq!(produced.len(), 1, "{produced:?}");
    assert_eq!(produced[0].raster(), Some(expected));

    // 4. Verify Chrome DevTools trace export carries exact GPU telemetry args.
    let trace: serde_json::Value =
        serde_json::from_str(&timeline.export_chrome_trace()).expect("Chrome trace JSON");
    let frame_event = trace["traceEvents"]
        .as_array()
        .expect("traceEvents")
        .iter()
        .find(|ev| ev["cat"] == "ProducedFrame")
        .expect("ProducedFrame trace event");
    let args = &frame_event["args"];
    assert_eq!(args["draws"].as_u64(), Some(expected.gpu.draws));
    assert_eq!(
        args["pipeline_binds"].as_u64(),
        Some(expected.gpu.pipeline_binds)
    );
    assert_eq!(
        args["render_passes"].as_u64(),
        Some(expected.gpu.render_passes)
    );
    assert_eq!(
        args["pipeline_builds"].as_u64(),
        Some(u64::from(expected.pipeline_builds))
    );
    assert_eq!(
        args["glyph_atlas_occupancy_permille"].as_u64(),
        Some(u64::from(expected.glyph_atlas_occupancy_permille))
    );
    assert_eq!(args["inbox_wait_us"].as_u64(), Some(expected.inbox_wait_us));
    assert_eq!(args["raster_cpu_us"].as_u64(), Some(expected.raster_cpu_us));
}

/// Every raster counter an inline sink reports for the frame it presented rides the frame's
/// `frame_telemetry` event, the captured [`ProducedFrame`] and the Chrome trace args under its
/// own key. Every counter is distinct, so a key read into another field, or one the trace leaves
/// out, shows; a phase the frame did not run reaches neither as a time.
///
/// Fails when the runtime does not take the inline sink's counters
/// (`FrameSink::take_raster_counters`) before it records the frame, and when the capture or the
/// timeline maps a key onto another field.
#[cfg(not(any(target_os = "android", target_os = "ios", target_arch = "wasm32")))]
#[test]
fn every_raster_counter_an_inline_sink_reports_reaches_the_produced_frame_and_the_trace() {
    use flui_sdk::foundation::geometry::{Point, Rect};
    use flui_sdk::foundation::{
        GpuWork, LayerFault, LeftOut, MemoryHolderKind, PhaseTime, RasterCounters,
    };

    let mut counters = RasterCounters::default();
    counters.nodes_entered = 1;
    counters.cull_tests = 2;
    counters.chunks_recorded = 3;
    counters.region_passes = 4;
    counters.recording_cache_hits = 5;
    counters.recording_cache_evictions = 6;
    counters.memory.pinned = 7;
    counters.memory.cache = 8;
    counters.memory.transient = 9;
    counters.memory.retained = 10;
    counters.memory.budget = 11;
    counters.pipeline_builds = 12;
    counters.glyph_atlas_occupancy_permille = 13;
    counters.texture_atlas_occupancy_permille = 14;
    counters.inbox_wait_us = 15;
    counters.raster_cpu_us = 16;
    counters.gpu = GpuWork::default()
        .render_passes(17)
        .pipeline_binds(18)
        .bind_group_binds(19)
        .draws(20)
        .texture_copies(21)
        .clip_masks(22)
        .multisample_passes(23)
        .sample_downgrades(24)
        .texture_creations(25)
        .bind_group_creations(95)
        .uploaded_bytes(94)
        .copied_bytes(101)
        .resolved_bytes(102);
    counters.ktx2_levels_decoded = 26;
    counters.ktx2_images_refused = 27;
    counters.memory.overrun = 28;
    for (bytes, kind) in (29_u64..).zip(MemoryHolderKind::ALL) {
        counters.memory = counters.memory.with_holder(kind, bytes);
    }
    counters.chunks_left_out = 98;
    counters.first_left_out = Some(LeftOut::new(
        LayerFault::External,
        Rect::from_min_max(Point::new(12, 24), Point::new(48, 72)),
    ));
    counters.color_glyphs_unplaced = 99;
    counters.svg_glyphs_drawn_as_fallback = 97;
    counters.dashed_strokes_drawn_solid = 96;
    counters.scene3d_viewports_clamped = 98;
    counters.shader_images_missing = 95;
    // An offscreen frame's steps: it plans, blits, draws no overlay and
    // presents nothing, so those four stay unrun.
    counters.phases.record = PhaseTime::Micros(91);
    counters.phases.lower = PhaseTime::Micros(92);
    counters.phases.replay = PhaseTime::Micros(93);
    counters.phases.submit = PhaseTime::Micros(94);

    let mut host = HeadlessHost::new(HeadlessWindow::new(64, 64));
    host.attach(&SizedBox::new(32.0, 32.0))
        .expect("the box attaches");
    host.report_raster_counters(counters);
    let capture = Capture::new();
    let timeline = Timeline::over(&capture);
    crate::profiler::capturing(&capture, || {
        let _outcome = host.pump(Duration::from_millis(16));
    });

    let produced = capture.produced_frames();
    assert_eq!(produced.len(), 1, "{produced:?}");
    assert_eq!(produced[0].raster(), Some(counters));

    let trace: serde_json::Value =
        serde_json::from_str(&timeline.export_chrome_trace()).expect("the export is JSON");
    let frame_event = trace["traceEvents"]
        .as_array()
        .expect("traceEvents")
        .iter()
        .find(|event| event["cat"] == "ProducedFrame")
        .expect("the frame's trace event");
    let args = &frame_event["args"];
    let keys = [
        "nodes_entered",
        "cull_tests",
        "chunks_recorded",
        "region_passes",
        "recording_cache_hits",
        "recording_cache_evictions",
        "memory_pinned_bytes",
        "memory_cache_bytes",
        "memory_transient_bytes",
        "memory_retained_bytes",
        "memory_budget_bytes",
        "pipeline_builds",
        "glyph_atlas_occupancy_permille",
        "texture_atlas_occupancy_permille",
        "inbox_wait_us",
        "raster_cpu_us",
        "render_passes",
        "pipeline_binds",
        "bind_group_binds",
        "draws",
        "texture_copies",
        "clip_masks",
        "multisample_passes",
        "sample_downgrades",
        "texture_creations",
        "ktx2_levels_decoded",
        "ktx2_images_refused",
    ];
    for (value, key) in (1_u64..).zip(keys) {
        assert_eq!(args[key].as_u64(), Some(value), "{key}: {args}");
    }
    assert_eq!(args["bind_group_creations"].as_u64(), Some(95), "{args}");
    assert_eq!(args["uploaded_bytes"].as_u64(), Some(94), "{args}");
    assert_eq!(args["copied_bytes"].as_u64(), Some(101), "{args}");
    assert_eq!(args["resolved_bytes"].as_u64(), Some(102), "{args}");
    assert_eq!(args["chunks_left_out"].as_u64(), Some(98), "{args}");
    assert_eq!(
        args["first_left_out_kind"].as_str(),
        Some("external"),
        "{args}"
    );
    assert_eq!(args["first_left_out_x"].as_i64(), Some(12), "{args}");
    assert_eq!(args["first_left_out_y"].as_i64(), Some(24), "{args}");
    assert_eq!(args["first_left_out_width"].as_i64(), Some(36), "{args}");
    assert_eq!(args["first_left_out_height"].as_i64(), Some(48), "{args}");
    assert_eq!(args["color_glyphs_unplaced"].as_u64(), Some(99), "{args}");
    assert_eq!(
        args["svg_glyphs_drawn_as_fallback"].as_u64(),
        Some(97),
        "{args}"
    );
    assert_eq!(
        args["dashed_strokes_drawn_solid"].as_u64(),
        Some(96),
        "{args}"
    );
    assert_eq!(
        args["scene3d_viewports_clamped"].as_u64(),
        Some(98),
        "{args}"
    );
    assert_eq!(args["shader_images_missing"].as_u64(), Some(95), "{args}");
    assert_eq!(args["memory_overrun_bytes"].as_u64(), Some(28), "{args}");
    for (value, kind) in (29_u64..).zip(MemoryHolderKind::ALL) {
        let key = format!("memory_{}_bytes", kind.name());
        assert_eq!(args[key.as_str()].as_u64(), Some(value), "{key}: {args}");
    }
    for (key, value) in [
        ("raster_record_us", 91),
        ("raster_lower_us", 92),
        ("raster_replay_us", 93),
        ("raster_submit_us", 94),
    ] {
        assert_eq!(args[key].as_u64(), Some(value), "{key}: {args}");
    }
    for key in [
        "raster_plan_us",
        "raster_blit_us",
        "raster_overlay_us",
        "raster_present_us",
    ] {
        assert!(
            args.get(key).is_none(),
            "a step not run has no {key}: {args}"
        );
    }
}
