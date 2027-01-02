//! The timestamp ring's discard, its entries' ownership across a frame's
//! exits, where its resolve and copy go, and its arm generations.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

#[cfg(feature = "testing")]
use flui_foundation::{FrameEpoch, GpuPassTime};

#[cfg(feature = "testing")]
use super::{ENTRY_BYTES, PASS_PAIRS, TimestampedFrame};
use super::{
    MAP_DONE, MAP_DROPPED, MAP_FAILED, MAP_PENDING, MapCallbackGuard, RING, Use, duration_of,
    kept_pair,
};

#[test]
fn map_callback_guard_marks_dropped_only_when_unsettled() {
    let state = Arc::new(AtomicU8::new(MAP_PENDING));
    let guard = MapCallbackGuard::new(Arc::clone(&state), MAP_DROPPED);
    drop(guard);
    assert_eq!(state.load(Ordering::Acquire), MAP_DROPPED);

    let settled_done = Arc::new(AtomicU8::new(MAP_PENDING));
    MapCallbackGuard::new(Arc::clone(&settled_done), MAP_DROPPED).settle(MAP_DONE);
    assert_eq!(settled_done.load(Ordering::Acquire), MAP_DONE);

    let settled_failed = Arc::new(AtomicU8::new(MAP_PENDING));
    MapCallbackGuard::new(Arc::clone(&settled_failed), MAP_DROPPED).settle(MAP_FAILED);
    assert_eq!(settled_failed.load(Ordering::Acquire), MAP_FAILED);
}

#[test]
fn ticks_convert_through_the_queues_period() {
    assert_eq!(
        duration_of(1_000, 1.0),
        Some(std::time::Duration::from_micros(1))
    );
    assert_eq!(
        duration_of(500, 40.0),
        Some(std::time::Duration::from_micros(20)),
        "a 40 ns tick, as some mobile GPUs report"
    );
    assert_eq!(duration_of(10, 0.0), None, "no period, no time");
    assert_eq!(duration_of(10, f64::NAN), None);
}

/// A stamp is a little-endian word at its index, and a pair is a time only
/// when both stamps were written and the second is later: a stamp of 0
/// (never written, or a counter that reads zeros, as Metal 4's do in
/// gfx-rs/wgpu#9414), an equal pair (a quantized browser clock) and a later
/// stamp below the first (a counter reset between them) are discarded.
///
/// Red-check: keep a pair with a stamp of 0, and the `begin = 0, end > 0` case
/// answers a time.
/// ```diff
/// src/device/timestamps.rs
/// -    if begin == 0 || end == 0 {
/// +    if false {
/// ```
#[test]
fn the_ticks_are_the_second_stamp_less_the_first() {
    let mut bytes = [0_u8; 24];
    bytes[8..16].copy_from_slice(&0x0102_u64.to_le_bytes());
    bytes[16..].copy_from_slice(&0x0304_u64.to_le_bytes());
    assert_eq!(super::stamp(&bytes, 1), Some(0x0102), "little-endian");
    assert_eq!(super::stamp(&bytes, 2), Some(0x0304));
    assert_eq!(super::stamp(&bytes, 3), None, "past the readback");

    let cases = [
        ((1_000, 1_250), Some(250)),
        ((0, 1_250), None),
        ((1_000, 0), None),
        ((0, 0), None),
        ((7, 7), None),
        ((9, 3), None),
    ];
    for ((begin, end), kept) in cases {
        assert_eq!(kept_pair(begin, end), kept, "({begin}, {end})");
    }
}

/// A frame of resolved stamps: a begin and an end for each pass.
#[cfg(feature = "testing")]
fn resolved(passes: &[(u64, u64)]) -> [u8; ENTRY_BYTES as usize] {
    let mut bytes = [0_u8; ENTRY_BYTES as usize];
    let stamps = passes.iter().flat_map(|&pair| <[u64; 2]>::from(pair));
    for (at, stamp) in stamps.enumerate() {
        bytes[at * 8..at * 8 + 8].copy_from_slice(&stamp.to_le_bytes());
    }
    bytes
}

#[cfg(feature = "testing")]
fn stamped(epoch: u64, generation: u64, passes: u32) -> TimestampedFrame {
    TimestampedFrame {
        epoch: FrameEpoch::from_raw(epoch),
        generation,
        passes,
        overflowed: false,
        offered: true,
        sequence: 0,
        faulted: false,
        submitted_at: Some(web_time::Instant::now()),
    }
}

/// A pass the driver left without a stamp, and one more than the frame has
/// pairs for, are told as missing, so that a reader does not take what is
/// left for the whole frame.
#[cfg(feature = "testing")]
#[test]
fn a_pass_without_a_time_leaves_the_list_incomplete() {
    let submitted_at = web_time::Instant::now();
    let list = |timestamped_frame: TimestampedFrame, passes: &[(&'static str, u64, u64)]| {
        super::pass_times(timestamped_frame, submitted_at, passes.iter().copied(), 1.0)
    };
    let labels = |times: &flui_foundation::GpuPassTimes| -> Vec<&'static str> {
        times.passes.iter().map(|pass| pass.label).collect()
    };

    let whole = list(stamped(3, 0, 2), &[("second", 30, 40), ("first", 10, 20)]);
    assert!(whole.is_complete);
    assert_eq!(whole.epoch, FrameEpoch::from_raw(3));
    assert_eq!(whole.submitted_at, submitted_at);
    assert_eq!(labels(&whole), ["first", "second"], "in the order they ran");
    assert_eq!(whole.passes[1].begin, std::time::Duration::from_nanos(20));

    let unstamped = list(stamped(3, 0, 2), &[("first", 10, 20), ("lost", 0, 0)]);
    assert!(!unstamped.is_complete);
    assert_eq!(labels(&unstamped), ["first"]);

    let crowded = TimestampedFrame {
        overflowed: true,
        ..stamped(3, 0, 1)
    };
    assert!(!list(crowded, &[("first", 10, 20)]).is_complete);

    let none = list(stamped(3, 0, 1), &[("lost", 0, 0)]);
    assert!(none.passes.is_empty() && !none.is_complete);
}

/// A ring on the no-op backend, which offers timestamp queries, so the
/// ring's bookkeeping runs on a host without a GPU.
#[cfg(feature = "testing")]
fn noop_ring() -> Box<super::GpuTimestamps> {
    noop_ring_and_queue().0
}

/// [`noop_ring`] with its device's queue, which has to live for a command
/// encoder to be made.
#[cfg(feature = "testing")]
fn noop_ring_and_queue() -> (Box<super::GpuTimestamps>, Arc<wgpu::Queue>) {
    let (device, queue) =
        crate::tests::support::noop_device_and_queue_with(wgpu::Features::TIMESTAMP_QUERY);
    let ring = super::GpuTimestamps::try_new(&device, &queue).expect("a timestamp ring");
    (ring, queue)
}

/// A device without `TIMESTAMP_QUERY` builds no ring, so it creates no query
/// set and none of the ring's buffers; the same adapter's device with the
/// feature builds one.
///
/// Red-check: drop the feature check from `GpuTimestamps::try_new`, and it asks a
/// device without the feature for timestamp queries.
/// ```diff
/// src/device/timestamps.rs
/// -        if !device.features().contains(wgpu::Features::TIMESTAMP_QUERY) {
/// +        if false {
/// ```
#[cfg(feature = "testing")]
#[test]
fn a_device_without_timestamp_queries_builds_no_ring() {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    assert!(super::GpuTimestamps::try_new(&device, &queue).is_none());
    let _ = noop_ring();
}

/// Reads one frame of `passes` back into entry 0 of `ring`, whose passes in
/// `undrawn` issued no draw, and answers the ticks published for it.
#[cfg(feature = "testing")]
fn read_frame(
    ring: &mut super::GpuTimestamps,
    passes: &[(u64, u64)],
    undrawn: &[usize],
) -> Option<u128> {
    ring.entries[0].drawn_passes.clear();
    for pair in (0..passes.len()).filter(|pair| !undrawn.contains(pair)) {
        ring.entries[0].drawn_passes.mark(pair);
    }
    let count = u32::try_from(passes.len()).expect("a few passes");
    ring.read(0, stamped(1, 0, count), &resolved(passes));
    ring.take().map(|time| time.gpu.as_nanos())
}

/// A frame's time runs from the earliest begin to the latest end of its
/// passes, in whatever order they ran, and is absent as soon as a stamp it
/// rests on is missing: a frame timed without the pass that ended last would
/// come out short.
///
/// Red-check: take the first pass's begin and the last pass's end, and the
/// overlapping passes answer 300; skip a missing end whoever's it is, and the
/// drawn pass without one answers 100.
/// ```diff
/// src/device/timestamps.rs
/// -            first = first.min(begin);
/// +            first = if pair == 0 { begin } else { first };
/// @@
/// -                Some(end) if end >= begin => last = last.max(end),
/// +                Some(end) if end >= begin => last = end,
/// ```
/// ```diff
/// src/device/timestamps.rs
/// -                None if !self.entries[index].drawn_passes.has(pair) => {}
/// +                None => {}
/// ```
#[cfg(feature = "testing")]
#[test]
fn a_frames_time_is_the_span_of_its_stamps() {
    const ERROR: u64 = u64::MAX;
    // (case, the passes' stamps, the passes that drew nothing, the time)
    type Case<'a> = (&'a str, &'a [(u64, u64)], &'a [usize], Option<u128>);
    let cases: [Case<'_>; 11] = [
        ("one pass", &[(100, 350)], &[], Some(250)),
        (
            "side by side",
            &[(200, 900), (100, 400), (300, 500)],
            &[],
            Some(800),
        ),
        (
            "a clear without an end",
            &[(100, 0), (150, 400)],
            &[0],
            Some(300),
        ),
        (
            "a drawn pass without an end",
            &[(100, 200), (150, 0)],
            &[],
            None,
        ),
        (
            "a drawn pass with an error for its end",
            &[(100, 200), (150, ERROR)],
            &[],
            None,
        ),
        ("a pass without a begin", &[(0, 200), (150, 400)], &[], None),
        (
            "a clear without a begin",
            &[(ERROR, 0), (150, 400)],
            &[0],
            None,
        ),
        (
            "an end before its begin",
            &[(100, 200), (300, 250)],
            &[],
            None,
        ),
        (
            "a quantized pass beside a longer one",
            &[(100, 100), (100, 300)],
            &[],
            Some(200),
        ),
        (
            "a frame shorter than the clock's quantum",
            &[(100, 100)],
            &[],
            None,
        ),
        ("clears alone", &[(100, 0)], &[0], None),
    ];
    for (case, passes, undrawn, time) in cases {
        let mut ring = noop_ring();
        let period = ring.period_ns;
        assert!(
            (period - 1.0).abs() < f64::EPSILON,
            "the no-op queue ticks in nanoseconds"
        );
        assert_eq!(read_frame(&mut ring, passes, undrawn), time, "{case}");
    }
}

/// A query that still holds what the entry's last frame left was not written
/// by this one: Metal resets no query. The begin of an older frame would make
/// the time several frames long.
///
/// Red-check: drop the comparison with `previous` from `written`, and the second
/// frame answers 8,300.
/// ```diff
/// src/device/timestamps.rs
/// -    (value != 0 && value != u64::MAX && previous.get(index) != Some(&value)).then_some(value)
/// +    (value != 0 && value != u64::MAX).then_some(value)
/// ```
#[cfg(feature = "testing")]
#[test]
fn a_stamp_left_by_an_earlier_frame_is_not_this_frames() {
    let mut ring = noop_ring();
    assert_eq!(
        read_frame(&mut ring, &[(1_000, 1_200), (1_100, 1_300)], &[]),
        Some(300)
    );
    assert_eq!(
        read_frame(&mut ring, &[(1_000, 9_200), (9_100, 9_300)], &[]),
        None,
        "the first pass's begin is the earlier frame's"
    );
    assert_eq!(
        read_frame(&mut ring, &[(20_000, 20_200), (20_100, 20_300)], &[]),
        Some(300),
        "the frame after it is timed"
    );

    // A faulted frame publishes nothing, and its stamps are still the ones
    // the next frame is told from.
    let faulted = TimestampedFrame {
        faulted: true,
        ..stamped(1, 0, 1)
    };
    ring.read(0, faulted, &resolved(&[(30_000, 30_200)]));
    assert_eq!(read_frame(&mut ring, &[(30_000, 40_200)], &[]), None);

    // Queries nobody read back: a frame says what its own queries hold, and
    // a longer one after it has queries still unknown.
    ring.entries[0].last.forget();
    assert_eq!(read_frame(&mut ring, &[(50_000, 50_200)], &[]), None);
    assert_eq!(read_frame(&mut ring, &[(60_000, 60_200)], &[]), Some(200));
    assert_eq!(
        read_frame(&mut ring, &[(70_000, 70_200), (45_000, 70_300)], &[]),
        None,
        "the second begin may be the unread frame's"
    );
    assert_eq!(
        read_frame(&mut ring, &[(80_000, 80_200), (80_100, 80_300)], &[]),
        Some(300)
    );
}

/// An entry forgets what its queries hold when the queue may have run a frame
/// whose stamps nobody reads, and keeps it when the frame never reached the
/// queue.
///
/// Red-check: drop any one `forget` from `claim` or `collect`, and its case still
/// knows every query.
/// ```diff
/// src/device/timestamps.rs
///                  if matches!(entry.in_use, Use::Encoded(timestamped_frame) if timestamped_frame.offered)
///                  {
/// -                    entry.last.forget();
/// ```
/// ```diff
/// src/device/timestamps.rs
///                  MAP_FAILED => {
/// -                    entry.last.forget();
/// ```
/// ```diff
/// src/device/timestamps.rs
///                  MAP_DROPPED => {
/// -                    entry.last.forget();
/// ```
#[cfg(feature = "testing")]
#[test]
fn an_entry_forgets_stamps_that_nobody_read() {
    let every = 2 * PASS_PAIRS;
    let mut ring = noop_ring();
    for (state, case) in [
        (MAP_FAILED, "a failed mapping"),
        (MAP_DROPPED, "a dropped callback"),
    ] {
        ring.entries[0].last = super::LastStamps::unwritten();
        ring.entries[0].mapped.store(state, Ordering::Release);
        ring.entries[0].in_use = Use::Submitted(stamped(1, 0, 1));
        ring.collect();
        assert_eq!(ring.entries[0].last.known, 0, "{case}");
        assert_eq!(ring.entries[0].in_use, Use::Free, "{case}");
    }
    for (offered, known) in [(true, 0), (false, every)] {
        ring.entries[0].last = super::LastStamps::unwritten();
        ring.entries[0].in_use = Use::Encoded(TimestampedFrame {
            offered,
            ..stamped(1, 0, 1)
        });
        assert_eq!(ring.claim(FrameEpoch::from_raw(2)), Some(0));
        assert_eq!(
            ring.entries[0].last.known, known,
            "an unwound frame, offered to the queue: {offered}"
        );
        ring.entries[0].in_use = Use::Free;
    }
}

/// A pass tells its entry that it drew, by either draw call and from another
/// encoder as a scene's worker does; one that only clears does not. A drawn
/// pass owes its end, so a missing one makes the frame untimed.
///
/// Red-check: leave the entry unmarked when a pass that drew ends, or forget the
/// draw in either draw call, and the pass counts as a clear.
/// ```diff
/// src/device/encoder.rs
/// -            stamp.mark_drawn();
/// ```
/// ```diff
/// src/device/encoder.rs
/// -        self.drew = true;
///          bump(&mut self.work.draws);
/// ```
/// ```diff
/// src/device/encoder.rs
/// -        self.drew = true;
///          self.pass.draw_indexed(indices, base_vertex, instances);
/// ```
#[cfg(feature = "testing")]
#[test]
fn a_pass_that_draws_owes_its_end() {
    let (mut ring, _queue) = noop_ring_and_queue();
    let device = ring.device.clone();
    let view = crate::tests::support::create_target(
        &device,
        "Drawn Passes",
        1,
        1,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    )
    .1;
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0513 §1: the test draws with a pipeline of its own"
    )]
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(
            "@vertex fn v() -> @builtin(position) vec4f { return vec4f(); }
             @fragment fn f() -> @location(0) vec4f { return vec4f(); }"
                .into(),
        ),
    });
    #[expect(
        clippy::disallowed_methods,
        reason = "ADR-0513 §1: the test draws with a pipeline of its own"
    )]
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: None,
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: None,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: None,
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::TextureFormat::Rgba8Unorm.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    let indices = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 12,
        usage: wgpu::BufferUsages::INDEX,
        mapped_at_creation: false,
    });
    let desc = wgpu::RenderPassDescriptor {
        label: None,
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
            resolve_target: None,
            depth_slice: None,
            ops: wgpu::Operations {
                load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    };

    let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
    let timed = ring
        .begin(&mut encoder, FrameEpoch::from_raw(1))
        .expect("a free entry");
    clear_pass(&mut encoder, &view);
    {
        let mut pass = encoder.begin_render_pass("Test Pass", &desc);
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    }
    {
        let mut pass = encoder.begin_render_pass("Test Pass", &desc);
        pass.set_pipeline(&pipeline);
        pass.set_index_buffer(indices.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..3, 0, 0..1);
    }
    let reserved = encoder.reserve_pass("");
    let mut worker = crate::device::encoder::FrameEncoder::new(&device, None);
    {
        let mut pass = worker.begin_reserved_pass(reserved, &desc);
        pass.set_pipeline(&pipeline);
        pass.draw(0..3, 0..1);
    }
    let timed = ring.close_frame(&mut encoder, timed).expect("four passes");
    let drawn = &ring.entries[timed.0].drawn_passes;
    assert_eq!(
        [0, 1, 2, 3].map(|pair| drawn.has(pair)),
        [false, true, true, true],
        "a clear, a draw, an indexed draw, a draw on another encoder"
    );
}

/// Begins a pass over one texel of `view`, drawing nothing.
#[cfg(feature = "testing")]
fn clear_pass(encoder: &mut crate::device::encoder::FrameEncoder, view: &wgpu::TextureView) {
    let _pass = encoder.begin_render_pass(
        "Test Pass",
        &wgpu::RenderPassDescriptor {
            label: None,
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view,
                resolve_target: None,
                depth_slice: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        },
    );
}

/// A frame with more passes than an entry has pairs is submitted and read
/// back as any other, and has no time: one of the passes without a stamp may
/// have ended last. The pass that found no pair is still recorded.
///
/// Red-check: time a frame whose passes overflowed, and it is timed without its
/// last pass.
/// ```diff
/// src/device/timestamps.rs
/// -        if timestamped_frame.overflowed {
/// +        if false {
/// ```
#[cfg(feature = "testing")]
#[test]
fn a_frame_with_more_passes_than_pairs_has_no_time() {
    let (mut ring, _queue) = noop_ring_and_queue();
    let view = crate::tests::support::create_target(
        &ring.device,
        "Many Passes",
        1,
        1,
        wgpu::TextureFormat::Rgba8Unorm,
        wgpu::TextureUsages::RENDER_ATTACHMENT,
    )
    .1;
    for (passes, overflowed) in [(PASS_PAIRS, false), (PASS_PAIRS + 1, true)] {
        let mut encoder = crate::device::encoder::FrameEncoder::new(&ring.device, None);
        let timed = ring
            .begin(&mut encoder, FrameEpoch::from_raw(1))
            .expect("a free entry");
        for _ in 0..passes {
            clear_pass(&mut encoder, &view);
        }
        assert_eq!(encoder.work().render_passes, passes as u64);
        let timed = ring.close_frame(&mut encoder, timed).expect("a pass began");
        let Use::Encoded(timestamped_frame) = ring.entries[timed.0].in_use else {
            panic!("a closed frame is encoded");
        };
        assert_eq!(timestamped_frame.passes as usize, PASS_PAIRS);
        assert_eq!(timestamped_frame.overflowed, overflowed, "{passes} passes");
        let stamps: Vec<(u64, u64)> = (0..PASS_PAIRS as u64)
            .map(|pass| (1_000 + pass, 2_000 + pass))
            .collect();
        ring.entries[timed.0].last = super::LastStamps::unwritten();
        ring.read(timed.0, timestamped_frame, &resolved(&stamps));
        assert_eq!(ring.take().is_none(), overflowed, "{passes} passes");
        ring.abandon(timed);
    }
}

/// A frame that begins no pass, as one that only copies the retained image
/// into its window does, gives its entry back with the readback it had: it
/// queued no mapping, so nothing of it can still arrive.
///
/// Red-check: keep the entry encoded in `close_frame` when no pass took a pair,
/// and the last frame's entry stays taken.
/// ```diff
/// src/device/timestamps.rs
///          if stamps.used == 0 {
/// -            entry.in_use = Use::Free;
///              return None;
/// ```
#[cfg(feature = "testing")]
#[test]
fn a_frame_without_a_pass_gives_its_entry_back() {
    let (mut ring, _queue) = noop_ring_and_queue();
    let readback = ring.entries[0].readback.clone();
    for _ in 0..=RING {
        let mut encoder = crate::device::encoder::FrameEncoder::new(&ring.device, None);
        let timed = ring
            .begin(&mut encoder, FrameEpoch::from_raw(1))
            .expect("every frame finds the entry free");
        assert_eq!(ring.close_frame(&mut encoder, timed), None);
    }
    assert!(ring.entries.iter().all(|entry| entry.in_use == Use::Free));
    assert_eq!(ring.entries[0].readback, readback, "no buffer is created");
}

/// Every render pass a frame records carries a pair, the ones a scene's
/// worker records among them: a pass without one could end after the time
/// says the frame did.
///
/// Red-check: begin the passes of a scene without their stamps; the reserved
/// pairs go unwritten and the frame has no time.
/// ```diff
/// src/replay/scene3d/passes.rs
///          encoder.begin_reserved_pass(
/// -            stamp,
/// +            None,
/// ```
#[cfg(feature = "testing")]
#[test]
fn every_pass_of_a_timed_frame_carries_a_pair() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((64, 64)).expect("capture");
    let scene = frame_tests::blurred_clipped_and_3d();
    for _ in 0..2 {
        capture.apply_damage(flui_layer::DamageRegion::Full(
            flui_layer::FullReason::FirstFrame,
        ));
        capture.render_scene(&scene).expect("the frame draws");
        capture.read_rgba().expect("the GPU finishes the frame");
    }
    let passes = capture.counters().gpu.render_passes;
    assert!(passes > 6, "a blur, a clip and a 3D scene: {passes} passes");
    let Some(ring) = capture.timestamps_mut() else {
        eprintln!("skipping: the device writes no timestamps");
        return;
    };
    let placement = ring.placement().expect("the frame was timed");
    assert_eq!(u64::from(placement.passes), passes);
    ring.collect();
    assert!(ring.take().is_some(), "every pair was written");
}
/// A readback encoded under an earlier arm delivers no pass scopes: a
/// disarm and a re-arm between its encoding and its readback start a new
/// generation, and the pass scopes of the frames encoded since are the
/// only ones read.
///
/// Red-check: read the pass scopes of any readback while armed, and the earlier
/// arm's pass reaches the reader.
/// ```diff
/// src/device/timestamps.rs
/// -        if !self.armed || timestamped_frame.generation != self.generation {
/// +        if !self.armed {
/// ```
#[cfg(feature = "testing")]
#[test]
fn a_readback_of_an_earlier_arm_delivers_no_pass_scopes() {
    let mut ring = noop_ring();
    ring.arm_pass_scopes(true);
    let earlier = ring.generation;
    // Collect a pass under `earlier` first so `self.passes` holds it when
    // disarming and re-arming run.
    ring.entries[0].labels = vec!["collected before disarm"];
    ring.read(0, stamped(1, earlier, 1), &resolved(&[(2_000, 3_000)]));
    ring.arm_pass_scopes(false);
    assert_eq!(
        ring.take_pass_times(),
        None,
        "disarming drops untaken pass scopes at once"
    );
    ring.arm_pass_scopes(true);
    assert_ne!(
        ring.generation, earlier,
        "each arm and disarm starts a generation"
    );
    assert_eq!(
        ring.take_pass_times(),
        None,
        "re-arming starts with no earlier arm's pass scopes"
    );

    ring.entries[0].labels = vec!["earlier pass"];
    ring.read(0, stamped(2, earlier, 1), &resolved(&[(4_000, 5_000)]));
    assert_eq!(
        ring.take_pass_times(),
        None,
        "the earlier arm's pass is not read"
    );

    ring.entries[1].labels = vec!["later pass", "earlier in gpu time"];
    let current = ring.generation;
    ring.read(
        1,
        stamped(3, current, 2),
        &resolved(&[(5_000, 6_000), (2_000, 3_000)]),
    );
    let times = ring.take_pass_times().expect("the frame is read");
    assert_eq!(times.epoch.get(), 3);
    let ns = std::time::Duration::from_nanos;
    assert_eq!(
        times.passes,
        [
            GpuPassTime::new("earlier in gpu time", ns(0), ns(1_000)),
            GpuPassTime::new("later pass", ns(3_000), ns(4_000)),
        ],
        "in the order they began, from the first begin"
    );
    assert!(times.is_complete);

    while ring.take().is_some() {}
    ring.entries[2].in_use = Use::Encoded(stamped(4, current, 1));
    ring.entries[2].labels = vec!["faulted pass"];
    ring.submitted(super::TimedFrame(2));
    ring.fault_submitted(super::TimedFrame(2));
    let Use::Submitted(faulted) = ring.entries[2].in_use else {
        panic!("fault_submitted keeps the entry in flight until its readback maps");
    };
    assert!(faulted.faulted);
    ring.read(2, faulted, &resolved(&[(2_000, 3_000)]));
    assert_eq!(ring.take(), None, "a faulted frame publishes no GPU time");
    assert_eq!(
        ring.take_pass_times(),
        None,
        "a faulted frame publishes no pass times"
    );
}

/// The frame's encoder writes its stamps only: the resolve is in the
/// command buffer after the frame's last, and the copy in the one after
/// that, all of one submission.
///
/// Red-check: drop either split in `resolve_and_copy`, and the resolve shares a
/// buffer with the frame or with the copy.
/// ```diff
/// src/device/timestamps.rs
/// -        let resolve = encoder.split();
/// -        #[cfg(test)]
/// -        let frame = resolve - 1;
/// +        let resolve = encoder.command_buffers() - 1;
/// +        #[cfg(test)]
/// +        let frame = resolve;
/// ```
/// ```diff
/// src/device/timestamps.rs
/// -        let copy = encoder.split();
/// +        let copy = resolve;
/// ```
#[test]
fn a_frames_resolve_and_copy_follow_its_work_in_buffers_of_their_own() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((16, 16)).expect("capture");
    let scene = frame_tests::square();
    capture.apply_damage(flui_layer::DamageRegion::Full(
        flui_layer::FullReason::FirstFrame,
    ));
    capture.render_scene(&scene).expect("the frame draws");
    let Some(ring) = capture.timestamps_mut() else {
        eprintln!("skipping: the device writes no timestamps");
        return;
    };
    let placement = ring.placement().expect("the frame was timed");
    assert_eq!(placement.resolve, placement.frame + 1, "{placement:?}");
    assert_eq!(placement.copy, placement.resolve + 1, "{placement:?}");
}

/// A timed frame with a trailing debug overlay pass still records `resolve`
/// directly after `frame` and `copy` directly after `resolve` (ADR-0459 §4).
///
/// Red-check: count `frame` from all the encoder's buffers before the split, and
/// the trailing overlay buffer shifts `frame` onto `resolve`.
/// ```diff
/// src/device/timestamps.rs
/// -        let resolve = encoder.split();
/// -        #[cfg(test)]
/// -        let frame = resolve - 1;
/// +        let before = encoder.command_buffers() - 1;
/// +        let resolve = encoder.split();
/// +        #[cfg(test)]
/// +        let frame = before;
/// ```
#[test]
fn a_timed_frame_with_a_debug_overlay_keeps_resolve_after_frame() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((16, 16)).expect("capture");
    capture.set_debug_overlays(flui_foundation::DebugOverlays::DAMAGE);
    let scene = frame_tests::square();
    capture.apply_damage(flui_layer::DamageRegion::Full(
        flui_layer::FullReason::FirstFrame,
    ));
    capture.render_scene(&scene).expect("the frame draws");
    let Some(ring) = capture.timestamps_mut() else {
        eprintln!("skipping: the device writes no timestamps");
        return;
    };
    let placement = ring.placement().expect("the frame was timed");
    assert_eq!(placement.resolve, placement.frame + 1, "{placement:?}");
    assert_eq!(placement.copy, placement.resolve + 1, "{placement:?}");
}

/// A submission the domain refuses gives its entry back at once: the ring
/// holds no entry encoded for a frame that will never be submitted.
///
/// Red-check: keep the entry when the submission is refused, and it stays
/// encoded.
/// ```diff
/// src/frame/protocol.rs
/// -            Err(_) => ring.abandon(timed),
/// +            Err(_) => {}
/// ```
#[test]
fn a_submission_the_domain_refuses_returns_its_entry() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut capture = renderer.retained_capture((16, 16)).expect("capture");
    if !capture.has_frame_timer() {
        eprintln!("skipping: the device writes no timestamps");
        return;
    }
    let scene = frame_tests::square();
    capture.apply_damage(flui_layer::DamageRegion::Full(
        flui_layer::FullReason::FirstFrame,
    ));
    capture.refuse_next_submission();
    assert!(
        capture.render_scene(&scene).is_err(),
        "the refused submission fails the frame"
    );
    let ring = capture.timestamps_mut().expect("the capture's ring");
    assert!(
        ring.entries
            .iter()
            .all(|entry| !matches!(entry.in_use, Use::Encoded(_))),
        "no entry is left encoded for the refused frame"
    );
    assert_eq!(
        ring.entries
            .iter()
            .filter(|entry| entry.in_use == Use::Free)
            .count(),
        RING,
        "every entry is free again"
    );
}

#[cfg(test)]
pub(super) mod frame_tests {
    use flui_foundation::geometry::Rect;
    use flui_layer::{DamageRegion, FullReason, Scene, SceneBuilder};
    use flui_painting::{Canvas, paint::Paint, styling::Color};

    use super::super::RING;

    pub(crate) fn square() -> Scene {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
            &Paint::fill(Color::rgb(255, 0, 0)),
        );
        let mut builder = SceneBuilder::new();
        builder.add_picture(canvas.finish());
        builder.build()
    }

    /// A blurred square, a clip that needs a mask and a 3D scene with a
    /// shadow, whose passes a worker records.
    #[cfg(feature = "testing")]
    pub(crate) fn blurred_clipped_and_3d() -> Scene {
        use flui_foundation::geometry::{Matrix4, RRect};
        use flui_painting::{
            paint::{Clip, FilterLength, ImageFilter},
            scene3d::{Camera3d, DirectionalLight3d, Mesh3d, MeshInstance3d, PbrMaterial, Scene3d},
        };

        let whole = Rect::from_xywh(0.0, 0.0, 64.0, 64.0);
        let mut builder = SceneBuilder::new();
        builder.push_image_filter(ImageFilter::blur(FilterLength::new(6.0)));
        let mut blurred = Canvas::new();
        blurred.draw_rect(
            Rect::from_xywh(8.0, 8.0, 24.0, 24.0),
            &Paint::fill(Color::rgb(255, 0, 0)),
        );
        builder.add_picture(blurred.finish());
        builder.pop();
        builder.push_clip_rrect(RRect::from_rect_circular(whole, 18.0), Clip::AntiAlias);
        let camera = Camera3d::perspective([0.0, 1.0, 3.0], [0.0; 3], 45.0_f64.to_radians());
        let sun = DirectionalLight3d::new([-0.3, -0.8, -0.4], [1.0; 3], 3.0).shadows(true);
        let scene = Scene3d::new(camera)
            .with_lights(vec![sun])
            .with_instance(MeshInstance3d::new(
                Mesh3d::quad(1.5, 1.5),
                PbrMaterial::from_color(Color::RED, 0.4),
                Matrix4::IDENTITY,
            ));
        let mut canvas = Canvas::new();
        canvas.draw_scene3d(whole, scene);
        builder.add_picture(canvas.finish());
        builder.pop();
        builder.build()
    }

    /// The window path's frame protocol times its frames: each frame is read
    /// back by a later one under its own epoch. A frame that fails or panics
    /// before its submission is not timed and gives its entry back, so the
    /// frames after it are timed again, however many fail first.
    ///
    /// A failed frame gives its entry back as it returns; an unwound one
    /// leaves it encoded, and the next frame's claim reclaims it.
    ///
    /// Red-check: keep an entry `Encoded` at `claim` instead of reclaiming it, and
    /// after a ring's worth of unwound frames no frame is timed again.
    /// ```diff
    /// src/device/timestamps.rs
    ///                  entry.last.forget();
    ///              }
    /// -            entry.reclaim(&self.device);
    /// ```
    #[test]
    fn frames_that_never_submit_give_their_entries_back() {
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let mut capture = renderer.retained_capture((16, 16)).expect("capture");
        let scene = square();
        let mut times = Vec::new();
        let mut draw = |capture: &mut crate::tests::retained_capture::RetainedCapture| {
            while let Some(time) = capture.take_gpu_time() {
                times.push(time.epoch.get());
            }
            capture.apply_damage(DamageRegion::Full(FullReason::FirstFrame));
            let drawn = capture.render_scene(&scene);
            capture
                .read_rgba()
                .expect("the GPU finishes the frame before the next one");
            drawn
        };
        // Epochs 1 and 2 draw, the next RING + 1 fail before their
        // submission and RING more panic there, then two draw.
        draw(&mut capture).expect("frame 1 draws");
        draw(&mut capture).expect("frame 2 draws");
        for _ in 0..=RING {
            capture.fail_next_frame_after_record();
            assert!(draw(&mut capture).is_err(), "the injected failure fails");
        }
        for _ in 0..RING {
            capture.panic_after_next_record();
            let unwound = flui_foundation::panic::catch(|| draw(&mut capture));
            assert!(unwound.is_err(), "the injected panic unwinds the frame");
        }
        draw(&mut capture).expect("the next frame draws");
        draw(&mut capture).expect("and the one after");
        while let Some(time) = capture.take_gpu_time() {
            times.push(time.epoch.get());
        }
        let failed = 2 * u64::try_from(RING).expect("a small ring") + 1;
        if capture.has_frame_timer() {
            assert_eq!(
                times,
                [1, 2, 3 + failed],
                "the drawn frames are timed, the failed and the unwound are not, and the last \
                 is read back by none yet"
            );
        } else {
            assert!(
                times.is_empty(),
                "a device without timestamps times nothing"
            );
        }
    }

    /// A `map_buffer_on_submit` callback dropped without running must not
    /// wedge the ring or reuse the readback it may have left mapped.
    #[cfg(feature = "testing")]
    #[test]
    fn dropped_map_callbacks_reclaim_ring_entries_with_fresh_readbacks() {
        use std::sync::{Arc, atomic::Ordering};

        use flui_foundation::FrameEpoch;

        use super::super::{GpuTimestamps, MAP_DROPPED, MAP_PENDING, MapCallbackGuard, Use};
        use super::clear_pass;

        let Some((device, queue)) =
            crate::tests::support::try_timestamp_device_and_queue("Timestamps Dropped Map")
        else {
            return;
        };
        let mut ring = GpuTimestamps::try_new(&device, &queue).expect("a timestamp ring");
        let old_flags: Vec<_> = ring
            .entries
            .iter()
            .map(|entry| Arc::clone(&entry.mapped))
            .collect();

        for (index, entry) in ring.entries.iter_mut().enumerate() {
            entry.mapped.store(MAP_PENDING, Ordering::Release);
            let mut timestamped_frame = super::stamped(index as u64 + 1, 0, 0);
            timestamped_frame.sequence = index as u64;
            entry.in_use = Use::Submitted(timestamped_frame);
            drop(MapCallbackGuard::new(
                Arc::clone(&entry.mapped),
                MAP_DROPPED,
            ));
        }

        ring.collect();
        for (entry, old_flag) in ring.entries.iter().zip(&old_flags) {
            assert_eq!(
                entry.in_use,
                Use::Free,
                "a dropped callback frees its entry"
            );
            assert!(
                !Arc::ptr_eq(&entry.mapped, old_flag),
                "a reclaimed entry takes a fresh readback and flag"
            );
            assert_eq!(entry.mapped.load(Ordering::Acquire), MAP_PENDING);
        }

        let mut encoder = crate::device::encoder::FrameEncoder::new(&device, None);
        let timed = ring
            .begin(&mut encoder, FrameEpoch::from_raw(99))
            .expect("the ring is usable after dropped callbacks");
        let view = crate::tests::support::create_target(
            &device,
            "Timestamps Dropped Map Target",
            1,
            1,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
        )
        .1;
        clear_pass(&mut encoder, &view);
        ring.end(&mut encoder, timed);
        let _ = queue.submit(encoder.finish());
        ring.submitted(timed);
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        ring.collect();
        assert_eq!(
            ring.entries[timed.0].in_use,
            Use::Free,
            "the frame after the reclaim is read back"
        );
    }
}
