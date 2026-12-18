//! Every frame of a context's slot runs one sequence (`GpuContext::draw_slot`
//! over `FrameProtocol::run`): a window's frame and an offscreen slot's leave
//! the context in the same state on every exit.

use flui_foundation::{
    GpuFault,
    panic::{FirstPanic, discard_payload},
};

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
#[derive(Debug, PartialEq, Eq)]
struct Left {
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
    next: Answer,
}

/// Runs a frame on `path` of a rig whose slots have an image waiting, after
/// `arm` set up its exit.
fn exit(path: Path, arm: fn(&mut Rig, Path)) -> Left {
    let mut rig = Rig::new();
    rig.submit_image(40);
    arm(&mut rig, path);
    let flushes = rig.context.texture_flushes();
    let frames = rig.context.glyph_churn().map(|churn| churn.frames);
    let mut caught = FirstPanic::new();
    let returned = caught.contain(|| rig.reported_frame(path));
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
    Left {
        answer,
        reported,
        atlas_frames_closed: rig
            .context
            .glyph_churn()
            .zip(frames)
            .map(|(churn, before)| churn.frames - before),
        textures_on_device: attached.then(|| rig.textures_on_device(path)),
        flushes: rig.context.texture_flushes() - flushes,
        unwound_fault: rig.context.take_unwound_fault(),
        next: Answer::of(&rig.frame(path)),
    }
}

/// Each exit of a slot's frame, the window's and the offscreen slot's alike:
/// what the frame answers, whether it reports, whether the painter comes
/// back with its frame closed, where the slot's textures are, what was
/// flushed and kept, and that the slot's next frame draws.
///
/// Red-check: drop `finish_frame` from the offscreen frame's `finish` step
/// and the offscreen frames close no atlas frame; drop the painter's
/// `fault_at_submit` arming in `GpuContext::draw_slot` and the failure and
/// panic rows draw.
#[test]
fn every_exit_of_a_slot_frame_leaves_the_same_state_on_each_path() {
    const FRAME: &str = "injected panic between a slot's encoding and its submission";
    const CLEANUP: &str = "injected panic dropping a torn painter";
    const UPLOADS: &str = "injected panic after a slot's uploads";
    type Arm = fn(&mut Rig, Path);
    let rows: [(&str, Arm, Left); 9] = [
        (
            "presented",
            |_, _| {},
            Left {
                answer: Answer::Presented,
                reported: true,
                atlas_frames_closed: Some(1),
                textures_on_device: Some(true),
                flushes: 0,
                unwound_fault: None,
                next: Answer::Presented,
            },
        ),
        (
            "failed at its submission",
            |rig, _| rig.context.fail_next_frame(),
            Left {
                answer: Answer::Failed("Timeout"),
                reported: false,
                atlas_frames_closed: Some(1),
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                next: Answer::Presented,
            },
        ),
        (
            "refused by the device",
            |rig, _| rig.context.fault_next_frame(GpuFault::Validation),
            Left {
                answer: Answer::Refused(GpuFault::Validation),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(false),
                flushes: 1,
                unwound_fault: None,
                next: Answer::Presented,
            },
        ),
        (
            "panicked at its submission",
            |rig, _| rig.context.panic_in_next_frame(),
            Left {
                answer: Answer::Panicked(FRAME.to_owned()),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                next: Answer::Presented,
            },
        ),
        (
            "panicked at its submission and letting the painter go",
            |rig, _| {
                rig.context.panic_in_next_frame();
                rig.context.panic_in_next_cleanup();
            },
            Left {
                answer: Answer::Panicked(FRAME.to_owned()),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                next: Answer::Presented,
            },
        ),
        (
            "refused, then panicked letting the painter go",
            |rig, _| {
                rig.context.fault_next_frame(GpuFault::Validation);
                rig.context.panic_in_next_cleanup();
            },
            Left {
                answer: Answer::Panicked(CLEANUP.to_owned()),
                reported: false,
                atlas_frames_closed: None,
                textures_on_device: Some(false),
                flushes: 1,
                unwound_fault: Some(GpuFault::Validation),
                next: Answer::Presented,
            },
        ),
        (
            "panicked after its uploads",
            |rig, _| rig.context.panic_after_next_uploads(),
            Left {
                answer: Answer::Panicked(UPLOADS.to_owned()),
                reported: false,
                atlas_frames_closed: Some(0),
                textures_on_device: Some(true),
                flushes: 1,
                unwound_fault: None,
                next: Answer::Presented,
            },
        ),
        (
            "on a lost device",
            |rig, _| rig.context.lose_device(),
            Left {
                answer: Answer::Failed("DeviceLost"),
                reported: false,
                atlas_frames_closed: Some(0),
                textures_on_device: Some(false),
                flushes: 0,
                unwound_fault: None,
                next: Answer::Failed("DeviceLost"),
            },
        ),
        (
            "of a detached slot",
            |rig, path| {
                let slot = rig.slot(path);
                assert!(rig.context.detach(slot), "the slot was attached");
            },
            Left {
                answer: Answer::Failed("InvalidRenderTarget"),
                reported: false,
                atlas_frames_closed: Some(0),
                textures_on_device: None,
                flushes: 0,
                unwound_fault: None,
                next: Answer::Failed("InvalidRenderTarget"),
            },
        ),
    ];
    for (exit_name, arm, expected) in rows {
        for path in [Path::Window, Path::Offscreen] {
            assert_eq!(exit(path, arm), expected, "{path:?} {exit_name}");
        }
    }
}

/// A slot with nothing to draw into, a window whose surface was released or
/// an offscreen slot without a target, answers before its frame writes an
/// image or takes the painter: the painter closes no frame and the slot's
/// image still waits.
///
/// Red-check: let a slot with no target go on to `prepare_frame` in
/// `GpuContext::draw_slot` with a stand-in format and answer after it, and
/// the painter it took closes no frame of its own.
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
/// Red-check: drop the `select_font_source` call from
/// `OffscreenSlot::render` and the offscreen frame draws with the lent
/// scene's fonts.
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
