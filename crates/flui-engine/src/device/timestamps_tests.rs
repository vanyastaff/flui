//! The timestamp ring's discard, its entries' ownership across a frame's
//! exits, where its resolve and copy go, and its arm generations.

use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

#[cfg(feature = "testing")]
use flui_foundation::FrameEpoch;

#[cfg(feature = "testing")]
use super::{ENTRY_BYTES, Stamped};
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
/// Red-check: drop the `begin == 0 || end == 0` test from `kept_pair` and the
/// `begin = 0, end > 0` case answers a time.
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

/// A frame of resolved stamps, the frame's pair at offset 0 and each pass's
/// pair after it.
#[cfg(feature = "testing")]
fn resolved(frame: (u64, u64), passes: &[(u64, u64)]) -> [u8; ENTRY_BYTES as usize] {
    let mut bytes = [0_u8; ENTRY_BYTES as usize];
    let stamps = std::iter::once(&frame)
        .chain(passes)
        .flat_map(|&pair| <[u64; 2]>::from(pair));
    for (at, stamp) in stamps.enumerate() {
        bytes[at * 8..at * 8 + 8].copy_from_slice(&stamp.to_le_bytes());
    }
    bytes
}

#[cfg(feature = "testing")]
fn stamped(epoch: u64, generation: u64, passes: u32) -> Stamped {
    Stamped {
        epoch: FrameEpoch::from_raw(epoch),
        generation,
        passes,
        sequence: 0,
        faulted: false,
        #[cfg(all(feature = "tracy", not(target_arch = "wasm32")))]
        submitted_at: None,
    }
}

/// A ring on the no-op backend, which offers timestamp queries, so the
/// ring's bookkeeping runs on a host without a GPU.
#[cfg(feature = "testing")]
fn noop_ring() -> Box<super::GpuTimestamps> {
    let (device, queue) =
        crate::tests::support::noop_device_and_queue_with(wgpu::Features::TIMESTAMP_QUERY);
    super::GpuTimestamps::try_new(&device, &queue).expect("a timestamp ring")
}

/// A device without `TIMESTAMP_QUERY` builds no ring, so it creates no query
/// set and none of the ring's buffers; the same adapter's device with the
/// feature builds one.
///
/// Red-check: drop the feature check from `GpuTimestamps::try_new` and the
/// device without it builds a ring.
#[cfg(feature = "testing")]
#[test]
fn a_device_without_timestamp_queries_builds_no_ring() {
    let (device, queue) = crate::tests::support::noop_device_and_queue();
    assert!(super::GpuTimestamps::try_new(&device, &queue).is_none());
    let _ = noop_ring();
}

/// A readback whose first stamp is 0 and whose second is not publishes no
/// time, where the same readback with both stamps written does: the ring
/// reads through the discard.
#[cfg(feature = "testing")]
#[test]
fn a_readback_with_an_unwritten_first_stamp_publishes_nothing() {
    let mut ring = noop_ring();
    ring.read(0, stamped(1, 0, 0), &resolved((0, 5_000), &[]));
    assert_eq!(ring.take(), None, "begin = 0 is no time");
    ring.read(0, stamped(2, 0, 0), &resolved((1_000, 5_000), &[]));
    assert_eq!(
        ring.take().map(|time| time.epoch.get()),
        Some(2),
        "the same frame with both stamps written is timed"
    );
}

/// A readback encoded under an earlier arm delivers no pass scopes: a
/// disarm and a re-arm between its encoding and its readback start a new
/// generation, and the pass scopes of the frames encoded since are the
/// only ones read.
///
/// Red-check: read the pass scopes of any readback while armed (drop the
/// `stamped.generation == self.generation` test in `GpuTimestamps::read`)
/// and the earlier arm's pass reaches the reader.
#[cfg(feature = "testing")]
#[test]
fn a_readback_of_an_earlier_arm_delivers_no_pass_scopes() {
    let mut ring = noop_ring();
    ring.arm_pass_scopes(true);
    let earlier = ring.generation;
    let frame = (1_000, 9_000);
    // Collect a pass under `earlier` first so `self.passes` holds it when
    // disarming and re-arming run.
    ring.entries[0].labels[0] = "collected before disarm";
    ring.read(
        0,
        stamped(1, earlier, 1),
        &resolved(frame, &[(2_000, 3_000)]),
    );
    ring.arm_pass_scopes(false);
    assert_eq!(
        ring.take_pass_times(),
        (None, Vec::new()),
        "disarming drops untaken pass scopes at once"
    );
    ring.arm_pass_scopes(true);
    assert_ne!(
        ring.generation, earlier,
        "each arm and disarm starts a generation"
    );
    assert_eq!(
        ring.take_pass_times(),
        (None, Vec::new()),
        "re-arming starts with no earlier arm's pass scopes"
    );

    ring.entries[0].labels[0] = "earlier pass";
    ring.read(
        0,
        stamped(2, earlier, 1),
        &resolved(frame, &[(2_000, 3_000)]),
    );
    assert_eq!(
        ring.take_pass_times(),
        (None, Vec::new()),
        "the earlier arm's pass is not read"
    );

    ring.entries[1].labels[0] = "later pass";
    ring.entries[1].labels[1] = "earlier in gpu time";
    let current = ring.generation;
    ring.read(
        1,
        stamped(3, current, 2),
        &resolved(frame, &[(5_000, 6_000), (2_000, 3_000)]),
    );
    let (epoch, times) = ring.take_pass_times();
    assert_eq!(epoch.map(FrameEpoch::get), Some(3));
    assert_eq!(
        times.iter().map(|time| time.label).collect::<Vec<_>>(),
        ["earlier in gpu time", "later pass"],
        "pass times read back in GPU execution order"
    );

    while ring.take().is_some() {}
    ring.entries[2].in_use = Use::Encoded(stamped(4, current, 1));
    ring.entries[2].labels[0] = "faulted pass";
    ring.submitted(super::TimedFrame(2));
    ring.fault_submitted(super::TimedFrame(2));
    let Use::Submitted(faulted) = ring.entries[2].in_use else {
        panic!("fault_submitted keeps the entry in flight until its readback maps");
    };
    assert!(faulted.faulted);
    ring.read(2, faulted, &resolved(frame, &[(2_000, 3_000)]));
    assert_eq!(ring.take(), None, "a faulted frame publishes no GPU time");
    assert_eq!(
        ring.take_pass_times(),
        (None, Vec::new()),
        "a faulted frame publishes no pass times"
    );
}

/// The frame's encoder writes its stamps only: the resolve is in the
/// command buffer after the frame's last, and the copy in the one after
/// that, all of one submission.
///
/// Red-check: drop either `encoder.split()` in `GpuTimestamps::end` and the
/// resolve shares a buffer with the frame or with the copy.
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
/// Red-check: derive `frame` from `encoder.command_buffers() - 1` before
/// `encoder.split()` in `GpuTimestamps::resolve_and_copy` and the trailing
/// overlay buffer shifts `frame` onto `resolve`.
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
/// Red-check: drop `ring.abandon(timed)` on a refused submission in
/// `draw_frame` and the entry stays encoded.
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

    /// The window path's frame protocol times its frames: each frame is read
    /// back by a later one under its own epoch. A frame that fails or panics
    /// before its submission is not timed and gives its entry back, so the
    /// frames after it are timed again, however many fail first.
    ///
    /// A failed frame gives its entry back as it returns; an unwound one
    /// leaves it encoded, and the next frame's claim reclaims it.
    ///
    /// Red-check: keep an entry `Encoded` at `claim` instead of reclaiming
    /// it and, after a ring's worth of unwound frames, no frame is timed
    /// again.
    #[test]
    fn frames_that_never_submit_give_their_entries_back() {
        let Some(renderer) = crate::tests::support::renderer_or_skip() else {
            return;
        };
        let mut capture = renderer.retained_capture((16, 16)).expect("capture");
        let scene = square();
        let mut times = Vec::new();
        let mut draw = |capture: &mut crate::headless::RetainedCapture| {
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
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0287: the test holds the raster frame's own panic"
            )]
            let unwound =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| draw(&mut capture)));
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
            let mut stamped = super::stamped(index as u64 + 1, 0, 0);
            stamped.sequence = index as u64;
            entry.in_use = Use::Submitted(stamped);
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
        let (timed, _) = ring
            .begin(&mut encoder, FrameEpoch::from_raw(99))
            .expect("the ring is usable after dropped callbacks");
        ring.end(&mut encoder, timed, None);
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
