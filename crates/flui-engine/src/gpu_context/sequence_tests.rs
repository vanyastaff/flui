//! Every frame of a context's slot runs one sequence (`GpuContext::draw_slot`
//! over `FrameProtocol::run`): a window's frame and an offscreen slot's leave
//! the context in the same state on every exit.

use flui_foundation::{
    GpuFault,
    panic::{FirstPanic, discard_payload},
};

use flui_layer::DamageRegion;

use super::GpuContext;
use super::refusal_tests::{Path, Rig};
use crate::error::Error;
use crate::executor::{FontReset, PresentOutcome, RasterBackend};
use crate::frame::protocol::FontSource;

/// How a frame ended.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Answer {
    Presented,
    /// It returned an error other than the device's refusal, named by its
    /// variant.
    Failed(&'static str),
    /// It returned the device's refusal.
    Refused(GpuFault),
    /// It unwound with this text.
    Panicked(String),
}

impl Answer {
    fn of(answered: &crate::error::Result<PresentOutcome>) -> Self {
        match answered {
            Ok(PresentOutcome::Presented) => Self::Presented,
            Ok(other) => panic!("no row ends {other:?}"),
            Err(Error::Gpu { fault, .. }) => Self::Refused(*fault),
            Err(Error::Timeout) => Self::Failed("Timeout"),
            Err(Error::DeviceLost) => Self::Failed("DeviceLost"),
            Err(Error::InvalidRenderTarget { .. }) => Self::Failed("InvalidRenderTarget"),
            Err(other) => panic!("no row fails with {other:?}"),
        }
    }
}

/// What a frame left of the context, and how the next frame of its slot
/// ended.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FrameAftermath {
    answer: Answer,
    /// Whether the frame left counters for the executor.
    reported: bool,
    /// The glyph-atlas frames the frame closed on the painter it put back;
    /// `None` when it let the painter go.
    atlas_frames_closed: Option<u64>,
    /// Whether the slot's textures are on the device; `None` for a slot
    /// that is gone.
    textures_on_device: Option<bool>,
    /// The texture writes flushed because no presented frame carried them.
    flushes: usize,
    /// The fault kept for the executor after the frame unwound.
    unwound_fault: Option<GpuFault>,
    /// Whether the ledger charges the painter's holders (its caches, pools
    /// and atlases) once the device finished the frame's work: a painter
    /// let go hands on a ledger that charges none of them.
    holders_charged: bool,
    next: Answer,
    /// The kept recordings the next frame's report counts as evicted;
    /// `None` when it reports nothing.
    next_evictions: Option<u64>,
}

/// What a row asks of a slot: every kind of draw `GpuContext::draw_slot`
/// takes.
#[derive(Clone, Copy, Debug)]
enum Draw {
    /// A frame or tick of the executor, on either kind of slot.
    Frame(Path),
    /// A scene lent to the window slot.
    Lent,
    /// A headless capture into the offscreen slot.
    Capture,
}

impl Draw {
    const ALL: [Self; 4] = [
        Self::Frame(Path::Window),
        Self::Frame(Path::Offscreen),
        Self::Lent,
        Self::Capture,
    ];

    fn path(self) -> Path {
        match self {
            Self::Frame(path) => path,
            Self::Lent => Path::Window,
            Self::Capture => Path::Offscreen,
        }
    }

    /// Runs the draw of the rig's scene: what it answered, and the counters
    /// it left for the executor.
    fn run(
        self,
        rig: &mut Rig,
    ) -> (
        crate::error::Result<PresentOutcome>,
        Option<crate::frame::protocol::RasterCounters>,
    ) {
        let scene = flui_layer::Scene::from_version(rig.scene.version().clone());
        let slot = rig.slot(self.path());
        let answered = match self {
            Self::Frame(path) => return rig.reported_frame(path),
            Self::Lent => rig.context.render_immediate(slot, &scene, FontReset::Keep),
            Self::Capture => rig
                .context
                .render_slot(slot, &scene, flui_layer::TrackTime::REST)
                .map(|()| PresentOutcome::Presented),
        };
        (answered, rig.context.take_last_counters(slot))
    }
}

/// The recordings the painter keeps of `one_chunk_scene` once it admitted
/// them: one, of its one chunk.
const KEPT: usize = 1;

/// Runs `draw` on a rig whose slot keeps recordings of its scene and has an
/// image waiting, after `arm` set up its exit.
fn exit(draw: Draw, arm: fn(&mut Rig, Path)) -> FrameAftermath {
    let mut rig = Rig::new();
    rig.scene = super::tests::one_chunk_scene();
    let path = draw.path();
    // Warm with the same kind of draw: a lent scene serves the fonts it
    // carries, whose glyphs are a source of their own in the atlas.
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        let (answered, _) = draw.run(&mut rig);
        answered.expect("a warm draw draws");
    }
    if !matches!(draw, Draw::Lent) {
        assert_eq!(
            rig.context.kept_recordings(),
            Some(KEPT),
            "{draw:?}: the painter keeps the chunk's recording"
        );
    }
    rig.submit_image(40);
    arm(&mut rig, path);
    let flushes = rig.context.texture_flushes();
    let frames = rig.context.glyph_churn().map(|churn| churn.frames);
    let mut caught = FirstPanic::new();
    let returned = caught.contain(|| draw.run(&mut rig));
    let (answer, reported) = if let Some((answered, counters)) = returned {
        (Answer::of(&answered), counters.is_some())
    } else {
        let caught = caught.into_caught().expect("the panic is held");
        let text = caught.text().unwrap_or_default().to_owned();
        discard_payload(caught.into_payload());
        (Answer::Panicked(text), false)
    };
    let slot = rig.slot(path);
    let attached = rig.context.slots.get(slot).is_some();
    let atlas_frames_closed = rig
        .context
        .glyph_churn()
        .zip(frames)
        .map(|(churn, before)| churn.frames - before);
    let textures_on_device = attached.then(|| rig.textures_on_device(path));
    let flushes = rig.context.texture_flushes() - flushes;
    let unwound_fault = rig.context.take_unwound_fault();
    rig.context.domain.poll();
    let memory = rig.context.memory();
    let holders_charged = memory.pinned + memory.cache + memory.transient > 0;
    let (next, counters) = draw.run(&mut rig);
    FrameAftermath {
        answer,
        reported,
        atlas_frames_closed,
        textures_on_device,
        flushes,
        unwound_fault,
        holders_charged,
        next: Answer::of(&next),
        next_evictions: counters.map(|counters| counters.recording_cache_evictions),
    }
}

/// Each exit of every kind of draw of a slot, the window's frame and lent
/// scene and the offscreen slot's frame and capture alike: what the draw
/// answers, whether it reports (a lent scene never does), whether the
/// painter comes back with its frame closed, where the slot's textures are,
/// what was flushed and kept, whether the ledger still charges the painter's
/// holders, how the slot's next draw ends, and the kept recordings its report
/// counts as evicted: a draw that unwound in its frame drops them through
/// its cleanup (`FrameSteps::unwound`) before the painter is let go, and the
/// next report counts them; one the device refused, or that unwound before
/// its frame, lets them go with the painter uncounted.
///
/// Red-check: drop `drop_recordings` from either frame's `unwound` step and
/// that path's panic rows count no eviction; drop the lending of the
/// submission faults in `GpuContext::draw_once` and the failure and panic rows
/// draw; close the draw's memory whatever the frame closed and the rows that
/// keep the painter close two atlas frames; let `MemoryLedger::survivor` keep
/// the holders' bytes charged instead of retiring them and the torn rows still
/// charge them.
/// ```diff
/// src/gpu_context/offscreen.rs
/// -        self.painter.drop_recordings();
/// ```
/// ```diff
/// src/surface/present.rs
/// -        self.painter.drop_recordings();
/// ```
/// ```diff
/// src/gpu_context/draw.rs
/// -        self.lend_submit_faults(&mut prepared.painter);
/// ```
/// ```diff
/// src/painter/memory.rs
/// -        if !self.draw_memory_closed {
/// +        if true {
/// ```
/// ```diff
/// src/resources/memory.rs
///                     let charge = self.charge(kind, class, bytes);
/// -                    self.retire(charge, after);
/// +                    let _ = (charge, after);
/// ```
#[test]
fn every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path() {
    const FRAME: &str = "injected panic between a slot's encoding and its submission";
    const CLEANUP: &str = "injected panic dropping a torn painter";
    const UPLOADS: &str = "injected panic after a slot's uploads";
    const SETUP: &str = "injected panic between the painter's checkout and its frame";
    type Arm = fn(&mut Rig, Path);
    let rows: [(&str, Arm, FrameAftermath); 10] = [
        (
            "presented",
            |_, _| {},
            FrameAftermath {
                answer: Answer::Presented,
                reported: true,
                atlas_frames_closed: Some(1),
                textures_on_device: Some(true),
                flushes: 0,
                unwound_fault: None,
                holders_charged: true,
                next: Answer::Presented,
                next_evictions: Some(0),
            },
        ),
        (
            "failed at its submission",
            |rig, _| rig.context.fail_next_frame(),
            FrameAftermath {
                answer: Answer::Failed("Timeout"),
                reported: false,
                atlas_frames_closed: Some(1),
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                holders_charged: true,
                next: Answer::Presented,
                next_evictions: Some(0),
            },
        ),
        (
            "refused by the device",
            |rig, _| rig.context.fault_next_frame(GpuFault::Validation),
            FrameAftermath {
                answer: Answer::Refused(GpuFault::Validation),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(false),
                flushes: 1,
                unwound_fault: None,
                holders_charged: false,
                next: Answer::Presented,
                next_evictions: Some(0),
            },
        ),
        (
            "panicked at its submission",
            |rig, _| rig.context.panic_in_next_frame(),
            FrameAftermath {
                answer: Answer::Panicked(FRAME.to_owned()),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                holders_charged: false,
                next: Answer::Presented,
                next_evictions: Some(KEPT as u64),
            },
        ),
        (
            "panicked at its submission and letting the painter go",
            |rig, _| {
                rig.context.panic_in_next_frame();
                rig.context.panic_in_next_cleanup();
            },
            FrameAftermath {
                answer: Answer::Panicked(FRAME.to_owned()),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                holders_charged: false,
                next: Answer::Presented,
                next_evictions: Some(KEPT as u64),
            },
        ),
        (
            "refused, then panicked letting the painter go",
            |rig, _| {
                rig.context.fault_next_frame(GpuFault::Validation);
                rig.context.panic_in_next_cleanup();
            },
            FrameAftermath {
                answer: Answer::Panicked(CLEANUP.to_owned()),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(false),
                flushes: 1,
                unwound_fault: Some(GpuFault::Validation),
                holders_charged: false,
                next: Answer::Presented,
                next_evictions: Some(0),
            },
        ),
        (
            "panicked after its uploads",
            |rig, _| rig.context.panic_after_next_uploads(),
            FrameAftermath {
                answer: Answer::Panicked(UPLOADS.to_owned()),
                reported: false,
                atlas_frames_closed: Some(0),
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                holders_charged: true,
                next: Answer::Presented,
                next_evictions: Some(0),
            },
        ),
        (
            "panicked between the painter's checkout and its frame",
            |rig, _| rig.context.panic_in_next_draw_setup(),
            FrameAftermath {
                answer: Answer::Panicked(SETUP.to_owned()),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                holders_charged: false,
                next: Answer::Presented,
                next_evictions: Some(0),
            },
        ),
        (
            "on a lost device",
            |rig, _| rig.context.lose_device(),
            FrameAftermath {
                answer: Answer::Failed("DeviceLost"),
                reported: false,
                atlas_frames_closed: Some(0),
                textures_on_device: Some(false),
                flushes: 0,
                unwound_fault: None,
                holders_charged: true,
                next: Answer::Failed("DeviceLost"),
                next_evictions: None,
            },
        ),
        (
            "of a detached slot",
            |rig, path| {
                let slot = rig.slot(path);
                assert!(rig.context.detach(slot), "the slot was attached");
            },
            FrameAftermath {
                answer: Answer::Failed("InvalidRenderTarget"),
                reported: false,
                atlas_frames_closed: Some(0),
                textures_on_device: None,
                flushes: 0,
                unwound_fault: None,
                holders_charged: true,
                next: Answer::Failed("InvalidRenderTarget"),
                next_evictions: None,
            },
        ),
    ];
    for (exit_name, arm, row) in rows {
        for draw in Draw::ALL {
            let mut expected = row.clone();
            if matches!(draw, Draw::Lent) {
                // A lent scene leaves no report of its own (`SlotReport::of`).
                expected.reported = false;
                expected.next_evictions = None;
            }
            assert_eq!(exit(draw, arm), expected, "{draw:?} {exit_name}");
        }
    }
}

/// A slot with nothing to draw into, a window whose surface was released or
/// an offscreen slot without a target, answers before its frame writes an
/// image or takes the painter: the painter closes no frame and the slot's
/// image still waits.
///
/// Red-check: let a window with no surface go on with a stand-in format in
/// `GpuContext::draw_target`, and its frame writes the waiting image and closes
/// an atlas frame before it answers.
/// ```diff
/// src/gpu_context/draw.rs
/// -                window.target_format()
/// +                window.target_format().or(Some((wgpu::TextureFormat::Rgba8Unorm, (64, 64))))
/// ```
#[test]
fn a_slot_with_nothing_to_draw_into_answers_before_any_work() {
    for path in [Path::Window, Path::Offscreen] {
        let mut rig = Rig::new();
        rig.submit_image(50);
        let slot = rig.slot(path);
        match path {
            Path::Window => rig.context.release(slot),
            Path::Offscreen => {
                let Some(super::ContextSlot::Offscreen(entry)) = rig
                    .context
                    .slots
                    .get_mut(slot)
                    .map(|record| &mut record.target)
                else {
                    panic!("the rig's offscreen slot is attached");
                };
                entry.texture = None;
            }
        }
        let frames = rig.context.glyph_churn().map(|churn| churn.frames);
        let answered = rig.frame(path);
        match path {
            Path::Window => assert!(
                matches!(answered, Ok(PresentOutcome::NotShown)),
                "{answered:?}"
            ),
            Path::Offscreen => assert!(
                matches!(answered, Err(Error::InvalidTargetSize { .. })),
                "{answered:?}"
            ),
        }
        assert_eq!(
            rig.context.glyph_churn().map(|churn| churn.frames),
            frames,
            "{path:?}: the painter closed no frame"
        );
        assert!(
            !rig.textures_on_device(path),
            "{path:?}: the image still waits"
        );
    }
}

/// An offscreen slot's frame draws with the fonts of an ordinary scene even
/// when the painter every slot shares last drew a scene lent to a window with
/// the fonts it carries.
///
/// Red-check: drop the `select_font_source` call from `OffscreenSlot::render`
/// and the offscreen frame draws with the lent scene's fonts.
/// ```diff
/// src/gpu_context/offscreen.rs
/// -        self.frame
/// -            .select_font_source(painter, FontSource::Ordinary, false);
/// ```
#[test]
fn an_offscreen_frame_after_a_lent_scene_draws_with_the_ordinary_fonts() {
    let mut rig = Rig::new();
    let window = rig.window;
    let lent = flui_layer::Scene::from_version(rig.scene.version().clone());
    let answered = rig.context.render_immediate(window, &lent, FontReset::Keep);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(rig.context.painter_font_source(), Some(FontSource::Plugin));

    let answered = rig.frame(Path::Offscreen);
    assert!(
        matches!(answered, Ok(PresentOutcome::Presented)),
        "{answered:?}"
    );
    assert_eq!(
        rig.context.painter_font_source(),
        Some(FontSource::Ordinary)
    );
}

/// A submission fault a test arms waits for a frame that submits: a window
/// frame that owes nothing ends before its submission and leaves the fault
/// armed, and the next frame meets it.
///
/// Red-check: arm the painter with the context's faults in
/// `GpuContext::draw_once` without taking back what the frame did not meet, and
/// the frame after the skipped one draws.
/// ```diff
/// src/gpu_context/draw.rs
/// -        self.take_back_submit_faults(&mut painter);
/// +        let _ = &painter;
/// ```
#[test]
fn an_armed_submission_fault_waits_for_a_frame_that_submits() {
    const FRAME: &str = "injected panic between a slot's encoding and its submission";
    type Arm = fn(&mut GpuContext);
    let rows: [(&str, Arm, Answer); 2] = [
        (
            "an error",
            GpuContext::fail_next_frame,
            Answer::Failed("Timeout"),
        ),
        (
            "a panic",
            GpuContext::panic_in_next_frame,
            Answer::Panicked(FRAME.to_owned()),
        ),
    ];
    for (fault, arm, met) in rows {
        let mut rig = Rig::new();
        arm(&mut rig.context);
        let (skipped, _) = rig.damaged_frame(Path::Window, DamageRegion::Unchanged);
        assert!(
            matches!(skipped, Ok(PresentOutcome::NoDamage)),
            "{fault}: a frame that owes nothing submits nothing: {skipped:?}"
        );
        let mut caught = FirstPanic::new();
        let answered = caught.contain(|| rig.frame(Path::Window));
        let answer = answered.map_or_else(
            || {
                let caught = caught.into_caught().expect("the panic is held");
                let text = caught.text().unwrap_or_default().to_owned();
                discard_payload(caught.into_payload());
                Answer::Panicked(text)
            },
            |answered| Answer::of(&answered),
        );
        assert_eq!(answer, met, "{fault}: the next frame that submits meets it");
        assert_eq!(
            Answer::of(&rig.frame(Path::Window)),
            Answer::Presented,
            "{fault}: once met, it is spent"
        );
    }
}

/// A headless capture draws a whole frame that may replay what the painter
/// keeps, samples its scene's tracks at the time asked and is not timed on the GPU:
/// once the chunk is admitted the next capture replays it, a card on a
/// translation track stands where the track has it at rest, and the slot
/// makes no GPU timer.
///
/// Red-check: give the capture arm of `GpuContext::draw_prepared` the damage
/// `Full(DamageOff)` and the last capture records; sample its tracks at
/// `TrackTime::from_nanos(0)` and the card stands at the track's start; time it
/// with the slot's timer and the slot makes one; report it as `SlotFrame::Lent`
/// and it leaves no counters.
/// ```diff
/// src/gpu_context/draw.rs
/// -                    _ => (DamageRegion::Full(FullReason::FirstFrame), None),
/// +                    _ => (DamageRegion::Full(FullReason::DamageOff), None),
/// ```
/// ```diff
/// src/gpu_context/draw.rs
/// -            SlotDraw::Frame { at, .. } | SlotDraw::Capture { at } => at,
/// +            SlotDraw::Frame { at, .. } => at,
/// +            SlotDraw::Capture { .. } => TrackTime::from_nanos(0),
/// ```
/// ```diff
/// src/gpu_context/draw.rs
/// -                let mut ring = slot_timestamps(timestamps, domain, armed, frame.is_some());
/// +                let mut ring = slot_timestamps(timestamps, domain, armed, true);
/// ```
/// ```diff
/// src/gpu_context/draw.rs
///                      entry.last_frame = Some(frame);
///                  }
///                  if let Some(ring) = ring {
///                      ring.collect();
///                  }
/// -                (SlotFrame::Managed, rendered)
/// +                (if frame.is_none() { SlotFrame::Lent } else { SlotFrame::Managed }, rendered)
/// ```
#[test]
fn a_capture_replays_kept_recordings_samples_tracks_at_rest_and_is_untimed() {
    use std::time::Duration;

    use flui_foundation::geometry::{Matrix4, Rect};
    use flui_layer::{CubicBezier, CubicBezierTrack, MotionTrack, TrackTime, TransformLayer};
    use flui_painting::{Canvas, paint::Paint, styling::Color};

    use crate::executor::SlotMint;

    const SIDE: u32 = 64;
    let Some(mut context) = super::tests::context_or_skip() else {
        return;
    };
    let slot = SlotMint::default().mint().expect("a slot id");
    context
        .attach_offscreen(slot, (SIDE, SIDE), wgpu::TextureFormat::Rgba8Unorm)
        .expect("the slot attaches");

    let scene = super::tests::one_chunk_scene();
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        context
            .render_slot(slot, &scene, flui_layer::TrackTime::REST)
            .expect("the capture draws");
    }
    context
        .render_slot(slot, &scene, flui_layer::TrackTime::REST)
        .expect("the capture draws");
    let counters = context.slot_counters(slot);
    assert_eq!(
        (counters.chunks_recorded, counters.recording_cache_hits),
        (0, 1),
        "a capture replays the admitted chunk"
    );

    // A translation from (0, 0) to (40, 24), five seconds from the start.
    let start = TrackTime::from_nanos(5_000_000_000);
    let linear = |from: f64, to: f64| {
        MotionTrack::from(
            CubicBezierTrack::try_new(
                CubicBezier::LINEAR,
                start,
                Duration::from_millis(100),
                from,
                to,
            )
            .expect("a track"),
        )
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 8.0, 8.0),
        &Paint::fill(Color::RED),
    );
    let mut builder = flui_layer::SceneBuilder::new();
    builder.push_transform(TransformLayer::tracked(
        Matrix4::IDENTITY,
        flui_layer::TransformTrack::translation(linear(0.0, 40.0), linear(0.0, 24.0)),
    ));
    builder.add_picture(canvas.finish());
    context
        .render_slot(slot, &builder.build(), flui_layer::TrackTime::REST)
        .expect("the capture draws");
    let pixels = context.read_slot(slot).expect("readback");
    let red = |x: u32, y: u32| {
        let index = ((y * SIDE + x) * 4) as usize;
        pixels[index] > 200 && pixels[index + 1] < 64
    };
    assert!(red(44, 28), "the card stands at the track's rest");
    assert!(!red(4, 4), "and not at its start");

    assert!(
        context
            .slots
            .get(slot)
            .expect("the slot is attached")
            .timestamps
            .is_none(),
        "a capture makes no timestamp ring while its pass scopes are disarmed"
    );
}

/// An offscreen slot owes the damage its failed frames did not pay: a
/// frame of `Full(DamageOff)` that fails leaves the switch on, so the next
/// frames record every chunk until one commits, whatever damage they owe,
/// and the frame after that one replays again.
///
/// Red-check: drop `apply_damage` from `OffscreenSlot::render` and the frame
/// after the failures replays; drop the debt there instead of paying it and the
/// frame after the commit records.
/// ```diff
/// src/gpu_context/offscreen.rs
/// -        self.frame.apply_damage(damage);
/// ```
/// ```diff
/// src/gpu_context/offscreen.rs
/// -        owed.paid();
/// +        drop(owed);
/// ```
#[test]
fn an_offscreen_slot_owes_a_failed_frames_damage_off_until_a_frame_commits() {
    use flui_layer::FullReason;

    let mut rig = Rig::new();
    rig.scene = super::tests::one_chunk_scene();
    let draw = |rig: &mut Rig, damage: DamageRegion| {
        let (answered, counters) = rig.damaged_frame(Path::Offscreen, damage);
        (
            Answer::of(&answered),
            counters.map(|counters| (counters.chunks_recorded, counters.recording_cache_hits)),
        )
    };
    for _ in 0..crate::record::cache::admission::DRAWS_TO_ADMIT {
        draw(&mut rig, DamageRegion::Full(FullReason::FirstFrame));
    }
    assert_eq!(
        draw(&mut rig, DamageRegion::Full(FullReason::FirstFrame)),
        (Answer::Presented, Some((0, 1))),
        "the admitted chunk replays"
    );

    rig.context.fail_next_frame();
    assert_eq!(
        draw(&mut rig, DamageRegion::Full(FullReason::DamageOff)),
        (Answer::Failed("Timeout"), None),
        "the frame that switched damage off fails"
    );
    rig.context.fail_next_frame();
    assert_eq!(
        draw(&mut rig, DamageRegion::Unchanged),
        (Answer::Failed("Timeout"), None),
        "a frame that owes nothing of its own fails too"
    );
    assert_eq!(
        draw(&mut rig, DamageRegion::Full(FullReason::FirstFrame)),
        (Answer::Presented, Some((1, 0))),
        "the switch stays on until a frame commits"
    );
    assert_eq!(
        draw(&mut rig, DamageRegion::Full(FullReason::FirstFrame)),
        (Answer::Presented, Some((0, 1))),
        "the committed frame paid it"
    );
}
