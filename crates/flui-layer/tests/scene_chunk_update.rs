//! A repaint that changed a few render objects and moved nothing replaces their chunks and shares
//! the rest of the content: it reads, damages and bounds as one built afresh with the same chunks
//! (ADR-0304 §2, §4).
//!
//! `scene_damage`'s random scenes publish such contents too, so the full diff judges their damage
//! and `scene_bounds` their bounds.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Rect};
use flui_foundation::testing::heap::HeapCounts;
use flui_layer::{
    AnnotatedRegionLayer, BoundaryContent, Chunk, ContentExtent, ContentVersion, DamageRect,
    DamageRegion, EffectLayer, Entry, EntryIndex, OpacityLayer, SceneNodeId, SceneOp, SceneOwner,
    SurfaceKey, TransformLayer,
};

use crate::scene_cull::rebuilt;
use crate::scene_damage::{chunk, covering};

const SURFACE: SurfaceKey = SurfaceKey::new((800, 600), flui_foundation::SurfaceGeneration::ZERO);

/// The rows a window of 600 px shows.
const SHOWN: u32 = 60;

/// Where row `row` of a list draws: 10 px each, one under the other.
fn row_at(row: u32) -> Rect<f64> {
    let top = f64::from(row) * 10.0;
    Rect::from_ltrb(0.0, top, 20.0, top + 10.0)
}

/// A list of rows in one boundary, each tenth of them under an effect of its own.
struct List {
    owner: SceneOwner,
    root: SceneNodeId,
    content: Arc<BoundaryContent>,
    /// The entry of each row's chunk.
    rows: Vec<EntryIndex>,
    effects: Vec<EntryIndex>,
}

impl List {
    fn of(rows: u32) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let mut builder = BoundaryContent::builder();
        let (mut chunks, mut effects) = (Vec::new(), Vec::new());
        for row in 0..rows {
            let is_faded = row % 10 == 9;
            if is_faded {
                effects.push(builder.push_effect(faded(0.5), RenderId::new(5000), row));
            }
            chunks.push(EntryIndex::try_from(builder.entries().len()).expect("a small list"));
            builder.chunk(chunk(row + 1, version, row_at(row)));
            if is_faded {
                builder.pop_effect();
            }
        }
        let content = builder.finish_shared();
        let mut list = Self {
            owner,
            root,
            content: Arc::clone(&content),
            rows: chunks,
            effects,
        };
        let _ = list.publish(content);
        list
    }

    /// A chunk of `row` drawn again at `at`.
    fn drawn(&mut self, row: u32, at: Rect<f64>) -> (EntryIndex, Arc<Chunk>) {
        let version = self.version();
        (self.rows[row as usize], chunk(row + 1, version, at))
    }

    fn version(&mut self) -> ContentVersion {
        let mut writer = self.owner.writer();
        writer.next_content_version().expect("a version")
    }

    /// The list with `chunks` in place of the ones it held.
    fn with_chunks(&mut self, chunks: Vec<(EntryIndex, Arc<Chunk>)>) -> Arc<BoundaryContent> {
        let mut writer = self.owner.writer();
        (writer.with_chunks(&self.content, chunks)).expect("the rows are chunks")
    }

    /// Publishes `content` and returns what it damaged.
    fn publish(&mut self, content: Arc<BoundaryContent>) -> DamageRegion {
        self.owner.writer().push(SceneOp::Publish {
            node: self.root,
            content: Arc::clone(&content),
        });
        self.content = content;
        let applied = self.owner.apply(SURFACE).expect("the list applies");
        self.owner.restock(applied.released.reclaim());
        let damage = self.owner.patch_damage();
        let shown = self.owner.completed(Some(self.owner.current().id()));
        self.owner.restock(shown.reclaim());
        damage
    }
}

fn faded(alpha: f64) -> EffectLayer {
    EffectLayer::from(OpacityLayer::new(alpha))
}

fn damaged(rows: &[u32]) -> Vec<DamageRect> {
    (rows.iter().filter(|&&row| row < SHOWN))
        .map(|&row| {
            let at = row_at(row);
            covering(at.min.x, at.min.y, at.max.x, at.max.y)
        })
        .collect()
}

fn rects(damage: DamageRegion) -> Vec<DamageRect> {
    match damage {
        DamageRegion::Region(region) => {
            let mut rects = region.rects().to_vec();
            rects.sort_unstable_by_key(|rect| rect.top());
            rects
        }
        DamageRegion::Unchanged => Vec::new(),
        other @ DamageRegion::Full(_) => panic!("expected a region, got {other:?}"),
    }
}

/// What a content holds, entry by entry, and what its effects are.
fn held(content: &BoundaryContent) -> String {
    let layers: Vec<_> = content.effect_layers().collect();
    let entries: Vec<_> = content.entries().iter().collect();
    format!("{entries:?} {layers:?}")
}

/// However many rows are drawn again, one after another and some twice, the content reads as one
/// built anew with the same chunks, by position and in order, and damages those rows alone.
#[test]
fn a_content_with_chunks_drawn_again_reads_as_one_built_anew() {
    for rows in [1, 12, 50, 400] {
        let mut list = List::of(rows);
        for step in 0..60 {
            let row = (step * 7) % rows;
            let drawn = list.drawn(row, row_at(row));
            let fresh = Arc::clone(&drawn.1);
            let updated = list.with_chunks(vec![drawn]);
            let at = list.rows[row as usize];
            assert!(
                matches!(&updated.entries()[at.get()], Entry::Chunk { chunk, .. } if Arc::ptr_eq(chunk, &fresh)),
                "{rows} rows, step {step}: row {row} is not the one drawn again"
            );
            assert_eq!(held(&updated), held(&rebuilt(&updated)));
            assert!(
                (0..updated.entries().len()).all(|at| {
                    format!("{:?}", updated.entries().get(at))
                        == format!("{:?}", updated.entries().iter().nth(at))
                }),
                "a read by position and a walk agree"
            );
            assert_eq!(
                rects(list.publish(updated)),
                damaged(&[row]),
                "{rows} rows, step {step}"
            );
        }
    }
}

/// A chunk that reaches elsewhere than the one before it is damaged where both reach, and the
/// boundary's bounds follow it.
#[test]
fn a_chunk_that_reaches_elsewhere_moves_the_bounds_of_the_content() {
    let mut list = List::of(12);
    let far = Rect::from_ltrb(300.0, 300.0, 310.0, 310.0);
    let drawn = list.drawn(3, far);
    let updated = list.with_chunks(vec![drawn]);
    let mut expected = damaged(&[3]);
    expected.push(covering(300.0, 300.0, 310.0, 310.0));
    assert_eq!(rects(list.publish(updated)), expected);
    let root = list.owner.current().node(list.root).expect("it stands");
    assert_eq!(
        root.subtree_bounds().bounds,
        ContentExtent::Finite(Rect::from_ltrb(0.0, 0.0, 310.0, 310.0))
    );
}

/// An effect replaced after a chunk was drawn again keeps that chunk, and a patch that makes up
/// for both damages what the effect moved and the chunk outside it.
#[test]
fn an_effect_replaced_after_a_chunk_keeps_the_chunk() {
    let mut list = List::of(30);
    let before = Arc::clone(&list.content);
    let drawn = vec![list.drawn(4, row_at(4)), list.drawn(9, row_at(9))];
    let fresh: Vec<_> = drawn.iter().map(|(_, chunk)| Arc::clone(chunk)).collect();
    let updated = list.with_chunks(drawn);
    let faint = list.effects[0];
    let updated = (list.owner.writer())
        .with_effects(&updated, [(faint, faded(0.25))])
        .expect("an effect of the list");
    for (row, fresh) in [4, 9].into_iter().zip(&fresh) {
        let at = list.rows[row as usize].get();
        assert!(
            matches!(&updated.entries()[at], Entry::Chunk { chunk, .. } if Arc::ptr_eq(chunk, fresh))
        );
    }
    assert_eq!(held(&updated), held(&rebuilt(&updated)));
    assert_eq!(rects(list.publish(updated)), damaged(&[4, 9]));
    // And back, where the one before holds no chunk drawn again.
    assert_eq!(rects(list.publish(before)), damaged(&[4, 9]));
}

/// An entry that is no chunk is refused by name, and the content handed in stands as it was.
#[test]
fn an_update_of_a_chunk_refuses_an_effect_and_an_entry_past_the_end() {
    let mut list = List::of(12);
    let before = held(&list.content);
    let (_, fresh) = list.drawn(9, row_at(9));
    let past = EntryIndex::try_from(list.content.entries().len()).expect("a small list");
    for refused in [list.effects[0], past] {
        let good = list.drawn(1, row_at(1));
        let content = Arc::clone(&list.content);
        let answer = (list.owner.writer())
            .with_chunks(&content, [good, (refused, Arc::clone(&fresh))])
            .map(|content| held(&content));
        assert_eq!(answer, Err(refused));
        assert_eq!(held(&list.content), before);
    }
}

/// A frame that draws one row of a long list again asks the heap for nothing once the owner has
/// emptied contents to write into, and a chunk it replaced is let go with the content that held it.
#[test]
fn a_row_drawn_again_each_frame_is_published_without_allocating() {
    let mut list = List::of(400);
    let mut before = None;
    for frame in 0..12 {
        let drawn = list.drawn(7, row_at(7));
        let fresh = Arc::downgrade(&drawn.1);
        let content = Arc::clone(&list.content);
        let (heap, updated) =
            HeapCounts::during(|| list.owner.writer().with_chunks(&content, [drawn]));
        drop(content);
        let _ = list.publish(updated.expect("a row"));
        if frame >= 4 {
            assert_eq!(
                (heap.allocations, heap.reallocations),
                (0, 0),
                "frame {frame}: {heap:?}"
            );
        }
        // The version before is the one a host may still show: the chunk leaves with the next.
        let older = before.replace(fresh);
        if let Some(older) = older.filter(|_| frame >= 4) {
            assert_eq!(older.strong_count(), 0, "frame {frame} holds an old chunk");
        }
    }
}

/// A walk of a part of a content tells whether it holds what stood there but for its chunks.
#[test]
fn a_part_walked_again_is_told_from_one_that_changed() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let (old, new) = (
        writer.next_content_version().expect("a version"),
        writer.next_content_version().expect("a version"),
    );
    let (slot, other) = (writer.mint_node(), writer.mint_node());
    let id = RenderId::new;
    let moved = |x| EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(x, 0.0, 0.0)));
    let tagged = || EffectLayer::from(AnnotatedRegionLayer::new(row_at(0), Arc::new(1_usize)));
    /// What a part holds, by what may differ in it.
    #[derive(Clone)]
    struct Part {
        layer: EffectLayer,
        owner: usize,
        slot: Option<SceneNodeId>,
        more: bool,
        inside: bool,
    }
    let part = |part: &Part, version| {
        let mut builder = BoundaryContent::builder();
        builder.push_effect(part.layer.clone(), id(2), 0);
        if part.inside {
            builder.chunk(chunk(3, version, row_at(0)));
        }
        builder.pop_effect();
        if !part.inside {
            builder.chunk(chunk(3, version, row_at(0)));
        }
        builder.chunk(Arc::new(Chunk::new(
            id(part.owner),
            1,
            version,
            flui_painting::Canvas::new().finish(),
        )));
        builder.slot(part.slot.expect("a slot"));
        if part.more {
            builder.chunk(chunk(5, version, row_at(1)));
        }
        builder
    };
    let same = Part {
        layer: moved(4.0),
        owner: 4,
        slot: Some(slot),
        more: false,
        inside: true,
    };
    // The part stands under an effect, after a sibling.
    let content_of = |part_of: &Part| {
        let held = part(part_of, old).finish();
        let mut before = BoundaryContent::builder();
        before.chunk(chunk(8, old, row_at(5)));
        before.push_effect(moved(1.0), id(9), 0);
        before.splice(&held, 0..held.entries().len());
        before.pop_effect();
        before.finish()
    };
    let redrawn = |before: &BoundaryContent, fresh: &Part| {
        let mut replaced = Vec::new();
        let same = part(fresh, new).redraws_run(before, 2, &mut replaced);
        same.then(|| replaced.iter().map(|(at, _)| at.get()).collect::<Vec<_>>())
    };
    let before = content_of(&same);
    assert_eq!(redrawn(&before, &same), Some(vec![3, 4]));
    let changes = [
        (
            "another layer",
            Part {
                layer: moved(5.0),
                ..same.clone()
            },
        ),
        (
            "another painter",
            Part {
                owner: 6,
                ..same.clone()
            },
        ),
        (
            "another boundary",
            Part {
                slot: Some(other),
                ..same.clone()
            },
        ),
        (
            "an entry past the end",
            Part {
                more: true,
                ..same.clone()
            },
        ),
        (
            "a chunk out of its effect",
            Part {
                inside: false,
                ..same.clone()
            },
        ),
    ];
    for (what, changed) in changes {
        assert_eq!(redrawn(&before, &changed), None, "{what}");
    }
    let tagged = Part {
        layer: tagged(),
        ..same
    };
    assert_eq!(
        redrawn(&content_of(&tagged), &tagged),
        None,
        "the value of an annotation cannot be compared"
    );
}
