//! A display list or an effect layer whose recording panics is left out of its slot's frames, and
//! the frame it panicked in is drawn again at once without it (ADR-0540).
//!
//! What panics is a `tracing` subscriber, code the engine does not own, at an event the recording
//! raises: each list that draws a texture nobody registered raises one inside its open scope, and
//! an opacity layer one as it opens and one as it closes. So a list is broken for as long as a
//! texture of it is missing, and whole once it is there.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use flui_foundation::{
    FrameEpoch, FrameStamp, GpuFault, LayerFault, PresentationAddress, PresentationId, RenderId,
    SurfaceGeneration, UiRuntimeId,
    geometry::{DeviceSize, Matrix4, RRect, Rect},
    panic::{CaughtPanic, FirstPanic, discard_payload, payload_text},
};
use flui_layer::{
    BoundaryContent, Chunk, ClipRRectLayer, ContentBuilder, DamageRegion, EffectLayer, FullReason,
    OpacityLayer, Scene, SceneOp, SceneOwner, SceneSnapshot, SurfaceKey, TextureUpdates,
    TransformLayer,
};
use flui_painting::{
    Canvas, DisplayList,
    paint::{Clip, FilterQuality, Image, Paint, TextureId},
    styling::Color,
};

use super::GpuContext;
use super::tests::context_or_skip;
use crate::executor::{
    FrameStatus, PresentOutcome, RasterBackend as _, RasterCommand, RasterExecutor, RasterSender,
    RedrawOwed, SendOutcome, SlotConfig, SlotFailure, SlotId, SlotTarget,
};
use crate::frame::protocol::RasterCounters;
use crate::tests::support::PanicAtEvent;

const SIDE: u32 = 64;
const BLACK: [u8; 4] = [0, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// The event a list's missing texture raises inside its open scope.
pub(super) const AT_FAULT: &str = "a recording scope left out for its own fault";
/// The event an opacity layer raises as it opens, and the ones it raises as it closes.
const AT_OPENING: &str = "FramePainter::save_layer: ";
const AT_CLOSING: &str = "FramePainter::restore_layer: ";

/// A texture nobody registers.
pub(super) const MISSING: TextureId = TextureId::new(99_999);

/// What a scene is made of, in the order it draws.
#[derive(Clone)]
enum Piece {
    List(Arc<Chunk>),
    Effect(EffectLayer, Vec<Self>),
}

impl Piece {
    fn write(&self, content: &mut ContentBuilder) {
        match self {
            Self::List(chunk) => {
                let _entry = content.chunk(Arc::clone(chunk));
            }
            Self::Effect(effect, pieces) => {
                content.push_effect(effect.clone(), RenderId::new(500), 0);
                for piece in pieces {
                    piece.write(content);
                }
                let _entry = content.pop_effect();
            }
        }
    }
}

fn transform(matrix: Matrix4, pieces: Vec<Piece>) -> Piece {
    Piece::Effect(EffectLayer::from(TransformLayer::at_rest(matrix)), pieces)
}

fn moved(by: f64, pieces: Vec<Piece>) -> Piece {
    transform(Matrix4::translation(by, 0.0, 0.0), pieces)
}

fn half_shown(pieces: Vec<Piece>) -> Piece {
    Piece::Effect(EffectLayer::from(OpacityLayer::new(0.5)), pieces)
}

/// `pieces` under a rounded clip of the whole surface.
fn rounded(clip: Clip, pieces: Vec<Piece>) -> Piece {
    let surface = Rect::from_xywh(0.0, 0.0, 64.0, 64.0);
    let shape = RRect::from_rect_circular(surface, 4.0);
    Piece::Effect(EffectLayer::from(ClipRRectLayer::new(shape, clip)), pieces)
}

/// The square a list of render object `owner` fills: four in a row.
fn square(owner: usize) -> Rect<f64> {
    let column = u32::try_from(owner % 4).expect("a column");
    Rect::from_xywh(f64::from(column) * 16.0, 0.0, 12.0, 12.0)
}

/// A list of render object `owner`, of a version of its own in `scene`.
fn list_of(scene: &mut SceneOwner, owner: usize, commands: DisplayList) -> Piece {
    let version = scene.writer().next_content_version();
    let version = version.expect("a content version");
    let owner = RenderId::new(owner + 1);
    Piece::List(Arc::new(Chunk::new(owner, 0, version, commands)))
}

/// Makes `pieces` the content of `scene` on `surface`, and answers what of it changed.
fn publish<'a>(
    scene: &mut SceneOwner,
    surface: SurfaceKey,
    pieces: impl IntoIterator<Item = &'a Piece>,
) -> DamageRegion {
    let mut content = BoundaryContent::builder();
    for piece in pieces {
        piece.write(&mut content);
    }
    let mut writer = scene.writer();
    let node = writer.current().root();
    writer.push(SceneOp::Publish {
        node,
        content: Arc::new(content.finish()),
    });
    let _applied = scene.apply(surface).expect("the scene applies");
    scene.publication().damage
}

/// The colour in the middle of [`square`].
fn at(pixels: &[u8], owner: usize) -> [u8; 4] {
    px(
        pixels,
        u32::try_from(owner % 4).expect("a column") * 16 + 6,
        6,
    )
}

fn px(pixels: &[u8], x: u32, y: u32) -> [u8; 4] {
    let at = ((y * SIDE + x) * 4) as usize;
    [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
}

fn filled(rect: Rect<f64>, color: Color) -> DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(color).with_anti_alias(false));
    canvas.finish()
}

/// `owner`'s square in red, and `textures` over it.
pub(super) fn textured(owner: usize, textures: &[TextureId]) -> DisplayList {
    let mut canvas = Canvas::new();
    let red = Paint::fill(Color::RED).with_anti_alias(false);
    canvas.draw_rect(square(owner), &red);
    for texture in textures {
        canvas.draw_texture(*texture, square(owner), None, FilterQuality::None, 1.0);
    }
    canvas.finish()
}

/// What a frame came to.
#[derive(Debug)]
struct FrameOutcome {
    status: FrameStatus,
    counters: Option<RasterCounters>,
    /// What the panic of the slot's failure said.
    failed: Option<String>,
    /// What the panic of what the frame was drawn without said.
    left_out: Option<String>,
    /// Whether the slot asks for one more frame.
    owed: bool,
}

impl FrameOutcome {
    /// The kinds of what the frame left out: how many entries, and why the first.
    fn without(&self) -> (u64, Option<LayerFault>) {
        let counters = self.counters.as_ref().expect("a shown frame counts");
        let first = counters.first_left_out.map(|left| left.kind);
        (counters.chunks_left_out, first)
    }
}

/// An offscreen slot of a context and the scene it draws.
struct Stage {
    executor: RasterExecutor<GpuContext>,
    sender: RasterSender,
    slot: SlotId,
    address: PresentationAddress,
    generation: SurfaceGeneration,
    scene: SceneOwner,
}

impl Stage {
    fn open() -> Option<Self> {
        let (executor, sender) = RasterExecutor::new(
            context_or_skip()?,
            std::rc::Rc::new(flui_foundation::SystemClock),
            || {},
            || {},
        );
        let slot = sender.mint_slot().expect("a slot id is left");
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        let attach = RasterCommand::Attach {
            slot,
            address,
            target: SlotTarget::Offscreen {
                size: DeviceSize::new(SIDE as i32, SIDE as i32),
                format: wgpu::TextureFormat::Rgba8Unorm,
            },
            config: SlotConfig::new(),
        };
        let SendOutcome::Configured(generation) =
            sender.send(attach).expect("the attach is accepted")
        else {
            panic!("an attach of a positive size configures the slot");
        };
        Some(Self {
            executor,
            sender,
            slot,
            address,
            generation,
            scene: SceneOwner::new(),
        })
    }

    /// A list of render object `owner`, of a version of its own.
    fn list(&mut self, owner: usize, commands: DisplayList) -> Piece {
        list_of(&mut self.scene, owner, commands)
    }

    /// A list that draws [`MISSING`].
    fn broken(&mut self, owner: usize) -> Piece {
        self.list(owner, textured(owner, &[MISSING]))
    }

    /// Makes `pieces` the scene, over a black ground, and draws a frame of what changed.
    fn show(&mut self, pieces: &[Piece]) -> FrameOutcome {
        let ground = filled(Rect::from_xywh(0.0, 0.0, 64.0, 64.0), Color::BLACK);
        let ground = self.list(900, ground);
        let surface = SurfaceKey::new((SIDE, SIDE), self.generation);
        let damage = publish(
            &mut self.scene,
            surface,
            std::iter::once(&ground).chain(pieces),
        );
        self.draw(damage)
    }

    /// Draws the scene once more, whole.
    fn again(&mut self) -> FrameOutcome {
        self.draw(DamageRegion::Full(FullReason::FirstFrame))
    }

    fn draw(&mut self, damage: DamageRegion) -> FrameOutcome {
        let (slot, version) = (self.slot, self.scene.current().clone());
        let drawn = version.id();
        let stamp = FrameStamp::new(self.address, FrameEpoch::ZERO, self.generation);
        let snapshot = SceneSnapshot::new(stamp, damage, Scene::from_version(version));
        self.sender
            .send(RasterCommand::Frame { slot, snapshot })
            .expect("the frame is accepted");
        let _ = self.executor.step();
        let mut settled = Vec::new();
        self.sender.drain_outcomes(slot, &mut settled);
        assert_eq!(settled.len(), 1, "the frame settles once");
        let outcome = settled.pop().expect("BUG: one outcome is in the list");
        if outcome.status == FrameStatus::Presented {
            let _released = self.scene.completed(Some(drawn));
        }
        FrameOutcome {
            status: outcome.status,
            counters: outcome.counters,
            failed: match self.sender.take_failure(slot) {
                Some(SlotFailure::Panicked(caught)) => {
                    Some(caught.text().unwrap_or_default().to_owned())
                }
                Some(SlotFailure::Refused(error)) => Some(error.to_string()),
                None => None,
            },
            left_out: self
                .sender
                .take_left_out_panic(slot)
                .map(|caught| text_of(&caught)),
            owed: self.sender.take_redraw_owed(slot),
        }
    }

    fn pixels(&self) -> Vec<u8> {
        let context = self.executor.backend();
        context.read_slot(self.slot).expect("the slot reads back")
    }

    /// Gives the slot a blue image of `texture`.
    fn register(&mut self, texture: TextureId) {
        let image = Image::from_rgba8(1, 1, BLUE.to_vec());
        let updates = TextureUpdates::from_frames(vec![(texture, image)]);
        self.executor
            .backend_mut()
            .apply_slot_textures(self.slot, updates)
            .expect("the update applies");
    }

    /// How many entries the slot's record holds.
    fn held(&self) -> usize {
        let record = self.executor.backend().slots.get(self.slot);
        record.expect("the slot is attached").poisoned.len()
    }
}

/// What a caught panic said.
fn text_of(caught: &CaughtPanic) -> String {
    caught.text().unwrap_or_default().to_owned()
}

/// Runs `body` while the recording panics at every event of `marker`, counted into `panics`.
pub(super) fn panicking_at<R>(
    marker: &'static str,
    panics: &Arc<AtomicUsize>,
    body: impl FnOnce() -> R,
) -> R {
    let subscriber = PanicAtEvent::each(marker, Arc::clone(panics));
    tracing::subscriber::with_default(subscriber, body)
}

/// Of a scene of a list that panics between two whole ones the frame shows the whole ones, and the
/// next frame does not meet the panic again. It is told of as what the frame was drawn without
/// and as no failure of the slot, and no window repaints for it.
///
/// Red-check: count a painter reset for a panic the frame was drawn without, and the epoch moves.
/// ```diff
/// src/executor/draw.rs
/// +        shared.note_painter_reset();
///          let extra = slot.inbox.lock().left_out.hold(caught);
/// ```
#[test]
fn a_list_that_panics_is_left_out_and_its_frame_is_shown() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    let epoch = stage.sender.device().painter_epoch;
    let before = stage.list(0, filled(square(0), Color::GREEN));
    let broken = stage.broken(1);
    let after = stage.list(2, filled(square(2), Color::GREEN));
    let scene = [before, broken, after];

    let first = panicking_at(AT_FAULT, &panics, || stage.show(&scene));
    assert_eq!(first.status, FrameStatus::Presented);
    assert_eq!(first.failed, None);
    let told = first.left_out.as_deref();
    assert_eq!(told, Some("injected panic at a tracing event, number 1"));
    assert_eq!(first.without(), (1, Some(LayerFault::Panicked)));
    assert!(!first.owed, "nothing waits");
    assert_eq!(panics.load(Relaxed), 1);
    let pixels = stage.pixels();
    let shown = [0, 1, 2].map(|owner| at(&pixels, owner));
    assert_eq!(shown, [GREEN, BLACK, GREEN]);

    let second = panicking_at(AT_FAULT, &panics, || stage.again());
    assert_eq!(second.status, FrameStatus::Presented);
    assert_eq!(second.left_out, None);
    assert_eq!(second.without(), (1, Some(LayerFault::Panicked)));
    assert_eq!(panics.load(Relaxed), 1, "the list is not recorded again");
    assert_eq!(stage.pixels(), pixels);
    assert_eq!(stage.sender.device().painter_epoch, epoch);
}

/// An effect layer that panics as it opens is left out with what it holds.
///
/// Red-check: answer `Step::Descend` for an entry `begin_entry` leaves out and its list draws.
/// ```diff
/// src/layers/recorder.rs
///          if !self.begin_entry(site, item) {
/// -            return Step::SkipSubtree;
/// +            return Step::Descend;
/// ```
#[test]
fn an_effect_that_panics_as_it_opens_is_left_out_with_its_subtree() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    let inside = stage.list(0, filled(square(0), Color::RED));
    let beside = stage.list(1, filled(square(1), Color::GREEN));
    let scene = [half_shown(vec![inside]), beside];
    let first = panicking_at(AT_OPENING, &panics, || stage.show(&scene));
    assert_eq!(first.status, FrameStatus::Presented);
    assert!(first.left_out.is_some());
    assert_eq!(first.without(), (1, Some(LayerFault::Panicked)));
    let pixels = stage.pixels();
    assert_eq!([0, 1].map(|owner| at(&pixels, owner)), [BLACK, GREEN]);

    let second = panicking_at(AT_OPENING, &panics, || stage.again());
    assert_eq!(second.without(), (1, Some(LayerFault::Panicked)));
    assert_eq!(panics.load(Relaxed), 1, "the layer is not opened again");
}

/// An effect layer that panics as it closes has recorded what it holds: the panic has no place of
/// its own and is the frame's.
///
/// Red-check: leave the note of an entry in place when its recording ends (`end_entry`) and the
/// layer's list, which is whole, is left out.
/// ```diff
/// src/painter.rs
/// -        self.poisoned.end(scene);
/// +        let _ = scene;
/// ```
#[test]
fn an_effect_that_panics_as_it_closes_fails_its_frame() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    let inside = stage.list(0, filled(square(0), Color::RED));
    let scene = [half_shown(vec![inside])];
    let first = panicking_at(AT_CLOSING, &panics, || stage.show(&scene));
    assert_eq!(first.status, FrameStatus::Retry);
    assert!(first.failed.is_some());
    assert_eq!(first.left_out, None);
    assert_eq!(panics.load(Relaxed), 1, "the frame is drawn once");
    assert_eq!(stage.held(), 0);
    assert_eq!(stage.again().without(), (0, None));
}

/// A panic with no place that follows a held list is the frame's, not the list's, and one before
/// the walk leaves the record as it was.
///
/// Red-check: let the painter of a draw that did not begin go with the record and the list is held
/// no more.
/// ```diff
/// src/gpu_context/draw.rs
/// -            self.swap_poisoned(slot, &mut painter);
///          }
///          painter.set_active_slot(None);
/// ```
#[test]
fn a_panic_beside_a_held_list_is_the_frames() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    let whole = stage.list(0, filled(square(0), Color::RED));
    let broken = stage.broken(1);
    let scene = [half_shown(vec![whole, broken])];
    let first = panicking_at(AT_FAULT, &panics, || stage.show(&scene));
    assert!(first.left_out.is_some());
    assert_eq!(stage.held(), 1);

    let closing = panicking_at(AT_CLOSING, &Arc::default(), || stage.again());
    assert_eq!(closing.status, FrameStatus::Retry);
    assert!(closing.failed.is_some());
    assert_eq!((closing.left_out, stage.held()), (None, 1));

    stage.executor.backend_mut().panic_in_next_draw_setup();
    let setup = stage.again();
    assert_eq!(setup.status, FrameStatus::Retry);
    assert!(setup.failed.is_some());
    assert_eq!(stage.held(), 1);
    let last = panicking_at(AT_FAULT, &panics, || stage.again());
    assert_eq!(last.without(), (1, Some(LayerFault::Panicked)));
    assert_eq!(panics.load(Relaxed), 1, "the list is not recorded again");
}

/// A held list is tried again once anything it is recorded from is another, and only then: it
/// panics once more after each such change, and after no other.
///
/// Red-check: leave the content or the transform out of `RecordedFrom`'s comparison and its rows
/// count no panic; key a planar transform by its whole matrix and the scroll counts one.
/// ```diff
/// src/painter/poisoned.rs
/// -        same_content
/// -            && self.transform == other.transform
/// +        self.transform == other.transform
/// ```
/// ```diff
/// src/painter/poisoned.rs
/// -            && self.transform == other.transform
/// ```
/// ```diff
/// src/painter/poisoned.rs
/// -        match RasterKey::from_ctm(ctm) {
/// +        match None::<(RasterKey, ())> {
/// ```
#[test]
fn a_held_list_is_tried_when_what_it_is_recorded_from_changes() {
    type Change = fn(&mut Stage, &Piece) -> FrameOutcome;
    const LATER: TextureId = TextureId::new(77_001);

    let changes: [(&str, Change, usize); 11] = [
        ("nothing", |stage, _| stage.again(), 0),
        (
            "a scroll by whole pixels",
            |stage, list| stage.show(&[moved(3.0, vec![list.clone()])]),
            0,
        ),
        (
            "a neighbour's repaint",
            |stage, list| {
                let neighbour = stage.list(2, filled(square(2), Color::GREEN));
                stage.show(&[moved(0.0, vec![list.clone()]), neighbour])
            },
            0,
        ),
        (
            "a texture it does not draw",
            |stage, _| {
                stage.register(TextureId::new(55_005));
                // Every list that draws a texture is asked again: which one changed is not kept.
                stage.again()
            },
            1,
        ),
        (
            "a clip above it of whole pixels",
            |stage, list| stage.show(&[rounded(Clip::HardEdge, vec![list.clone()])]),
            0,
        ),
        (
            "a clip above it that leaves parts of pixels",
            |stage, list| stage.show(&[rounded(Clip::AntiAlias, vec![list.clone()])]),
            1,
        ),
        (
            "a move by a part of a pixel",
            |stage, list| stage.show(&[moved(0.25, vec![list.clone()])]),
            1,
        ),
        (
            "a scale",
            |stage, list| {
                let scale = Matrix4::scaling(1.5, 1.5, 1.0);
                stage.show(&[transform(scale, vec![list.clone()])])
            },
            1,
        ),
        (
            "a perspective",
            |stage, list| {
                let mut tilted = Matrix4::IDENTITY;
                tilted[3] = 0.001;
                stage.show(&[transform(tilted, vec![list.clone()])])
            },
            1,
        ),
        (
            "a repaint",
            |stage, _| {
                let repainted = stage.broken(1);
                stage.show(&[moved(0.0, vec![repainted])])
            },
            1,
        ),
        (
            "a texture it draws",
            |stage, _| {
                stage.register(LATER);
                stage.again()
            },
            1,
        ),
    ];
    for (name, change, panicked) in changes {
        let Some(mut stage) = Stage::open() else {
            return;
        };
        let panics = Arc::default();
        panicking_at(AT_FAULT, &panics, || {
            let list = stage.list(1, textured(1, &[MISSING, LATER]));
            let first = stage.show(&[moved(0.0, vec![list.clone()])]);
            assert!(first.left_out.is_some(), "{name}: precondition");
            panics.store(0, Relaxed);
            let changed = change(&mut stage, &list);
            assert_eq!(changed.status, FrameStatus::Presented, "{name}");
            assert_eq!(panics.load(Relaxed), panicked, "{name}");
            assert_eq!(changed.left_out, None, "{name}: it was told of before");
            let left_out = (1, Some(LayerFault::Panicked));
            assert_eq!(changed.without(), left_out, "{name}: and is left out");
            assert_eq!(stage.again().without(), left_out, "{name}: as before");
            assert_eq!(panics.load(Relaxed), panicked, "{name}: not tried again");
        });
    }
}

/// A held list whose texture came is drawn by the slot's next frame, though the scene is the same.
///
/// Red-check: leave `PoisonedEntries::textures_changed` out of `GpuContext::apply_slot_textures`
/// and the list is left out again.
/// ```diff
/// src/gpu_context/textures.rs
/// -                drawing.poisoned.textures_changed();
/// ```
#[test]
fn a_held_list_draws_once_the_texture_it_waited_for_is_there() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    let list = stage.list(1, textured(1, &[MISSING]));
    panicking_at(AT_FAULT, &panics, || {
        let first = stage.show(std::slice::from_ref(&list));
        assert!(first.left_out.is_some());
        stage.register(MISSING);
        let second = stage.draw(DamageRegion::Unchanged);
        assert_eq!(second.status, FrameStatus::Presented);
        assert_eq!(second.without(), (0, None));
        assert!(!second.owed);
    });
    assert_eq!(at(&stage.pixels(), 1), BLUE);
    assert_eq!(stage.held(), 0, "one that drew is held no more");
    assert_eq!(panics.load(Relaxed), 1);
}

/// A window is owed the region of a held list once the texture the list draws is there: a frame
/// of a scene that says nothing changed draws that region, the next the whole window, since the
/// first was partial, and then none is drawn. An offscreen slot has no image to keep and draws
/// every frame in full.
///
/// Red-check: leave `note_missing_texture` out of `Recorder::begin_entry` and the window's
/// second frame draws nothing.
/// ```diff
/// src/layers/recorder.rs
/// -            (self.backend.painter_mut()).note_missing_texture(*texture, bounds);
/// ```
#[test]
fn a_window_draws_the_region_of_a_held_list_whose_texture_came() {
    use super::refusal_tests::{Path, Rig};

    let mut rig = Rig::new();
    let mut builder = flui_layer::SceneBuilder::new();
    builder.add_picture(textured(1, &[MISSING]));
    rig.scene = builder.build();
    let panics = Arc::default();
    panicking_at(AT_FAULT, &panics, || {
        let first = rig.frame(Path::Window);
        assert!(matches!(first, Ok(PresentOutcome::Presented)), "{first:?}");
        let image = Image::from_rgba8(1, 1, BLUE.to_vec());
        let updates = TextureUpdates::from_frames(vec![(MISSING, image)]);
        let applied = rig.context.apply_slot_textures(rig.window, updates);
        applied.expect("the update applies");

        assert_eq!(rig.unchanged_window_frame(), Some((1, 0)));
    });
    assert_eq!(rig.unchanged_window_frame(), Some((0, 0)), "it was partial");
    assert_eq!(rig.unchanged_window_frame(), None);
    assert_eq!(panics.load(Relaxed), 1);
    let told = rig.context.take_slot_left_out_panic(rig.window);
    drop(told.expect("the panic is told of"));
}

/// A held effect layer that a partial frame draws again reaches past the frame's region, and the
/// window's image lacks it there: the window asks for one more frame, which draws it whole.
///
/// Red-check: leave `drawn_again` out of `PoisonedEntries::owes_a_frame` and the window asks for
/// no frame and draws none.
/// ```diff
/// src/painter/poisoned.rs
/// -        (was_partial && self.drawn_again) || self.waits()
/// +        self.waits()
/// ```
#[test]
fn a_window_draws_the_rest_of_an_effect_a_partial_frame_drew_again() {
    use super::refusal_tests::{Path, Rig};

    let surface = SurfaceKey::new((32, 32), SurfaceGeneration::ZERO);
    let mut rig = Rig::new();
    let mut scene = SceneOwner::new();
    let kept = list_of(&mut scene, 1, filled(square(1), Color::GREEN));
    let repainted = |rig: &mut Rig, scene: &mut SceneOwner| {
        let list = list_of(scene, 0, filled(square(0), Color::RED));
        let damage = publish(scene, surface, [&half_shown(vec![list, kept.clone()])]);
        rig.scene = Scene::from_version(scene.current().clone());
        damage
    };
    let damage = repainted(&mut rig, &mut scene);
    let (first, _) = panicking_at(AT_OPENING, &Arc::default(), || {
        rig.damaged_frame(Path::Window, damage)
    });
    assert!(matches!(first, Ok(PresentOutcome::Presented)), "{first:?}");
    let told = rig.context.take_slot_left_out_panic(rig.window);
    drop(told.expect("the panic is told of"));
    let _released = scene.completed(Some(scene.current().id()));

    let damage = repainted(&mut rig, &mut scene);
    let (second, counters) = rig.damaged_frame(Path::Window, damage);
    assert!(
        matches!(second, Ok(PresentOutcome::Presented)),
        "{second:?}"
    );
    let drawn = counters.map(|counters| (counters.region_passes, counters.chunks_left_out));
    assert_eq!(drawn, Some((1, 0)), "the first list alone changed");
    let owed = rig.context.owes_redraw(rig.window);
    assert_eq!(owed, Some(RedrawOwed::Entries));
    assert_eq!(rig.unchanged_window_frame(), Some((0, 0)));
    assert_eq!(rig.context.owes_redraw(rig.window), None);
    assert_eq!(rig.unchanged_window_frame(), None);
}

/// Of three held lists that were repainted a frame tries one and panics once. The slot asks for
/// one more frame while some wait, each frame tries the next, and then it asks for none.
///
/// Red-check: try every due entry whatever the frame met before and the second frame panics three
/// times; ask for a frame once a scene, as for glyphs, and the last list is never tried.
/// ```diff
/// src/painter/poisoned.rs
/// -                let tried = has_the_turn && !self.tried_in_vain;
/// +                let tried = true;
/// ```
/// ```diff
/// src/executor/redraw.rs
/// -            Some(RedrawOwed::Entries) => *asked = true,
/// +            Some(RedrawOwed::Entries) => {
/// +                if self.for_glyphs_of.replace(scene) != Some(scene) {
/// +                    *asked = true;
/// +                }
/// +            }
/// ```
#[test]
fn a_frame_tries_one_due_list_and_owes_a_frame_for_the_rest() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    panicking_at(AT_FAULT, &panics, || {
        let lists = [0, 1, 2].map(|owner| stage.broken(owner));
        let first = stage.show(&lists);
        assert_eq!(first.status, FrameStatus::Presented);
        assert_eq!(first.without().0, 3);
        assert!(!first.owed, "each was met by a draw of its own");
        assert_eq!(panics.load(Relaxed), 3);

        let repainted = [0, 1, 2].map(|owner| stage.broken(owner));
        let frames = [
            stage.show(&repainted),
            stage.again(),
            stage.again(),
            stage.again(),
        ];
        let owed = frames.each_ref().map(|frame| frame.owed);
        assert_eq!(owed, [true, true, false, false]);
        assert!(frames.iter().all(|frame| frame.without().0 == 3));
        assert_eq!(panics.load(Relaxed), 6, "one a frame until each was tried");
    });
}

/// Lists that are whole again are drawn by one frame, however many were held.
///
/// Red-check: end the frame's tries at the first entry it tries, whole or not, and the second
/// list waits.
/// ```diff
/// src/painter/poisoned.rs
///                      held.waits_since.get_or_insert(self.frame);
///                  }
/// +                self.tried_in_vain |= tried;
/// ```
#[test]
fn lists_that_are_whole_again_are_drawn_by_one_frame() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    panicking_at(AT_FAULT, &panics, || {
        let broken = [0, 1, 2].map(|owner| stage.broken(owner));
        let _first = stage.show(&broken);
        let whole = [0, 1, 2].map(|owner| stage.list(owner, filled(square(owner), Color::GREEN)));
        let second = stage.show(&whole);
        assert_eq!(second.without(), (0, None));
        assert!(!second.owed);
    });
    let pixels = stage.pixels();
    assert_eq!([0, 1, 2].map(|owner| at(&pixels, owner)), [GREEN; 3]);
    assert_eq!(panics.load(Relaxed), 3);
}

/// A list that panics in every version of an animation is told of once, as it is first held.
/// Every frame is shown, for one panic each.
///
/// Red-check: hold the payload of a place that is held already and each frame is told of.
/// ```diff
/// src/gpu_context/poisoned.rs
/// -            PoisonOutcome::Again(_) => Some(unwound),
/// +            PoisonOutcome::Again(_) => record.left_out_panic.hold(unwound),
/// ```
#[test]
fn a_list_that_panics_in_every_version_is_reported_once() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let [panics, held, again] = [(); 3].map(|()| Arc::<AtomicUsize>::default());
    let subscriber = PanicAtEvent::each(AT_FAULT, Arc::clone(&panics))
        .and_counts("entry_poisoned", Arc::clone(&held))
        .and_counts("entry_still_poisoned", Arc::clone(&again));
    tracing::subscriber::with_default(subscriber, || {
        for frame in 0..4 {
            let list = stage.broken(1);
            let frame_outcome = stage.show(&[list]);
            assert_eq!(
                frame_outcome.status,
                FrameStatus::Presented,
                "frame {frame}"
            );
            assert_eq!(
                frame_outcome.left_out.is_some(),
                frame == 0,
                "frame {frame}"
            );
            assert!(!frame_outcome.owed, "frame {frame}");
        }
    });
    let counts = [&panics, &held, &again].map(|count| count.load(Relaxed));
    assert_eq!(counts, [4, 1, 3]);
}

/// Of two lists that panic in one frame both are left out, and the first is the one reported.
///
/// Red-check: put a later payload in the place of the one held and the second is reported.
/// ```diff
/// src/frame/left_out_panic.rs
/// -            Some(_) => Some(caught),
/// +            Some(_) => self.0.replace(caught),
/// ```
#[test]
fn two_lists_that_panic_in_one_frame_are_both_left_out() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    let lists = [
        stage.broken(0),
        stage.list(1, filled(square(1), Color::GREEN)),
        stage.broken(2),
    ];
    let first = panicking_at(AT_FAULT, &panics, || stage.show(&lists));
    assert_eq!(first.status, FrameStatus::Presented);
    assert_eq!(first.without(), (2, Some(LayerFault::Panicked)));
    let told = first.left_out.as_deref();
    assert_eq!(told, Some("injected panic at a tracing event, number 1"));
    let pixels = stage.pixels();
    let shown = [0, 1, 2].map(|owner| at(&pixels, owner));
    assert_eq!(shown, [BLACK, GREEN, BLACK]);
}

/// A fault of the GPU captured beside the panic decides the frame, which is not drawn again on
/// a device that refused its work; the slot's next frame tries the list anew.
///
/// Red-check: draw again whatever the frame's error window holds and the frame is shown.
/// ```diff
/// src/gpu_context/draw.rs
/// -            clean &= self.domain.frame_errors().unwound().is_none();
/// ```
#[test]
fn a_fault_beside_a_panic_decides_the_frame() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    let whole = stage.list(0, filled(square(0), Color::GREEN));
    let _warm = stage.show(std::slice::from_ref(&whole));
    let broken = stage.broken(1);
    panicking_at(AT_FAULT, &panics, || {
        stage
            .executor
            .backend()
            .fault_next_frame(GpuFault::Validation);
        let first = stage.show(&[whole.clone(), broken.clone()]);
        assert_eq!(first.status, FrameStatus::Retry);
        assert!(first.failed.is_some(), "the panic is the frame's failure");
        assert_eq!(first.left_out, None);
        assert_eq!(panics.load(Relaxed), 1);

        let second = stage.again();
        assert_eq!(second.status, FrameStatus::Presented);
        assert!(second.left_out.is_some());
        assert_eq!(panics.load(Relaxed), 2);
    });
}

/// A window beside the slot whose list panicked draws what changed in it and no more, with the new
/// painter.
///
/// Red-check: owe every window a full frame as a painter is dropped and the second count is 0.
/// ```diff
/// src/gpu_context/warmup.rs
/// +        for (_, record) in self.slots.iter_mut() {
/// +            if let ContextSlot::Window(window) = &mut record.target {
/// +                window.reset_after_late_fault(None);
/// +            }
/// +        }
///          self.painter_reports.gather(&mut painter);
/// ```
#[test]
fn a_contained_panic_costs_the_other_window_no_repaint() {
    use super::refusal_tests::{Path, Rig};

    let mut rig = Rig::new();
    let corner = |rig: &mut Rig| {
        let corner = Rect::from_ltrb(0.0, 0.0, 4.0, 4.0);
        let corner = flui_layer::DamageRect::try_enclosing(corner, (32, 32))
            .expect("a finite rect")
            .expect("a rect on the surface");
        let damage = DamageRegion::Region(flui_layer::Region::new(corner));
        let (answered, counters) = rig.damaged_frame(Path::Window, damage);
        assert!(answered.is_ok(), "{answered:?}");
        counters.map(|counters| counters.region_passes)
    };
    assert_eq!(corner(&mut rig), Some(1), "precondition: a partial frame");

    let mut builder = flui_layer::SceneBuilder::new();
    builder.add_picture(textured(1, &[MISSING]));
    let whole = std::mem::replace(&mut rig.scene, builder.build());
    let panics = Arc::default();
    let answered = panicking_at(AT_FAULT, &panics, || rig.frame(Path::Offscreen));
    assert!(answered.is_ok(), "{answered:?}");
    rig.scene = whole;
    let told = rig.context.take_slot_left_out_panic(rig.offscreen);
    drop(told.expect("the panic is told of"));

    assert_eq!(corner(&mut rig), Some(1));
}

/// Drawing on another device asks for a held list again: what panicked may have been a limit of
/// the device it was recorded for.
///
/// Red-check: leave `PoisonedEntries::leave_device` out of `SlotRecord::leave_device` and the
/// list is not recorded.
/// ```diff
/// src/gpu_context/slots.rs
/// -        self.poisoned.leave_device();
/// ```
#[test]
fn a_rebuilt_device_is_asked_for_a_held_list_again() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let panics = Arc::default();
    panicking_at(AT_FAULT, &panics, || {
        let list = stage.broken(1);
        assert!(stage.show(&[list]).left_out.is_some());
        stage.executor.backend().lose_device();
        assert_eq!(stage.again().status, FrameStatus::DeviceLost);
        stage.executor.backend_mut().await_device_request();
        let _ = stage.executor.step();
        let slot = stage.slot;
        let status = stage
            .sender
            .slot_status(slot)
            .expect("the slot is attached");
        stage.generation = status.required_generation;
        let frame_outcome = stage.again();
        assert_eq!(frame_outcome.status, FrameStatus::Presented);
        assert!(
            frame_outcome.left_out.is_some(),
            "a panic on the new device is told of"
        );
        assert_eq!(panics.load(Relaxed), 2);
    });
}

/// A capture is of the scene as it is: the panic is its caller's, the second time as the first.
///
/// Red-check: let a capture leave out what it panics on, as a frame does, and it returns pixels.
/// ```diff
/// src/gpu_context/draw.rs
/// -        if let SlotDraw::Frame { .. } = draw {
/// +        {
///              self.swap_poisoned(slot, &mut prepared.painter);
/// @@
/// -        if let SlotDraw::Frame { .. } = draw {
/// +        {
///              self.swap_poisoned(slot, &mut painter);
///          }
///          scene_images::take_back(&mut self.slots, &mut painter);
/// @@
/// -                && matches!(draw, SlotDraw::Frame { .. })
/// ```
#[test]
fn a_capture_resumes_the_panic_of_a_list() {
    let Some(renderer) = crate::tests::support::renderer_or_skip() else {
        return;
    };
    let mut builder = flui_layer::SceneBuilder::new();
    builder.add_picture(textured(1, &[MISSING]));
    let scene = builder.build();
    let panics = Arc::default();
    for capture in 1..=2 {
        let mut caught = FirstPanic::new();
        let pixels = panicking_at(AT_FAULT, &panics, || {
            caught.contain(|| renderer.render_scene(&scene, (SIDE, SIDE)))
        });
        assert!(pixels.is_none(), "capture {capture} unwinds");
        discard_payload(caught.into_payload().expect("the panic is held"));
        assert_eq!(panics.load(Relaxed), capture);
    }
    let pixels = renderer.render_scene(&scene, (SIDE, SIDE));
    assert!(pixels.is_ok(), "the renderer draws after them");
}

/// Shapes enough that a frame draws its fills from triangles, each cut by lyon once.
fn stars(radius: f64) -> DisplayList {
    use flui_foundation::geometry::{Offset, Point};
    use flui_painting::paint::Path;

    let mut star = Path::new();
    for corner in 0..80_u32 {
        let angle = f64::from(corner) * std::f64::consts::PI / 40.0;
        let radius = if corner % 2 == 0 {
            radius
        } else {
            radius * 0.6
        };
        let to = Point::new(radius * angle.cos(), radius * angle.sin());
        if corner == 0 {
            star.move_to(to);
        } else {
            star.line_to(to);
        }
    }
    star.close();
    let mut canvas = Canvas::new();
    for copy in 0..200_u32 {
        canvas.save();
        let place = Offset::new(f64::from(copy % 10) * 6.0, f64::from(copy / 10) * 3.0);
        canvas.translate(place.dx, place.dy);
        canvas.draw_path(&star, &Paint::fill(Color::GREEN));
        canvas.restore();
    }
    canvas.finish()
}

/// A panic of the tessellator, which cuts a fill the frame's tiles draw already, leaves the frame
/// on its tiles and costs no painter. The fill is not cut again, and the panic is told of; a
/// capture of the same scene draws and then hands its caller the panic.
///
/// Red-check: let the panic of `PathCache::cut_tile_mesh` out and the frame is drawn by a second
/// painter, or fails.
/// ```diff
/// src/record/path_cache.rs
/// -        let cut = self.cut_panic.contain(|| {
/// +        let cut = Some({
/// ```
#[test]
fn a_fill_whose_tessellation_panics_is_drawn_from_tiles() {
    let Some(mut stage) = Stage::open() else {
        return;
    };
    let list = stage.list(1, stars(6.0));
    let _warm = stage.show(&[]);
    let atlases = stage.executor.backend().builds().glyph_atlases;
    let tessellator = |stage: &mut Stage| {
        let painter = (stage.executor.backend_mut().painter.as_mut()).expect("the painter is kept");
        painter.panic_in_next_tessellation();
    };
    tessellator(&mut stage);
    let first = stage.show(std::slice::from_ref(&list));
    assert_eq!(first.status, FrameStatus::Presented);
    assert_eq!(first.left_out.as_deref(), Some("injected panic in lyon"));
    assert_eq!(first.without(), (0, None), "every list is drawn");
    let from_tiles = stage.pixels();
    assert_ne!(from_tiles, vec![0; from_tiles.len()]);
    assert_eq!(stage.executor.backend().builds().glyph_atlases, atlases);

    tessellator(&mut stage);
    let second = stage.again();
    assert_eq!(second.left_out, None, "the fill is not cut again");
    assert_eq!(stage.pixels(), from_tiles);

    tessellator(&mut stage);
    let mut builder = flui_layer::SceneBuilder::new();
    builder.add_picture(stars(5.0));
    let scene = builder.build();
    let slot = stage.slot;
    let mut caught = FirstPanic::new();
    let drawn = caught.contain(|| {
        stage
            .executor
            .backend_mut()
            .render_slot(slot, &scene, flui_layer::TrackTime::REST)
    });
    assert!(drawn.is_none(), "a capture unwinds");
    let payload = caught.into_payload().expect("the panic is held");
    assert_eq!(payload_text(&*payload), Some("injected panic in lyon"));
    discard_payload(payload);
    let captured = stage.pixels();
    assert_ne!(captured, from_tiles, "its pixels are drawn");
}
