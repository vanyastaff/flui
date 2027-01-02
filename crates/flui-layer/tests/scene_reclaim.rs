//! What an owner releases comes back emptied through `reclaim` and
//! `restock`, and its next applies and composited-layer updates write into it
//! instead of allocating, while every version someone still holds keeps what
//! it was applied with (ADR-0304 §7).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use flui_foundation::SurfaceGeneration;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};
use flui_foundation::{RenderId, TextDirection};
use flui_layer::EffectLayer;
use flui_layer::{
    AnnotatedRegionLayer, AnnotationScratch, AppliedPatch, BoundaryContent, Chunk, ContentBuilder,
    ContentExtent, ContentVersion, EntryIndex, LayerLink, LeaderLayer, Placement, ReleasedContents,
    ResyncReason, SceneNodeId, SceneOp, SceneOwner, SceneVersion, SceneWriter, SurfaceKey,
    TransformLayer,
};
use flui_painting::glyphs::FontBytes;
use flui_painting::styling::Color;
use flui_painting::testing::{paragraph_with_font_bytes, record};
use flui_painting::typography::TextSpan;
use flui_painting::{
    Canvas, DisplayList, DrawOp, FontCollection, TextContext, TextPainter, paint::Paint,
};

const SURFACE: SurfaceKey = SurfaceKey::new((800, 600), SurfaceGeneration::ZERO);

/// Boundaries under the root: more than a table leaf holds, so a write
/// copies a branch as well as a leaf.
const NODES: usize = 12;

fn chunk(owner: usize, version: ContentVersion) -> Arc<Chunk> {
    let mut canvas = Canvas::new();
    canvas.draw_rect(
        Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
        &Paint::fill(Color::RED),
    );
    Arc::new(Chunk::new(
        RenderId::new(owner),
        0,
        version,
        canvas.finish(),
    ))
}

fn translate(dx: f64) -> EffectLayer {
    EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(dx, 0.0, 0.0)))
}

/// A scene of `NODES` boundaries, each one transform over one chunk, slotted
/// under the root.
struct Scene {
    owner: SceneOwner,
    nodes: Vec<SceneNodeId>,
    effect: EntryIndex,
    /// An entry that is no effect: the chunk under it.
    plain: EntryIndex,
}

impl Scene {
    fn new() -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let nodes: Vec<SceneNodeId> = (0..NODES).map(|_| writer.mint_node()).collect();
        let mut effect = None;
        let mut plain = None;
        for (index, &node) in nodes.iter().enumerate() {
            let mut content = BoundaryContent::builder();
            effect = Some(content.push_effect(translate(0.0), RenderId::new(index + 1), 0));
            plain = Some(content.chunk(chunk(index + 1, version)));
            content.pop_effect();
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(content.finish()),
            });
            writer.push(SceneOp::Place {
                node,
                placement: Placement::try_new(Offset::new(20.0 * index as f64, 0.0))
                    .expect("a finite offset"),
            });
        }
        let mut holder = BoundaryContent::builder();
        for &node in &nodes {
            holder.slot(node);
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::new(holder.finish()),
        });
        drop(owner.apply(SURFACE).expect("the first frame applies"));
        Self {
            owner,
            nodes,
            effect: effect.expect("each boundary has its effect"),
            plain: plain.expect("each boundary has its chunk"),
        }
    }

    /// Moves boundary `at` by `dx` with a composited-layer update.
    fn slide(&mut self, at: usize, dx: f64) -> AppliedPatch {
        let node = self.nodes[at];
        let content = Arc::clone(
            self.owner
                .current()
                .node(node)
                .expect("a live boundary")
                .content(),
        );
        let mut writer = self.owner.writer();
        let moved = writer
            .with_effects(&content, [(self.effect, translate(dx))])
            .expect("the boundary's effect");
        writer.push(SceneOp::Publish {
            node,
            content: moved,
        });
        drop(content);
        self.owner.apply(SURFACE).expect("an effect update applies")
    }
}

fn picture(version: &SceneVersion) -> String {
    format!("{:?}", version.flatten())
}

/// A version the raster side, a pipeline or a probe still holds keeps every
/// node it was applied with while the owner reuses what it held alone, and
/// the current version equals one built by an owner that reclaims nothing.
#[test]
fn reclaimed_buffers_never_change_a_version_someone_holds() {
    let mut reclaiming = Scene::new();
    let mut control = Scene::new();
    let mut held: Vec<(SceneVersion, String)> = Vec::new();
    for frame in 0..48_usize {
        let at = (frame * 5) % NODES;
        let dx = frame as f64;
        let released = reclaiming.slide(at, dx).released;
        drop(control.slide(at, dx));
        let current = reclaiming.owner.current().clone();
        assert_eq!(
            picture(&current),
            picture(control.owner.current()),
            "frame {frame}: the reclaiming owner draws what the control does"
        );
        // Every third version is held for a while, as a raster side holds the
        // one it draws.
        if frame % 3 == 0 {
            held.push((current.clone(), picture(&current)));
        }
        if held.len() > 4 {
            held.remove(0);
        }
        let shown = (frame % 2 == 0).then(|| current.id());
        drop(current);
        reclaiming.owner.restock(released.reclaim());
        let completed = reclaiming.owner.completed(shown);
        reclaiming.owner.restock(completed.reclaim());
        for (version, drawn) in &held {
            assert_eq!(
                &picture(version),
                drawn,
                "frame {frame}: a held version kept what it was applied with"
            );
        }
    }
}

/// Once the raster side lets go of a version and a completion hands it back,
/// the owner holds its emptied nodes and contents, and the next update takes
/// them.
#[test]
fn an_update_writes_into_what_the_owner_reclaimed() {
    let mut scene = Scene::new();
    let first = scene.slide(0, 1.0);
    scene.owner.restock(first.released.reclaim());
    let raster = scene.owner.current().clone();
    let second = scene.slide(0, 2.0);
    scene.owner.restock(second.released.reclaim());
    assert_eq!(
        scene.owner.spares_len(),
        0,
        "the version the raster side holds is not taken apart"
    );
    drop(raster);
    let shown = scene.owner.current().id();
    let completed = scene.owner.completed(Some(shown));
    scene.owner.restock(completed.reclaim());
    let stocked = scene.owner.spares_len();
    assert!(
        stocked > 0,
        "the released version's nodes and the content it replaced come back"
    );
    let third = scene.slide(0, 3.0);
    assert!(
        scene.owner.spares_len() < stocked,
        "the update and its apply take what was reclaimed"
    );
    drop(third);
}

/// An annotation that records when its value drops.
#[derive(Debug)]
struct Dropped(Arc<AtomicBool>);

impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

fn annotation(flag: &Arc<AtomicBool>) -> EffectLayer {
    EffectLayer::from(AnnotatedRegionLayer::new(
        Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
        Arc::new(Dropped(Arc::clone(flag))),
    ))
}

/// A refused composited-layer update, whether an index names no effect or
/// names one twice, runs none of the destructors of the layers it was handed
/// while the writer borrows the owner: the owner keeps them, as it does what a
/// painter discards, since an annotation's `Drop` may reach the owner again.
#[test]
fn a_refused_effect_update_drops_its_layers_outside_the_writer() {
    let mut scene = Scene::new();
    let content = Arc::clone(
        scene
            .owner
            .current()
            .node(scene.nodes[0])
            .expect("a live boundary")
            .content(),
    );
    let refusals = [
        ("an index that names no effect", scene.plain),
        ("an index named twice", scene.effect),
    ];
    for (case, second) in refusals {
        let (placed, refused) = (
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
        );
        {
            let mut writer = scene.owner.writer();
            let outcome = writer.with_effects(
                &content,
                [
                    (scene.effect, annotation(&placed)),
                    (second, annotation(&refused)),
                ],
            );
            assert_eq!(outcome.err(), Some(second), "{case}: the update is refused");
            assert!(
                !placed.load(Ordering::SeqCst) && !refused.load(Ordering::SeqCst),
                "{case}: no layer drops while the writer borrows the owner"
            );
        }
        let _opened = scene.owner.writer();
        assert!(
            placed.load(Ordering::SeqCst) && refused.load(Ordering::SeqCst),
            "{case}: the next patch drops the layers"
        );
    }
}

/// A value a caller lent a scene, which counts its drops.
#[derive(Debug)]
struct Counted(Arc<AtomicUsize>);

impl AsRef<[u8]> for Counted {
    fn as_ref(&self) -> &[u8] {
        b""
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// A recording of a paragraph whose last owner of its font bytes it is.
fn lent_paragraph(drops: &Arc<AtomicUsize>) -> DisplayList {
    let fonts = FontCollection::new();
    let mut text = TextPainter::new()
        .with_text(TextSpan::new("Ag"))
        .with_text_direction(TextDirection::Ltr);
    text.layout(&mut TextContext::new(&fonts), 0.0, 200.0)
        .expect("the text lays out");
    let bytes: FontBytes = Arc::new(Counted(Arc::clone(drops)));
    let shaped = record(|canvas| text.paint(canvas, Offset::ZERO));
    let paragraph = shaped
        .iter()
        .find_map(|command| match command.op {
            DrawOp::Paragraph { paragraph, .. } => {
                Some(Arc::new(paragraph_with_font_bytes(paragraph, &bytes)))
            }
            _ => None,
        })
        .expect("a laid-out painter records its paragraph");
    record(|canvas| canvas.draw_paragraph(&paragraph, Offset::ZERO, Color::BLACK))
}

/// What a painter gives up of a caller's, a content it hands over or a run it takes out again,
/// drops with what the next apply or completion releases, and where neither comes, when the next
/// patch opens: never while the writer borrows the owner, or a caller holds what lent it.
#[test]
fn what_a_painter_gives_up_drops_with_what_the_owner_releases() {
    type GiveUp = fn(&mut SceneWriter<'_>, &Arc<AtomicUsize>);
    type End = fn(&mut SceneOwner) -> Option<ReleasedContents>;
    let given_up: [(&str, GiveUp); 2] = [
        ("a content", |writer, drops| {
            let mut content = BoundaryContent::builder();
            content.push_effect(
                AnnotatedRegionLayer::new(
                    Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
                    Arc::new(Counted(Arc::clone(drops))),
                ),
                RenderId::new(1),
                0,
            );
            content.pop_effect();
            writer.discard(content.finish_shared());
        }),
        ("a run left out", |writer, drops| {
            let version = writer.next_content_version().expect("a version");
            let mut content = writer.content_builder();
            let mark = content.mark();
            let mut commands = lent_paragraph(drops);
            content.chunk(writer.chunk(RenderId::new(1), 0, version, &mut commands));
            writer.truncate(&mut content, mark);
        }),
    ];
    let ends: [(&str, End); 3] = [
        ("applied", |owner| {
            Some(owner.apply(SURFACE).expect("the patch is valid").released)
        }),
        ("completed", |owner| {
            let shown = owner.current().id();
            Some(owner.completed(Some(shown)))
        }),
        ("opened again", |owner| {
            let _opened = owner.writer();
            None
        }),
    ];
    for (what, give_up) in given_up {
        for (when, end) in ends {
            let drops = Arc::new(AtomicUsize::new(0));
            let dropped = || drops.load(Ordering::SeqCst);
            let mut owner = SceneOwner::new();
            give_up(&mut owner.writer(), &drops);
            assert_eq!(dropped(), 0, "{what}, before it is {when}");
            let released = end(&mut owner);
            let handed_back = released.is_some();
            assert_eq!(dropped(), usize::from(!handed_back), "{what}, {when}");
            drop(released);
            assert_eq!(dropped(), 1, "{what}, {when} and let go");
        }
    }
}

/// A content of one annotation, whose value `value` is.
fn annotated<T: std::any::Any + Send + Sync + std::fmt::Debug>(value: T) -> Arc<BoundaryContent> {
    let mut content = BoundaryContent::builder();
    content.push_effect(
        AnnotatedRegionLayer::new(Rect::from_xywh(0.0, 0.0, 10.0, 10.0), Arc::new(value)),
        RenderId::new(1),
        0,
    );
    content.pop_effect();
    content.finish_shared()
}

/// A content that only the patch held, one it retired or published again after, or one of a
/// patch that is refused, drops with what the owner releases next: `apply` runs no destructor of
/// a caller's, whose code may reach the owner a caller lent.
#[test]
fn a_content_only_the_patch_held_drops_after_the_apply() {
    type Give = fn(&mut SceneWriter<'_>, Arc<BoundaryContent>);
    let rows: [(&str, bool, Give); 3] = [
        ("published and retired", true, |writer, content| {
            let node = writer.mint_node();
            writer.push(SceneOp::Publish { node, content });
            writer.push(SceneOp::Retire { node });
        }),
        ("published over", true, |writer, content| {
            let node = writer.current().root();
            writer.push(SceneOp::Publish { node, content });
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(BoundaryContent::default()),
            });
        }),
        ("refused", false, |writer, content| {
            let node = writer.current().root();
            writer.push(SceneOp::Publish { node, content });
            writer.push(SceneOp::Retire { node });
        }),
    ];
    for (case, applies, give) in rows {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut owner = SceneOwner::new();
        give(&mut owner.writer(), annotated(Counted(Arc::clone(&drops))));
        let applied_patch = owner.apply(SURFACE);
        assert_eq!(applied_patch.is_ok(), applies, "{case}: {applied_patch:?}");
        assert_eq!(drops.load(Ordering::SeqCst), 0, "{case}: inside the apply");
        let released = match applied_patch {
            Ok(applied_patch) => applied_patch.released,
            Err(_) => owner.completed(Some(owner.current().id())),
        };
        assert_eq!(
            drops.load(Ordering::SeqCst),
            0,
            "{case}: before the release"
        );
        owner.restock(released.reclaim());
        assert_eq!(drops.load(Ordering::SeqCst), 1, "{case}: released");
    }
}

/// A value whose destructor counts itself and panics with its name.
#[derive(Debug)]
struct Fails(&'static str, Arc<AtomicUsize>);

impl Drop for Fails {
    fn drop(&mut self) {
        self.1.fetch_add(1, Ordering::SeqCst);
        panic!("{}", self.0);
    }
}

/// Contents whose destructors panic are each let go of, the first panic going on once all are:
/// the second does not meet the unwinding of the first, which aborts the process. The owner
/// takes the next patch.
#[test]
fn contents_that_panic_as_they_drop_are_each_let_go_of() {
    type Give = fn(&mut SceneOwner, [Arc<BoundaryContent>; 3]);
    type LetGo = fn(&mut SceneOwner);
    let discard: Give = |owner, contents| {
        let mut writer = owner.writer();
        for content in contents {
            writer.discard(content);
        }
    };
    // Three boundaries the root slots, in one leaf of the version's table.
    let publish: Give = |owner, contents| {
        let mut writer = owner.writer();
        let root = writer.current().root();
        let mut slots = BoundaryContent::builder();
        for content in contents {
            let node = writer.mint_node();
            slots.slot(node);
            writer.push(SceneOp::Publish { node, content });
        }
        writer.push(SceneOp::Publish {
            node: root,
            content: slots.finish_shared(),
        });
        let applied_patch = owner.apply(SURFACE).expect("the boundaries apply");
        owner.restock(applied_patch.released.reclaim());
    };
    let rows: [(&str, Give, LetGo); 3] = [
        ("released", discard, |owner| {
            let shown = owner.current().id();
            let released = owner.completed(Some(shown));
            let _ = released.reclaim();
        }),
        ("the next patch opens", discard, |owner| {
            let _ = owner.writer();
        }),
        ("a version held them last", publish, |owner| {
            let _ = owner.renew(ResyncReason::RasterReset).reclaim();
        }),
    ];
    for (case, give, let_go) in rows {
        let drops = Arc::new(AtomicUsize::new(0));
        let mut owner = SceneOwner::new();
        give(
            &mut owner,
            ["first", "second", "third"].map(|name| annotated(Fails(name, Arc::clone(&drops)))),
        );
        assert_eq!(drops.load(Ordering::SeqCst), 0, "{case}");
        let failed = flui_foundation::panic::catch(|| let_go(&mut owner))
            .expect_err("a destructor panicked");
        assert_eq!(failed.text(), Some("first"), "{case}");
        assert_eq!(drops.load(Ordering::SeqCst), 3, "{case}");

        let _ = repaint_root(&mut owner, 10.0);
        assert_eq!(drops.load(Ordering::SeqCst), 3, "{case}");
    }
}

/// Repaints the root with one run `width` wide through
/// [`SceneWriter::chunk`], in a content built through
/// [`SceneWriter::content_builder`], applies it, and restocks what the apply
/// released. Returns the chunk, the buffer `chunk` left behind, and the
/// content published.
fn repaint_root(
    owner: &mut SceneOwner,
    width: f64,
) -> (Arc<Chunk>, DisplayList, Arc<BoundaryContent>) {
    repaint_root_with(owner, 0, &[width])
}

/// [`repaint_root`] with a run that is the `ordinal`th of its owner and draws
/// one rect per width, each at the origin.
fn repaint_root_with(
    owner: &mut SceneOwner,
    ordinal: u32,
    widths: &[f64],
) -> (Arc<Chunk>, DisplayList, Arc<BoundaryContent>) {
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let mut canvas = Canvas::new();
    for &width in widths {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, width, 10.0),
            &Paint::fill(Color::RED),
        );
    }
    let mut commands = canvas.take_recording();
    let chunk = writer.chunk(RenderId::new(1), ordinal, version, &mut commands);
    let mut content = writer.content_builder();
    content.chunk(Arc::clone(&chunk));
    let content = content.finish_shared();
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::clone(&content),
    });
    let applied_patch = owner.apply(SURFACE).expect("a repaint applies");
    owner.restock(applied_patch.released.reclaim());
    (chunk, commands, content)
}

/// Shows the current version and restocks what its completion released.
fn show(owner: &mut SceneOwner) {
    let shown = owner.current().id();
    let completed = owner.completed(Some(shown));
    owner.restock(completed.reclaim());
}

/// Once a completion hands back the content a repaint replaced, the next
/// repaint's run is written into its chunk, into the buffer its commands stood in, and the canvas
/// keeps its own; a chunk someone still holds is never taken.
#[test]
fn a_repaint_records_into_the_chunks_the_owner_reclaimed() {
    for held in [false, true] {
        let mut owner = SceneOwner::new();
        // Two commands: one would sit in the list's inline room, with no buffer to write
        // into.
        let (first, _, _) = repaint_root_with(&mut owner, 0, &[10.0, 10.0]);
        let first_at = Arc::as_ptr(&first);
        let kept = held.then(|| Arc::clone(&first));
        drop(first);
        drop(repaint_root(&mut owner, 20.0));
        show(&mut owner);
        let (third, left, _) = repaint_root(&mut owner, 30.0);
        assert_eq!(
            third.bounds(),
            ContentExtent::Finite(Rect::from_xywh(0.0, 0.0, 30.0, 10.0)),
            "held {held}: the chunk holds the new run"
        );
        if let Some(kept) = kept {
            assert_ne!(Arc::as_ptr(&third), first_at, "a held chunk is not reused");
            assert_eq!(
                kept.bounds(),
                ContentExtent::Finite(Rect::from_xywh(0.0, 0.0, 10.0, 10.0)),
                "a held chunk keeps what it recorded"
            );
        } else {
            assert_eq!(
                Arc::as_ptr(&third),
                first_at,
                "the run is written into the reclaimed chunk"
            );
            assert!(
                left.is_empty() && third.commands().room() > DisplayList::new().room(),
                "the run stands in the reclaimed chunk's buffer"
            );
        }
    }
}

/// A canvas's recording of one rect per width, each at the origin.
fn rects(widths: &[f64]) -> DisplayList {
    let mut canvas = Canvas::new();
    for &width in widths {
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, width, 10.0),
            &Paint::fill(Color::RED),
        );
    }
    canvas.take_recording()
}

/// A run truncated out of the content a patch is building (the paint of a
/// subtree a clip hides all of) goes back to the owner at once: the next run
/// of the same patch is written into its chunk, and the list it was recorded in comes
/// back emptied. A chunk someone else holds, or one whose buffer holds room
/// for more than 256 commands, is not taken.
#[test]
fn a_run_left_out_of_a_content_is_written_as_the_next_run() {
    for (widths, held, taken) in [
        (2, false, true),
        (2, true, false),
        (256, false, true),
        (257, false, false),
    ] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let version = writer.next_content_version().expect("a version");
        let mut builder = writer.content_builder();
        let (mark, there) = (builder.mark(), builder.mark());
        let mut commands = rects(&vec![10.0; widths]);
        let hidden = writer.chunk(RenderId::new(1), 0, version, &mut commands);
        let (hidden_at, room) = (Arc::as_ptr(&hidden), hidden.commands().room());
        let kept = held.then(|| Arc::clone(&hidden));
        builder.chunk(hidden);
        writer.truncate(&mut builder, mark);
        assert_eq!(builder.mark(), there, "the run is truncated out");
        let mut left = rects(&[30.0]);
        let next = writer.chunk(RenderId::new(2), 3, version, &mut left);
        let case = format!("{widths} rects, held {held}");
        assert_eq!(
            (next.owner(), next.ordinal(), next.bounds()),
            (
                RenderId::new(2),
                3,
                ContentExtent::Finite(Rect::from_xywh(0.0, 0.0, 30.0, 10.0))
            ),
            "{case}: the chunk holds the next run"
        );
        if taken {
            assert_eq!(
                Arc::as_ptr(&next),
                hidden_at,
                "{case}: the left-out chunk is taken"
            );
            assert!(left.is_empty(), "{case}: the list handed back is empty");
        }
        assert_eq!(
            next.commands().room(),
            if taken {
                room
            } else {
                DisplayList::new().room()
            },
            "{case}: the run stands in the left-out chunk's buffer only when it was taken"
        );
        if let Some(kept) = kept {
            assert_eq!(
                kept.bounds(),
                ContentExtent::Finite(Rect::from_xywh(0.0, 0.0, 10.0, 10.0)),
                "{case}: a held chunk keeps what it recorded"
            );
        }
    }
}

/// Runs left out of a content are kept up to the owner's 4096 spare chunks,
/// as a released content's are.
#[test]
fn runs_left_out_of_a_content_are_kept_up_to_the_spare_chunks() {
    let mut owner = SceneOwner::new();
    let stocked = owner.spares_len();
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let mut builder = writer.content_builder();
    let mark = builder.mark();
    for run in 0..4097 {
        let mut commands = rects(&[10.0, 10.0]);
        builder.chunk(writer.chunk(RenderId::new(1), run, version, &mut commands));
    }
    writer.truncate(&mut builder, mark);
    drop(builder);
    assert_eq!(owner.spares_len() - stocked, 4096);
}

/// A reclaimed chunk is written again as the run the next repaint names, its
/// owner's ordinal included, and the owner keeps a chunk whose buffer holds
/// room for at most 256 commands: a run of 256 rects leaves a chunk that is
/// written again, one of 257 a chunk whose buffer goes.
#[test]
fn a_reclaimed_chunk_is_written_as_the_next_run_and_kept_up_to_its_room() {
    for (rects, kept) in [(256, true), (257, false)] {
        let mut owner = SceneOwner::new();
        let (first, _, _) = repaint_root_with(&mut owner, 0, &vec![10.0; rects]);
        let room = first.commands().room();
        assert_eq!(
            room > 256,
            !kept,
            "{rects} rects: the first run's buffer holds room for {room} commands"
        );
        drop(first);
        drop(repaint_root(&mut owner, 20.0));
        show(&mut owner);
        let (third, _, _) = repaint_root_with(&mut owner, 7, &[30.0]);
        assert_eq!(
            (third.owner(), third.ordinal()),
            (RenderId::new(1), 7),
            "{rects} rects: the chunk is the run the repaint names"
        );
        assert_eq!(
            third.bounds(),
            ContentExtent::Finite(Rect::from_xywh(0.0, 0.0, 30.0, 10.0)),
            "{rects} rects: the chunk holds the new run"
        );
        assert_eq!(
            third.commands().room(),
            if kept {
                room
            } else {
                DisplayList::new().room()
            },
            "{rects} rects: the run stands in the reclaimed chunk's buffer only when it was kept"
        );
    }
}

/// Once a completion hands back the content a repaint replaced, the next
/// repaint's builder starts over it, its `Arc` reused, and the content holds
/// only what was built into it; a content someone still holds is never taken
/// and keeps what it was built with. That the reuse saves the allocations is
/// held by `a_steady_frame_builds_its_contents_without_allocating`.
#[test]
fn a_repaint_builds_into_the_content_the_owner_reclaimed() {
    for held in [false, true] {
        let mut owner = SceneOwner::new();
        let (_, _, first) = repaint_root(&mut owner, 10.0);
        let first_at = Arc::as_ptr(&first);
        let kept = held.then(|| Arc::clone(&first));
        drop(first);
        drop(repaint_root(&mut owner, 20.0));
        show(&mut owner);
        let stocked = owner.spares_len();
        let (run, built) = {
            let mut writer = owner.writer();
            let version = writer.next_content_version().expect("a version");
            let run = chunk(2, version);
            let mut builder = writer.content_builder();
            builder.chunk(Arc::clone(&run));
            (run, builder.finish_shared())
        };
        let taken = stocked - owner.spares_len();
        assert!(
            matches!(
                built.entries().iter().collect::<Vec<_>>()[..],
                [flui_layer::Entry::Chunk { chunk, .. }] if Arc::ptr_eq(chunk, &run)
            ),
            "held {held}: the content holds the one run built into it"
        );
        if let Some(kept) = kept {
            assert_ne!(
                Arc::as_ptr(&built),
                first_at,
                "a held content is not reused"
            );
            let Some(flui_layer::Entry::Chunk { chunk: old, .. }) = kept.entries().first() else {
                panic!("a held content keeps its chunk");
            };
            assert_eq!(
                old.bounds(),
                ContentExtent::Finite(Rect::from_xywh(0.0, 0.0, 10.0, 10.0)),
                "a held content keeps what it was built with"
            );
        } else {
            assert_eq!(taken, 1, "the builder starts over the reclaimed content");
            assert_eq!(
                Arc::as_ptr(&built),
                first_at,
                "the content is built into the reclaimed one"
            );
        }
    }
}

/// The root repainted as one effect over `run` and a slot of each of the
/// scene's boundaries, built through the owner's builder, with boundary 0
/// moved by a composited-layer update in the same patch, built and published
/// before the repaint when `effects_first`: what the content building of that
/// frame asked of the heap.
fn repaint_root_and_slide(
    scene: &mut Scene,
    run: &Arc<Chunk>,
    dx: f64,
    effects_first: bool,
) -> HeapCounts {
    let layer = translate(dx);
    let mut moved_layer = Some(translate(-dx));
    let node = scene.nodes[0];
    let effect = scene.effect;
    let content = Arc::clone(
        scene
            .owner
            .current()
            .node(node)
            .expect("a live boundary")
            .content(),
    );
    let mut writer = scene.owner.writer();
    let root = writer.current().root();
    let mut slide = |writer: &mut SceneWriter<'_>| {
        let layer = moved_layer.take().expect("one update a frame");
        writer
            .with_effects(&content, [(effect, layer)])
            .expect("the boundary's effect")
    };
    let (heap, (root_content, moved)) = HeapCounts::during(|| {
        let early = effects_first.then(|| slide(&mut writer));
        let mut builder = writer.content_builder();
        builder.push_effect(layer, RenderId::new(100), 0);
        builder.chunk(Arc::clone(run));
        for &child in &scene.nodes {
            builder.slot(child);
        }
        builder.pop_effect();
        let root_content = builder.finish_shared();
        let moved = early.unwrap_or_else(|| slide(&mut writer));
        (root_content, moved)
    });
    let repaint = SceneOp::Publish {
        node: root,
        content: root_content,
    };
    let update = SceneOp::Publish {
        node,
        content: moved,
    };
    let ops = if effects_first {
        [update, repaint]
    } else {
        [repaint, update]
    };
    for op in ops {
        writer.push(op);
    }
    drop(content);
    let applied_patch = scene.owner.apply(SURFACE).expect("the frame applies");
    scene.owner.restock(applied_patch.released.reclaim());
    show(&mut scene.owner);
    heap
}

/// A frame that repaints one boundary and moves another's layer builds both
/// contents into ones the owner reclaimed: once it holds as many as a frame
/// releases, the frame's content building asks nothing of the heap, in either
/// order: the update takes an emptied content that holds no stream of its own
/// and the repaint's builder one that does.
#[test]
fn a_steady_frame_builds_its_contents_without_allocating() {
    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );
    for effects_first in [false, true] {
        let mut scene = Scene::new();
        let version = scene
            .owner
            .writer()
            .next_content_version()
            .expect("a version");
        let run = chunk(100, version);
        for frame in 0..4 {
            let _warm = repaint_root_and_slide(&mut scene, &run, f64::from(frame), effects_first);
        }
        let heap = repaint_root_and_slide(&mut scene, &run, 10.0, effects_first);
        assert_eq!(
            (heap.allocations, heap.reallocations),
            (0, 0),
            "update first {effects_first}: a steady frame's contents are built into \
             reclaimed ones: {heap:?}"
        );
    }
}

/// Adds `layers` as siblings over nothing, and names the entry of the first.
fn push_siblings(builder: &mut ContentBuilder, layers: Vec<EffectLayer>) -> EntryIndex {
    let mut first = None;
    for (ordinal, layer) in layers.into_iter().enumerate() {
        let ordinal = u32::try_from(ordinal).expect("a few effects");
        let entry = builder.push_effect(layer, RenderId::new(1), ordinal);
        first.get_or_insert(entry);
        builder.pop_effect();
    }
    first.expect("one effect at least")
}

fn leaders(count: usize) -> Vec<EffectLayer> {
    (0..count)
        .map(|_| EffectLayer::from(LeaderLayer::new(LayerLink::new(), Size::new(10.0, 10.0))))
        .collect()
}

/// A boundary repainted at each frame builds its content in the room of the one before it,
/// whether its layers stand in one vector or in blocks, and keeps no more room as it goes on.
#[test]
fn a_repaint_of_many_effects_builds_without_allocating() {
    let sizes = [1, 16, 17, 32, 33, 40, 100, 128].map(|effects| (effects, true));
    for (effects, listed) in sizes.into_iter().chain([(225, false), (256, false)]) {
        let mut owner = SceneOwner::new();
        let mut rooms = Vec::new();
        for frame in 0..12 {
            let layers = if listed {
                leaders(effects)
            } else {
                (0..effects).map(|_| translate(1.0)).collect()
            };
            let mut writer = owner.writer();
            let root = writer.current().root();
            let (heap, content) = HeapCounts::during(|| {
                let mut builder = writer.content_builder();
                push_siblings(&mut builder, layers);
                builder.finish_shared()
            });
            writer.push(SceneOp::Publish {
                node: root,
                content,
            });
            let applied_patch = owner.apply(SURFACE).expect("the frame applies");
            owner.restock(applied_patch.released.reclaim());
            show(&mut owner);
            if frame >= 4 {
                assert_eq!(
                    (heap.allocations, heap.reallocations),
                    (0, 0),
                    "{effects} effects, frame {frame}: {heap:?}"
                );
                rooms.push(owner.spare_layer_room());
            }
        }
        assert!(
            rooms.iter().all(|room| *room == rooms[0]),
            "{effects} effects: the room kept stands still: {rooms:?}"
        );
    }
}

/// An update of one effect shares the layers and the lists it does not change: with no
/// emptied content to write into, what it asks of the heap grows by a pointer and a bound for
/// each sixteen effects, not by their layers.
#[test]
fn an_update_shares_the_layers_it_does_not_write() {
    let asked = |effects: usize| {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let mut builder = writer.content_builder();
        let mut layers = leaders(effects);
        layers[0] = translate(0.0);
        let first = push_siblings(&mut builder, layers);
        let content = builder.finish_shared();
        let moved = translate(5.0);
        let (heap, updated) =
            HeapCounts::during(|| writer.with_effects(&content, [(first, moved)]));
        assert_eq!(
            updated.expect("an effect of it").effect_layers().len(),
            effects,
            "the update holds every effect"
        );
        heap.allocated_bytes
    };
    let (few, many) = (asked(64), asked(1088));
    let more = (many - few) / 1024;
    assert!(
        more <= 16,
        "{more} bytes more for each effect more: {few}, {many}"
    );
}

/// An emptied content that held effects, chunks and slots holds none of them
/// once a content of one run is built into it.
#[test]
fn a_content_built_into_a_spare_holds_only_what_was_built() {
    let mut scene = Scene::new();
    let version = scene
        .owner
        .writer()
        .next_content_version()
        .expect("a version");
    let run = chunk(100, version);
    for frame in 0..3 {
        let _warm = repaint_root_and_slide(&mut scene, &run, f64::from(frame), false);
    }
    let stocked = scene.owner.spares_len();
    let other = chunk(101, version);
    let layer = translate(7.0);
    let expected = format!("{:?}", Some(layer.as_layer()));
    let (effect, built) = {
        let mut writer = scene.owner.writer();
        let mut builder = writer.content_builder();
        let effect = builder.push_effect(layer, RenderId::new(101), 0);
        builder.chunk(Arc::clone(&other));
        builder.pop_effect();
        (effect, builder.finish_shared())
    };
    assert!(
        scene.owner.spares_len() < stocked,
        "the builder starts over a reclaimed content"
    );
    assert!(
        matches!(
            built.entries().iter().collect::<Vec<_>>()[..],
            [
                flui_layer::Entry::Effect { .. },
                flui_layer::Entry::Chunk { chunk, .. },
            ] if Arc::ptr_eq(chunk, &other)
        ),
        "the content holds the effect and the run built into it: {:?}",
        built.entries()
    );
    assert_eq!(
        format!("{:?}", built.effect_layer(effect)),
        expected,
        "the effect holds the layer built into it"
    );
    assert_eq!(built.effect_layers().len(), 1, "one effect, one layer");
    assert_eq!(built.slots().count(), 0, "no slot is left");
}

/// An emptied content keeps its layer room only up to a bound: the content a
/// composited-layer update replaced comes back holding its room when it held
/// a few layers, and without it when it held hundreds, so the owner never
/// pins a heavy boundary's layers.
#[test]
fn a_heavy_content_lets_its_layer_room_go() {
    for (effects, kept) in [(1_usize, true), (300, false)] {
        let mut owner = SceneOwner::new();
        let node = {
            let mut writer = owner.writer();
            let root = writer.current().root();
            let version = writer.next_content_version().expect("a version");
            let node = writer.mint_node();
            let mut content = BoundaryContent::builder();
            for ordinal in 0..effects {
                content.push_effect(
                    translate(0.0),
                    RenderId::new(1),
                    u32::try_from(ordinal).expect("a few effects"),
                );
                content.pop_effect();
            }
            content.chunk(chunk(1, version));
            writer.push(SceneOp::Publish {
                node,
                content: Arc::new(content.finish()),
            });
            let mut holder = BoundaryContent::builder();
            holder.slot(node);
            writer.push(SceneOp::Publish {
                node: root,
                content: Arc::new(holder.finish()),
            });
            node
        };
        drop(owner.apply(SURFACE).expect("the first frame applies"));
        let content = Arc::clone(
            owner
                .current()
                .node(node)
                .expect("a live boundary")
                .content(),
        );
        let first = content
            .effect_layers()
            .next()
            .map(|(entry, _)| entry)
            .expect("an effect");
        {
            let mut writer = owner.writer();
            let moved = writer
                .with_effects(&content, [(first, translate(1.0))])
                .expect("the boundary's effect");
            writer.push(SceneOp::Publish {
                node,
                content: moved,
            });
        }
        drop(content);
        let applied_patch = owner.apply(SURFACE).expect("the update applies");
        owner.restock(applied_patch.released.reclaim());
        show(&mut owner);
        let room = owner.spare_layer_room();
        if kept {
            assert!(
                room >= effects,
                "{effects} layers: the replaced content keeps its room, {room}"
            );
        } else {
            assert!(
                room < effects,
                "{effects} layers: the replaced content lets its room go, {room}"
            );
        }
    }
}

/// Runs the boundary paints before its region in
/// [`a_version_finds_a_region_past_many_runs_without_allocating`]: a lookup
/// that kept a point for each entry, runs included, would outgrow the 32 it
/// holds inline and allocate.
const RUNS_BEFORE_REGION: usize = 2_000;

/// Reading a region off a version reads the region and the effects over it and
/// none of the content's chunks, so a boundary that painted thousands of runs answers
/// without asking anything of the heap: the runtime reads the system chrome's
/// style this way on every frame it presents.
#[test]
fn a_version_finds_a_region_past_many_runs_without_allocating() {
    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    for run in 0..RUNS_BEFORE_REGION {
        content.chunk(chunk(run + 1, version));
    }
    content.push_effect(
        EffectLayer::from(AnnotatedRegionLayer::new(
            Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            Arc::new(7_u32),
        )),
        RenderId::new(RUNS_BEFORE_REGION + 1),
        0,
    );
    content.chunk(chunk(RUNS_BEFORE_REGION + 1, version));
    content.pop_effect();
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(content.finish()),
    });
    drop(owner.apply(SURFACE).expect("the frame applies"));
    let shown = owner.current();

    let (heap, found) = HeapCounts::during(|| {
        (
            shown.find_annotation::<u32>(Point::new(5.0, 5.0)),
            shown.find_annotation::<u32>(Point::new(50.0, 5.0)),
        )
    });
    assert_eq!(
        (found.0.as_deref(), found.1.as_deref()),
        (Some(&7), None),
        "the region answers inside its bounds and nowhere else"
    );
    assert_eq!(heap.allocations, 0, "{heap:?}");
}

/// Effects over what each boundary of
/// [`a_kept_scratch_finds_a_region_under_many_effects_without_allocating`]
/// holds: more than the probe's inline room.
const EFFECTS_OVER_REGION: usize = 100;

/// Boundaries over the one that holds the region there, for the same reason.
const BOUNDARIES_OVER_REGION: usize = 40;

/// A probe made every frame keeps its scratch, so once it has read the way to a
/// region it reads it again without asking anything of the heap, however many
/// effects and boundaries stand over the region. It answers as a one-off probe does.
#[test]
fn a_kept_scratch_finds_a_region_under_many_effects_without_allocating() {
    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let child = writer.mint_node();
    let mut inner = BoundaryContent::builder();
    for at in 0..EFFECTS_OVER_REGION {
        inner.push_effect(translate(0.0), RenderId::new(at + 1), 0);
    }
    inner.push_effect(
        EffectLayer::from(AnnotatedRegionLayer::new(
            Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            Arc::new(7_u32),
        )),
        RenderId::new(EFFECTS_OVER_REGION + 1),
        0,
    );
    inner.chunk(chunk(EFFECTS_OVER_REGION + 1, version));
    inner.pop_effect();
    writer.push(SceneOp::Publish {
        node: child,
        content: Arc::new(inner.finish()),
    });
    let mut child = child;
    for _ in 0..BOUNDARIES_OVER_REGION {
        let around = writer.mint_node();
        let mut content = BoundaryContent::builder();
        content.slot(child);
        writer.push(SceneOp::Publish {
            node: around,
            content: Arc::new(content.finish()),
        });
        child = around;
    }
    let mut outer = BoundaryContent::builder();
    for at in 0..EFFECTS_OVER_REGION {
        outer.push_effect(translate(0.0), RenderId::new(at + 1), 0);
    }
    outer.push_effect(translate(0.0), RenderId::new(EFFECTS_OVER_REGION + 1), 0);
    outer.slot(child);
    outer.pop_effect();
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(outer.finish()),
    });
    drop(owner.apply(SURFACE).expect("the frame applies"));
    let shown = owner.current();

    let inside = Point::new(5.0, 5.0);
    let outside = Point::new(50.0, 5.0);
    let mut scratch = AnnotationScratch::default();
    let probe = |scratch: &mut AnnotationScratch| {
        (
            shown.find_annotation_with::<u32>(inside, scratch),
            shown.find_annotation_with::<u32>(outside, scratch),
        )
    };
    drop(shown.find_annotation_with::<u32>(inside, &mut scratch));
    let (heap, found) = HeapCounts::during(|| probe(&mut scratch));
    assert_eq!(
        (found.0.as_deref(), found.1.as_deref()),
        (Some(&7), None),
        "the region answers inside its bounds and nowhere else"
    );
    assert_eq!(
        (
            shown.find_annotation::<u32>(inside).as_deref(),
            shown.find_annotation::<u32>(outside).as_deref()
        ),
        (Some(&7), None),
        "a one-off probe answers the same"
    );
    assert_eq!(heap.allocations, 0, "{heap:?}");
}

/// Effects each boundary of
/// [`a_probe_reads_only_the_way_to_a_region`] holds beside the one on the way: more than the
/// probe's inline room, so a probe that kept a point for each would allocate.
const EFFECTS_PER_BOUNDARY: usize = 100;

/// A probe reads the regions and the chain over each, not the effects beside
/// them nor the boundaries that hold none: a root of a hundred effects over
/// four boundaries of a hundred answers a one-off probe without asking
/// anything of the heap.
#[test]
fn a_probe_reads_only_the_way_to_a_region() {
    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let children: Vec<SceneNodeId> = (0..4).map(|_| writer.mint_node()).collect();
    for (index, &child) in children.iter().enumerate() {
        let mut content = BoundaryContent::builder();
        for at in 0..EFFECTS_PER_BOUNDARY {
            content.push_effect(translate(0.0), RenderId::new(at + 1), 0);
            content.pop_effect();
        }
        // Only the first child holds the region.
        if index == 0 {
            content.push_effect(
                EffectLayer::from(AnnotatedRegionLayer::new(
                    Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
                    Arc::new(7_u32),
                )),
                RenderId::new(EFFECTS_PER_BOUNDARY + 1),
                0,
            );
            content.chunk(chunk(EFFECTS_PER_BOUNDARY + 1, version));
            content.pop_effect();
        }
        writer.push(SceneOp::Publish {
            node: child,
            content: Arc::new(content.finish()),
        });
    }
    let mut outer = BoundaryContent::builder();
    for at in 0..EFFECTS_PER_BOUNDARY {
        outer.push_effect(translate(0.0), RenderId::new(at + 1), 0);
        outer.pop_effect();
    }
    for &child in &children {
        outer.slot(child);
    }
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(outer.finish()),
    });
    drop(owner.apply(SURFACE).expect("the frame applies"));
    let shown = owner.current();

    let (heap, found) = HeapCounts::during(|| shown.find_annotation::<u32>(Point::new(5.0, 5.0)));
    assert_eq!(
        found.as_deref(),
        Some(&7),
        "the first child's region answers"
    );
    assert_eq!(heap.allocations, 0, "{heap:?}");
}

/// Steady 2D `TransformLayer` updates (`at_rest`, `moving`, `try_inverse`),
/// untracked `OpacityLayer` construction, and `EffectLayer::clone` across inline and
/// `Arc`-shared variants allocate nothing on the heap.
#[test]
fn steady_2d_transform_and_effect_clones_allocate_nothing() {
    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );
    let shared_region = EffectLayer::from(AnnotatedRegionLayer::new(
        Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
        Arc::new(42_u32),
    ));
    let (heap, (inv, alpha, cloned_region)) = HeapCounts::during(|| {
        let slide = TransformLayer::moving(Matrix4::translation(18.5, -4.0, 0.0));
        let spin = TransformLayer::at_rest(Matrix4::rotation_z(0.5));
        let inv = spin.try_inverse().expect("rotation is invertible");
        let slide_effect = EffectLayer::from(slide);
        let cloned_slide = slide_effect.clone();
        std::hint::black_box((&slide_effect, &cloned_slide));
        let fade = EffectLayer::from(flui_layer::OpacityLayer::new(0.65));
        let cloned_fade = fade.clone();
        std::hint::black_box(&fade);
        let alpha = match cloned_fade.as_layer() {
            flui_layer::Layer::Opacity(layer) => layer.alpha(),
            _ => unreachable!(),
        };
        let cloned_region = shared_region.clone();
        (inv, alpha, cloned_region)
    });
    assert!((alpha - 0.65).abs() < 1e-12);
    assert_eq!(cloned_region.as_layer().kind_name(), "AnnotatedRegion");
    assert_eq!(
        (inv.transform() * Matrix4::rotation_z(0.5))
            .transform_point(4.0, 0.0)
            .0
            .round(),
        4.0
    );
    assert_eq!(
        (heap.allocations, heap.reallocations),
        (0, 0),
        "2D TransformLayer construction, try_inverse, OpacityLayer::new, and EffectLayer::clone must allocate nothing: {heap:?}"
    );
}

/// A boundary that records one paint run, as most do, builds its content
/// with one allocation, the stream's `Arc`, because its one entry sits inline;
/// past that entry the entries take room for four, as a `Vec`'s first push
/// does, and grow from there as a `Vec`'s do: four runs ask the heap once more
/// and grow no further, and a fifth run grows them once, which the heap counts
/// as one allocation and one reallocation.
#[test]
fn a_content_keeps_its_first_entry_inline_and_then_grows_as_a_vec_does() {
    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );
    let mut owner = SceneOwner::new();
    let version = owner.writer().next_content_version().expect("a version");
    for (runs, counts) in [(1_usize, (1_u64, 0_u64)), (4, (2, 0)), (5, (3, 1))] {
        let chunks: Vec<_> = (0..runs).map(|owner| chunk(owner + 1, version)).collect();
        let (heap, content) = HeapCounts::during(|| {
            let mut builder = BoundaryContent::builder();
            for run in chunks {
                builder.chunk(run);
            }
            builder.finish()
        });
        assert_eq!(content.entries().len(), runs);
        assert_eq!(
            (heap.allocations, heap.reallocations),
            counts,
            "{runs} runs: the stream's Arc, then the entries as a Vec's: {heap:?}"
        );
    }
}

/// Publishes a root content of `runs` runs, each one rect, built through the
/// owner's builder, and applies it.
fn publish_root_runs(owner: &mut SceneOwner, runs: usize) {
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let mut content = writer.content_builder();
    for owner_id in 0..runs {
        content.chunk(chunk(owner_id + 1, version));
    }
    let content = content.finish_shared();
    writer.push(SceneOp::Publish {
        node: root,
        content,
    });
    drop(owner.apply(SURFACE).expect("the content applies"));
}

/// An emptied content keeps its stream only while the stream's room is at
/// most 1 024 elements, and the entry of a content of one run sits inline, so
/// keeping that content pins no entry room: a root content of one run comes
/// back holding none and one of three the four entries a first growth takes.
/// Of 512 runs it comes back holding 547, room for 512 entries and the 35
/// blocks over them, and of 513 without its stream, whose 1 024 entries and their
/// blocks pass the bound. The first spare is the owner's first root, which
/// held no entry.
#[test]
fn an_emptied_content_keeps_its_stream_room_up_to_a_bound() {
    for (runs, rooms) in [
        (1_usize, vec![0_usize, 0]),
        (3, vec![0, 4]),
        (512, vec![0, 547]),
        (513, vec![0]),
    ] {
        let mut owner = SceneOwner::new();
        publish_root_runs(&mut owner, runs);
        drop(repaint_root(&mut owner, 20.0));
        show(&mut owner);
        assert_eq!(
            owner.spare_stream_rooms(),
            rooms,
            "{runs} runs: the stream room the replaced content keeps"
        );
    }
}

/// Runs a boundary paints beside the effect that moves in
/// [`a_moved_effect_beside_thousands_of_runs_allocates_nothing`]: their blocks
/// outnumber the layer elements an emptied content keeps room for.
const RUNS_BESIDE_EFFECT: usize = 5_000;

/// A boundary of thousands of runs republished with its one effect moved, as
/// an animation does each frame, asks nothing of the heap once warm: the
/// content its frame before last let go keeps the room of the blocks over the
/// runs, and the small boundaries that move with it leave that content to it
/// (ADR-0304 §7).
#[test]
fn a_moved_effect_beside_thousands_of_runs_allocates_nothing() {
    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );
    let mut scene = Scene::new();
    let mut writer = scene.owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let run = chunk(100, version);
    let mut content = BoundaryContent::builder();
    let effect = content.push_effect(translate(0.0), RenderId::new(100), 0);
    content.chunk(Arc::clone(&run));
    content.pop_effect();
    for _ in 0..RUNS_BESIDE_EFFECT {
        content.chunk(Arc::clone(&run));
    }
    for &child in &scene.nodes {
        content.slot(child);
    }
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(content.finish()),
    });
    drop(scene.owner.apply(SURFACE).expect("the runs apply"));

    for frame in 0..24_u32 {
        let dx = f64::from(frame + 1);
        // A small boundary first, whose replaced content the owner holds
        // newest.
        let small = scene.slide(frame as usize % NODES, dx);
        scene.owner.restock(small.released.reclaim());
        let content = Arc::clone(
            scene
                .owner
                .current()
                .node(root)
                .expect("the root")
                .content(),
        );
        let layer = translate(dx);
        let mut writer = scene.owner.writer();
        let (heap, moved) = HeapCounts::during(|| writer.with_effects(&content, [(effect, layer)]));
        writer.push(SceneOp::Publish {
            node: root,
            content: moved.expect("the root's effect"),
        });
        drop(content);
        let applied_patch = scene.owner.apply(SURFACE).expect("the update applies");
        scene.owner.restock(applied_patch.released.reclaim());
        let shown = scene.owner.current().id();
        let completed = scene.owner.completed(Some(shown));
        scene.owner.restock(completed.reclaim());
        if frame >= 4 {
            assert_eq!(heap.allocations, 0, "frame {frame}: {heap:?}");
        }
    }
}

/// Truncating an `AnnotatedRegionLayer` out of a builder via `SceneWriter::truncate`
/// must defer dropping its caller-provided `AnnotationValue` until the owner
/// releases discarded contents outside the writer borrow.
#[test]
fn truncating_an_annotated_region_defers_dropping_its_value() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Debug)]
    struct CountDrop(Arc<AtomicUsize>);
    impl Drop for CountDrop {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    let drops = Arc::new(AtomicUsize::new(0));
    let mut owner = SceneOwner::new();
    {
        let mut writer = owner.writer();
        let mut builder = writer.content_builder();
        let mark = builder.mark();
        let region = flui_layer::AnnotatedRegionLayer::new(
            Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            Arc::new(CountDrop(Arc::clone(&drops))),
        );
        builder.push_effect(region, RenderId::new(1), 0);
        builder.pop_effect();

        writer.truncate(&mut builder, mark);
        assert_eq!(
            drops.load(Ordering::SeqCst),
            0,
            "user Drop must not run synchronously inside SceneWriter::truncate"
        );
    }
    let applied_patch = owner.apply(SURFACE).expect("empty patch applies");
    assert_eq!(
        drops.load(Ordering::SeqCst),
        0,
        "discarded annotated region is still held by ReleasedContents"
    );
    drop(applied_patch);
    assert_eq!(
        drops.load(Ordering::SeqCst),
        1,
        "user Drop runs once ReleasedContents is dropped outside the owner borrow"
    );
}
