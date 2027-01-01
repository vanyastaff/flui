//! What a partial frame's walk steps over: a cull answers how many entries
//! cannot land in the damage, and never counts one that can (ADR-0304 §9).

use std::ops::Range;
use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect};
use flui_foundation::testing::goals::{Goal, Goals};
use flui_layer::{
    BackdropFilterLayer, BoundaryContent, Chunk, ClipRectLayer, ContentVersion, DamageRect,
    DamageRegion, EffectLayer, Entry, EntryAddress, EntryIndex, FollowerLayer, ImageFilterLayer,
    LayerLink, Region, SceneNodeId, SceneOp, SceneOwner, SceneVersion, SubtreeCull, TransformLayer,
};
use flui_painting::Canvas;
use flui_painting::paint::{
    BlendMode, BlurStyle, Clip, FilterLength, ImageFilter, MaskFilter, Paint, TileMode,
};
use flui_painting::styling::Color;

use crate::scene_damage::{Model, Rng, SURFACE, chunk, effect, initial, mutate, place, publish};

/// Where the entry at `position` of `node` stands.
pub(crate) fn address(node: SceneNodeId, position: usize) -> EntryAddress {
    EntryAddress {
        node,
        entry: EntryIndex::try_from(position).expect("a small content"),
    }
}

/// Whether the chunk at `at` can land in `rect`, asked of a cull of its own;
/// `false` for an address that names no chunk.
fn chunk_meets(version: &SceneVersion, rect: Rect<f64>, at: EntryAddress) -> bool {
    version.subtree_cull(rect).rects_met_by_chunk(at, &[rect]) == 1
}

/// Whether a walk of `version` enters the subtree of `child`, a boundary a
/// slot names, when it asks a cull by `rect` about that slot; `false` where no
/// walk comes to it.
pub(crate) fn subtree_meets(version: &SceneVersion, rect: Rect<f64>, child: SceneNodeId) -> bool {
    fn slot(version: &SceneVersion, node: SceneNodeId, child: SceneNodeId) -> Option<EntryAddress> {
        let entries = version.node(node)?.content().entries();
        entries
            .iter()
            .enumerate()
            .find_map(|(at, entry)| match entry {
                Entry::Slot { node: held, .. } if *held == child => Some(address(node, at)),
                Entry::Slot { node: held, .. } => slot(version, *held, child),
                Entry::Chunk { .. } | Entry::Effect { .. } => None,
            })
    }
    slot(version, version.root(), child)
        .is_some_and(|at| version.subtree_cull(rect).missed(at) == 0)
}

/// The first chunk among the entries `span` of `node` and the subtrees they
/// slot that can land in `rect`, each asked about alone.
fn chunk_in(
    version: &SceneVersion,
    rect: Rect<f64>,
    node: SceneNodeId,
    span: Range<usize>,
) -> Option<EntryAddress> {
    let entries = version.node(node)?.content().entries();
    span.into_iter()
        .find_map(|position| match &entries[position] {
            Entry::Chunk { .. } => {
                let at = address(node, position);
                chunk_meets(version, rect, at).then_some(at)
            }
            Entry::Slot { node: child, .. } => {
                let held = version.node(*child)?.content().entries().len();
                chunk_in(version, rect, *child, 0..held)
            }
            Entry::Effect { .. } => None,
        })
}

/// Walks `node` as the renderer does, each entry in paint order but those the
/// cull steps over, and shows `visit` each one asked about and the answer.
fn walk(
    version: &SceneVersion,
    cull: &mut SubtreeCull<'_>,
    node: SceneNodeId,
    visit: &mut impl FnMut(&mut SubtreeCull<'_>, EntryAddress, &Entry, usize),
) {
    let entries = version
        .node(node)
        .expect("an attached node")
        .content()
        .entries();
    let mut position = 0;
    while let Some(entry) = entries.get(position) {
        let at = address(node, position);
        let missed = cull.missed(at);
        visit(cull, at, entry, missed);
        if missed > 0 {
            position += missed;
            continue;
        }
        position += 1;
        if let Entry::Slot { node: child, .. } = entry {
            walk(version, cull, *child, visit);
        }
    }
}

/// The slots and chunks a walk under `cull` enters, in paint order.
fn reached(version: &SceneVersion, mut cull: SubtreeCull<'_>) -> Vec<EntryAddress> {
    let mut entries = Vec::new();
    walk(
        version,
        &mut cull,
        version.root(),
        &mut |_, at, entry, missed| {
            if missed == 0 && !matches!(entry, Entry::Effect { .. }) {
                entries.push(at);
            }
        },
    );
    entries
}

/// A walk has to step over an entry of each kind.
struct Missed {
    slot: Goal,
    chunk: Goal,
    effect: Goal,
}

impl Missed {
    fn of(goals: &Goals) -> Self {
        Self {
            slot: goals.must("a walk stepped over a slot"),
            chunk: goals.must("a walk stepped over a chunk"),
            effect: goals.must("a walk stepped over an effect"),
        }
    }

    fn mark(&self, entry: &Entry) {
        match entry {
            Entry::Slot { .. } => &self.slot,
            Entry::Chunk { .. } => &self.chunk,
            Entry::Effect { .. } => &self.effect,
        }
        .reach();
    }
}

/// A random scene of a few boundaries, after a patch on top of its first.
fn random_scene(rng: &mut Rng) -> SceneOwner {
    let mut owner = SceneOwner::new();
    let mut model = Model::of(effect, 8);
    initial(rng, &mut owner, &mut model);
    mutate(rng, &mut owner, &mut model, false);
    owner
}

/// A random root content of up to a few hundred entries: chunks at random
/// rects, runs of them under a transform, a clip or a blur, effects around one
/// chunk each and child boundaries between them, so the blocks a cull steps
/// over span every kind of entry and parent.
fn long_content(rng: &mut Rng) -> SceneOwner {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    let mut open = 0_u32;
    let mut ordinal = 0_u32;
    let mut children = Vec::new();
    // Every other scene holds an effect around a chunk as often as a chunk.
    let wrapped = rng.below(2) * 20;
    for index in 0..(16 + rng.below(600)) {
        let owner_id = u32::try_from(index).expect("a small index") + 2;
        let kind = rng.below(40);
        match kind {
            0 if open < 3 => {
                content.push_effect(long_effect(rng), RenderId::new(1), ordinal);
                ordinal += 1;
                open += 1;
            }
            1 if open > 0 => {
                content.pop_effect();
                open -= 1;
            }
            2 => {
                let child = writer.mint_node();
                let mut own = BoundaryContent::builder();
                own.chunk(chunk(owner_id, version, rng.rect()));
                children.push((child, own.finish()));
                content.slot(child);
            }
            _ if kind < wrapped => {
                content.push_effect(long_effect(rng), RenderId::new(1), ordinal);
                ordinal += 1;
                content.chunk(chunk(owner_id, version, rng.rect()));
                content.pop_effect();
            }
            _ => {
                content.chunk(chunk(owner_id, version, rng.rect()));
            }
        }
    }
    for (child, own) in children {
        writer.push(publish(child, own));
        writer.push(place(child, rng.coord(100), rng.coord(100)));
    }
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("a long content applies");
    owner
}

/// An effect of a [`long_content`].
fn long_effect(rng: &mut Rng) -> EffectLayer {
    match rng.below(3) {
        0 => EffectLayer::from(TransformLayer::at_rest(
            Matrix4::translation(rng.coord(200) - 100.0, rng.coord(200) - 100.0, 0.0)
                * Matrix4::rotation_z(rng.coord(100) / 100.0),
        )),
        1 => EffectLayer::from(ClipRectLayer::new(rng.rect(), Clip::HardEdge)),
        _ => EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
            1.0 + rng.coord(8),
        )))),
    }
}

/// A cull steps over whole siblings only, up to one that can land in the rect
/// or to the end of their parent, so a walk that follows it opens and closes
/// no effect it would have met; and nothing it steps over, however deep under
/// an effect or in a child boundary, is a chunk that could have landed there.
pub(crate) fn a_cull_steps_over_only_what_cannot_land_in_its_rect() {
    let goals = Goals::new();
    let seen = Missed::of(&goals);
    let runs = goals.must("a walk stepped over several siblings at once");
    let blocks = goals.must("a walk stepped over a block");
    for case in 0..2_000_u64 {
        let seed = 0x9E37_79B9_7F4A_7C15 ^ (case + 1).wrapping_mul(0x2545_F491_4F6C_DD1D);
        let mut rng = Rng(seed);
        let long = case.is_multiple_of(8);
        let owner = if long {
            long_content(&mut rng)
        } else {
            random_scene(&mut rng)
        };
        let version = owner.current();
        let rect = rng.rect();
        let mut cull = version.subtree_cull(rect);
        walk(
            version,
            &mut cull,
            version.root(),
            &mut |_, at, entry, missed| {
                let name = format!("case {case} (seed {seed:#x}), {missed} from {at:?}");
                if missed == 0 {
                    if matches!(entry, Entry::Chunk { .. }) {
                        assert!(
                            chunk_meets(version, rect, at),
                            "{name}: a chunk out of {rect:?}"
                        );
                    }
                    return;
                }
                let content = version.node(at.node).expect("a node").content();
                let first = at.entry.get();
                let end = first + missed;
                let around = entry.parent().map_or(content.entries().len(), |parent| {
                    content.scope_end(parent.get())
                });
                assert!(
                    end == around
                        || end < around && content.entries()[end].parent() == entry.parent(),
                    "{name}: stops inside a sibling or past its parent"
                );
                assert_eq!(
                    chunk_in(version, rect, at.node, first..end),
                    None,
                    "{name}: a chunk that can land in {rect:?}"
                );
                seen.mark(entry);
                runs.reach_if(end > content.scope_end(first));
                blocks.reach_if(missed >= 16);
            },
        );
    }
}

/// A cull asked in walk order, which keeps the chains of the path it walks,
/// answers each entry as a cull asked about it alone; the rects it counts a
/// chunk meeting are the rects whose own cull it meets.
pub(crate) fn a_cull_asked_in_walk_order_answers_as_one_asked_alone() {
    let goals = Goals::new();
    let seen = Missed::of(&goals);
    for case in 0..2_000_u64 {
        let seed = 0x2545_F491_4F6C_DD1D ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut rng = Rng(seed);
        let owner = random_scene(&mut rng);
        let version = owner.current();
        let rect = rng.rect();
        let rects = [
            rect,
            rect.translate_offset(Offset::new(rect.width() + 1.0, 0.0)),
            Rect::from_xywh(0.0, 0.0, 1.0, 1.0),
        ];
        let mut cull = version.subtree_cull(rect);
        walk(
            version,
            &mut cull,
            version.root(),
            &mut |cull, at, entry, missed| {
                let name = format!("case {case} (seed {seed:#x}), {at:?}");
                assert_eq!(missed, version.subtree_cull(rect).missed(at), "{name}");
                if missed > 0 {
                    seen.mark(entry);
                }
                if matches!(entry, Entry::Chunk { .. }) {
                    assert_eq!(
                        cull.rects_met_by_chunk(at, &rects),
                        rects
                            .iter()
                            .filter(|&&each| chunk_meets(version, each, at))
                            .count(),
                        "{name}: the rects it meets"
                    );
                }
            },
        );
    }
}

/// A walk under a region's cull reaches what the walks under its rects reach
/// together, and nothing that lies only between them.
pub(crate) fn a_region_cull_reaches_what_its_rects_reach() {
    let goals = Goals::new();
    let narrower = goals.must("an entry lay only between the rects");
    for case in 0..500_u64 {
        let seed = 0x2545_F491_4F6C_DD1D ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut rng = Rng(seed);
        let mut owner = SceneOwner::new();
        let mut model = Model::of(effect, 8);
        initial(&mut rng, &mut owner, &mut model);
        owner.apply(SURFACE).expect("the scene applies");
        let version = owner.current();
        let corner = |x: f64, y: f64| {
            DamageRect::try_enclosing(Rect::from_xywh(x, y, 40.0, 40.0), SURFACE.size)
                .expect("finite")
                .expect("on the surface")
        };
        let mut region = Region::new(corner(0.0, 0.0));
        region.insert(corner(300.0, 200.0));
        region.insert(corner(700.0, 500.0));
        assert_eq!(region.rects().len(), 3, "the rects stay apart");
        let each: Vec<_> = region
            .rects()
            .iter()
            .map(|rect| reached(version, version.subtree_cull(rect.to_rect())))
            .collect();
        let whole = reached(version, version.subtree_cull(region.bounds().to_rect()));
        let together: Vec<_> = whole
            .iter()
            .copied()
            .filter(|at| each.iter().any(|one| one.contains(at)))
            .collect();
        assert_eq!(
            reached(version, version.region_cull(&region)),
            together,
            "case {case} (seed {seed:#x})"
        );
        narrower.reach_if(together.len() < whole.len());
    }
}

/// Checks that each chunk and child boundary of `held` outside an effect, however deep, can land where
/// `cull` asks, asked about alone, unless it draws nothing. Marks `deeper` at a boundary inside.
fn assert_all_lands<'v>(
    version: &'v SceneVersion,
    cull: &impl Fn() -> SubtreeCull<'v>,
    held: SceneNodeId,
    deeper: &Goal,
    name: &str,
) {
    let entries = version.node(held).expect("a node").content().entries();
    for (position, entry) in entries.iter().enumerate() {
        if entry.parent().is_some() {
            continue;
        }
        let at = address(held, position);
        let nothing = match entry {
            Entry::Chunk { chunk, .. } => chunk.draws_nothing(),
            Entry::Slot { node, .. } => version.node(*node).expect("a child").draws_nothing(),
            Entry::Effect { .. } => continue,
        };
        if nothing {
            continue;
        }
        assert_eq!(cull().missed(at), 0, "{name}: {at:?}");
        if let Entry::Slot { node, .. } = entry {
            deeper.reach();
            assert_all_lands(version, cull, *node, deeper, name);
        }
    }
}

/// Where a cull says that all of a child boundary lands in what it asks about, each part of it does,
/// so a walk that asks about none of them enters what one that asks enters. A clip that cuts the
/// boundary, and an edge of it outside, have the cull say no.
pub(crate) fn a_boundary_a_cull_holds_lands_whole() {
    let goals = Goals::new();
    let deeper = goals.must("a boundary inside a held one was asked about");
    let of_region = goals.must("a region held a boundary in one of its rects");
    let cut = goals.must("a boundary that meets the rect was not held");
    for case in 0..4_000_u64 {
        let seed = 0x2545_F491_4F6C_DD1D ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut rng = Rng(seed);
        let owner = random_scene(&mut rng);
        let version = owner.current();
        let near = Rect::from_xywh(0.0, 0.0, 200.0 + rng.coord(600), 200.0 + rng.coord(400));
        let mut region = Region::new(
            DamageRect::try_enclosing(near, SURFACE.size)
                .expect("finite")
                .expect("on the surface"),
        );
        if rng.below(2) == 0 {
            let far = Rect::from_xywh(near.right() + 20.0, near.bottom() + 20.0, 9.0, 9.0);
            if let Ok(Some(far)) = DamageRect::try_enclosing(far, SURFACE.size) {
                region.insert(far);
            }
        }
        let name = format!("case {case} (seed {seed:#x})");
        let mut cull = version.region_cull(&region);
        let root = version.root();
        walk(version, &mut cull, root, &mut |cull, at, entry, missed| {
            let Entry::Slot { node: child, .. } = entry else {
                return;
            };
            if missed > 0 {
                return;
            }
            if cull.holds(*child) {
                of_region.reach_if(region.rects().len() > 1);
                let alone = || version.region_cull(&region);
                assert_all_lands(version, &alone, *child, &deeper, &format!("{name}, {at:?}"));
            } else {
                cut.reach();
            }
        });
    }
}

/// The rows of a list under the clip of its viewport, each a boundary: the list is not held, since the
/// clip cuts it, a row the clip leaves whole is, and the row it cuts is not.
pub(crate) fn a_clip_that_cuts_a_list_keeps_it_from_being_held() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let (root, list) = (writer.current().root(), writer.mint_node());
    let rows = [(); 4].map(|()| writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    for (index, &row) in (0_u32..).zip(&rows) {
        let mut own = BoundaryContent::builder();
        own.chunk(chunk(
            10 + index,
            version,
            Rect::from_xywh(0.0, 0.0, 50.0, 20.0),
        ));
        writer.push(publish(row, own.finish()));
        writer.push(place(row, 0.0, f64::from(index) * 20.0));
        content.slot(row);
    }
    writer.push(publish(list, content.finish()));
    writer.push(place(list, 0.0, 0.0));
    let mut content = BoundaryContent::builder();
    let viewport = ClipRectLayer::new(Rect::from_xywh(0.0, 0.0, 50.0, 50.0), Clip::HardEdge);
    content.push_effect(EffectLayer::from(viewport), RenderId::new(1), 0);
    content.slot(list);
    content.pop_effect();
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("a list applies");
    let version = owner.current();

    let mut cull = version.subtree_cull(Rect::from_xywh(0.0, 0.0, 400.0, 400.0));
    let mut answers = Vec::new();
    walk(version, &mut cull, root, &mut |cull, _, entry, missed| {
        if let Entry::Slot { node, .. } = entry {
            answers.push((missed, cull.holds(*node)));
        }
    });
    assert_eq!(
        answers,
        [(0, false), (0, true), (0, true), (0, false), (1, false)],
        "the list, two whole rows, the row the clip cuts and the one below it"
    );
}

/// A walk that stood under a clip and goes on to a child beside it, without asking about its slot,
/// reads the child outside the clip.
pub(crate) fn a_child_beside_a_clip_is_not_cut_by_it() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let (root, child) = (writer.current().root(), writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    let mut own = BoundaryContent::builder();
    own.chunk(chunk(2, version, Rect::from_xywh(40.0, 40.0, 10.0, 10.0)));
    writer.push(publish(child, own.finish()));
    writer.push(place(child, 0.0, 0.0));
    let mut content = BoundaryContent::builder();
    let clip = ClipRectLayer::new(Rect::from_xywh(0.0, 0.0, 5.0, 5.0), Clip::HardEdge);
    content.push_effect(EffectLayer::from(clip), RenderId::new(1), 0);
    content.chunk(chunk(1, version, Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
    content.pop_effect();
    content.slot(child);
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("a clip and a child apply");

    let mut cull = (owner.current()).subtree_cull(Rect::from_xywh(0.0, 0.0, 400.0, 400.0));
    assert_eq!(cull.missed(address(root, 1)), 0, "the chunk in the clip");
    assert_eq!(cull.missed(address(child, 0)), 0, "the chunk beside it");
}

/// A chunk lands through its node's placement; an address that names no chunk
/// meets no rect, one that names no entry of the version is not stepped over,
/// and an entry of a node nothing slots is stepped over alone.
pub(crate) fn an_address_is_read_where_its_node_stands() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let child = writer.mint_node();
    let loose = writer.mint_node();
    let version = writer.next_content_version().expect("a version");
    let square = Rect::from_xywh(0.0, 0.0, 10.0, 10.0);
    let squares = |count: u32| {
        let mut own = BoundaryContent::builder();
        for index in 0..count {
            own.chunk(chunk(2 + index, version, square));
        }
        own.finish()
    };
    writer.push(publish(child, squares(1)));
    writer.push(place(child, 100.0, 0.0));
    writer.push(publish(loose, squares(2)));
    let mut content = BoundaryContent::builder();
    content.chunk(chunk(1, version, square));
    content.slot(child);
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("a placed child applies");
    let version = owner.current();

    let moved = Rect::from_xywh(102.0, 2.0, 4.0, 4.0);
    let drawn = Rect::from_xywh(2.0, 2.0, 4.0, 4.0);
    assert!(
        chunk_meets(version, moved, address(child, 0)),
        "the child's square where its placement moves it"
    );
    assert!(
        !chunk_meets(version, drawn, address(child, 0)),
        "not where the child's square is drawn before its placement"
    );
    assert!(chunk_meets(version, drawn, address(root, 0)));
    assert!(!chunk_meets(version, moved, address(root, 0)));

    let everywhere = Rect::from_xywh(0.0, 0.0, 200.0, 20.0);
    let mut other = SceneOwner::new();
    let stranger = other.writer().current().root();
    // (row, the address, the entries stepped over)
    for (name, at, missed) in [
        ("a slot", address(root, 1), 0),
        ("past the content's end", address(root, 2), 0),
        ("a node of another lineage", address(stranger, 0), 0),
        ("a node nothing slots", address(loose, 0), 1),
    ] {
        let mut cull = version.subtree_cull(everywhere);
        assert_eq!(cull.rects_met_by_chunk(at, &[everywhere]), 0, "{name}");
        assert_eq!(cull.missed(at), missed, "{name}");
    }
}

/// An effect is stepped over with everything under it where what they draw
/// together, moved, clipped and spread by the effects as the renderer does,
/// cannot land in the rect; one whose drawing the content alone does not know
/// is entered, and what it holds is asked about.
pub(crate) fn an_effect_is_stepped_over_with_its_scope() {
    let translate =
        |x: f64| EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(x, 0.0, 0.0)));
    let clip = |right: f64| {
        EffectLayer::from(ClipRectLayer::new(
            Rect::from_ltrb(0.0, 0.0, right, 50.0),
            Clip::HardEdge,
        ))
    };
    let blur = || {
        EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
            4.0,
        ))))
    };
    let smear = || {
        EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur_with_tile_mode(
            FilterLength::new(4.0),
            FilterLength::new(4.0),
            TileMode::Clamp,
        )))
    };
    let magnify = |by: f64| {
        let magnifier = ImageFilter::try_magnify(Point::ZERO, by).expect("a finite magnifier");
        EffectLayer::from(ImageFilterLayer::new(magnifier))
    };
    let dilate = |radius: f64| {
        let radius = FilterLength::try_new(radius).expect("a finite radius");
        EffectLayer::from(ImageFilterLayer::new(ImageFilter::dilate(radius)))
    };
    let scale =
        |x: f64, y: f64| EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(x, y, 1.0)));
    let backdrop = || {
        EffectLayer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(4.0)),
            BlendMode::SrcOver,
            Rect::from_xywh(0.0, 0.0, 50.0, 50.0),
        ))
    };
    let link = LayerLink::new();
    let follower = || EffectLayer::from(FollowerLayer::new(link));
    /// What stands under the innermost effect of a row.
    #[derive(Clone, Copy)]
    enum InnerContent {
        /// One square, [0, 0, 10, 10].
        Square,
        /// The shadow of the square, of sigma 3.
        Shadow,
        /// A child boundary that draws the square, placed at the origin.
        Child,
        Nothing,
    }
    // (row, the effects from the outermost, what they hold, the left edge of
    // the rect asked about, one pixel wide, the entries stepped over from the
    // outermost effect, of the effects, the square or slot, and a square after
    // them far off to the right)
    let rows: [(&str, Vec<EffectLayer>, InnerContent, f64, usize); 21] = [
        (
            "moved onto the rect",
            vec![translate(100.0)],
            InnerContent::Square,
            105.0,
            0,
        ),
        (
            "moved off it",
            vec![translate(100.0)],
            InnerContent::Square,
            5.0,
            3,
        ),
        (
            "moved off it by the inner of two",
            vec![translate(20.0), translate(100.0)],
            InnerContent::Square,
            25.0,
            4,
        ),
        (
            "moved onto it by two",
            vec![translate(20.0), translate(100.0)],
            InnerContent::Square,
            125.0,
            0,
        ),
        (
            "clipped away from it",
            vec![clip(4.0)],
            InnerContent::Square,
            8.0,
            3,
        ),
        (
            "shown by its clip",
            vec![clip(4.0)],
            InnerContent::Square,
            2.0,
            0,
        ),
        (
            "clipped before it is moved",
            vec![translate(100.0), clip(4.0)],
            InnerContent::Square,
            108.0,
            4,
        ),
        (
            "blurred onto it",
            vec![blur()],
            InnerContent::Square,
            16.0,
            0,
        ),
        (
            "blurred short of it",
            vec![blur()],
            InnerContent::Square,
            60.0,
            3,
        ),
        (
            "a blur that smears its input, far from it",
            vec![smear()],
            InnerContent::Square,
            60.0,
            0,
        ),
        // The dilation draws one whole pixel past the square, off the grid by a tenth of one, and
        // the magnifier reads the pixels that covers whole.
        (
            "a dilation's whole pixel magnified onto it",
            vec![translate(0.1), magnify(8.0), dilate(0.1)],
            InnerContent::Square,
            101.0,
            0,
        ),
        // The shadow of 10 units reaches 10 more, each half a pixel across, magnified by 4.
        (
            "a shadow magnified onto it under a scale of the axes apart",
            vec![scale(0.5, 3.0), magnify(4.0)],
            InnerContent::Shadow,
            39.0,
            0,
        ),
        (
            "a shadow magnified short of it under a scale of the axes apart",
            vec![scale(0.5, 3.0), magnify(4.0)],
            InnerContent::Shadow,
            48.0,
            4,
        ),
        (
            "a blur that smears its input, which is nothing",
            vec![smear()],
            InnerContent::Nothing,
            60.0,
            2,
        ),
        (
            "a blur that smears its input, clipped off it",
            vec![clip(20.0), smear()],
            InnerContent::Square,
            60.0,
            4,
        ),
        (
            "a backdrop over it, nothing under",
            vec![backdrop()],
            InnerContent::Nothing,
            40.0,
            0,
        ),
        (
            "a backdrop beside it",
            vec![backdrop()],
            InnerContent::Nothing,
            60.0,
            2,
        ),
        (
            "nothing under it",
            vec![translate(100.0)],
            InnerContent::Nothing,
            105.0,
            2,
        ),
        (
            "a child boundary off the rect",
            vec![translate(100.0)],
            InnerContent::Child,
            5.0,
            0,
        ),
        (
            "a child boundary off the rect, two effects in",
            vec![translate(20.0), translate(100.0)],
            InnerContent::Child,
            5.0,
            0,
        ),
        (
            "a follower",
            vec![translate(20.0), follower()],
            InnerContent::Square,
            500.0,
            0,
        ),
    ];
    for (name, effects, held, left, missed) in rows {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let square = || chunk(2, version, Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        let mut content = BoundaryContent::builder();
        let depth = effects.len();
        for (ordinal, effect) in effects.into_iter().enumerate() {
            let ordinal = u32::try_from(ordinal).expect("a few effects");
            content.push_effect(effect, RenderId::new(1), ordinal);
        }
        let mut child = None;
        match held {
            InnerContent::Square => {
                content.chunk(square());
            }
            InnerContent::Shadow => {
                let blur = MaskFilter::blur(BlurStyle::Normal, 3.0).expect("a sigma above zero");
                let mut canvas = Canvas::new();
                canvas.draw_rect(
                    Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
                    &Paint::fill(Color::RED).with_mask_filter(blur),
                );
                let picture = canvas.finish();
                content.chunk(Arc::new(Chunk::new(RenderId::new(2), 0, version, picture)));
            }
            InnerContent::Child => {
                let node = writer.mint_node();
                let mut own = BoundaryContent::builder();
                own.chunk(square());
                writer.push(publish(node, own.finish()));
                writer.push(place(node, 0.0, 0.0));
                content.slot(node);
                child = Some(address(root, depth));
            }
            InnerContent::Nothing => {}
        }
        for _ in 0..depth {
            content.pop_effect();
        }
        content.chunk(chunk(3, version, Rect::from_xywh(700.0, 0.0, 10.0, 10.0)));
        writer.push(publish(root, content.finish()));
        owner.apply(SURFACE).expect("an effect over a square");
        let mut cull = owner
            .current()
            .subtree_cull(Rect::from_xywh(left, 4.0, 1.0, 1.0));
        assert_eq!(cull.missed(address(root, 0)), missed, "{name}");
        if let Some(slot) = child {
            assert_eq!(cull.missed(slot), 1, "{name}: the slot it holds");
        }
    }
}

/// A clip that cuts part of what it holds is entered in every pixel that both
/// touch, though what they share misses it: turned, the corner of that part
/// ends before a pixel that holds ink on one side of it and an anti-aliased
/// edge of the clip on the other, and the renderer multiplies the two.
pub(crate) fn a_clip_is_entered_in_a_pixel_beside_what_it_shows() {
    // The clip and the ink share [0, 0, 1, 1], whose corner (1, 0) lands at
    // (0.997, 0.707): just short of the pixel asked about, which holds
    // (1.35, 0.35) of the ink and (1.21, 0.92) of the clip.
    let turned =
        Matrix4::translation(0.29, 0.0, 0.0) * Matrix4::rotation_z(std::f64::consts::FRAC_PI_4);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    let turn = EffectLayer::from(TransformLayer::at_rest(turned));
    content.push_effect(turn, RenderId::new(1), 0);
    let clip = ClipRectLayer::new(Rect::from_ltrb(0.0, 0.0, 10.0, 1.0), Clip::AntiAlias);
    content.push_effect(EffectLayer::from(clip), RenderId::new(1), 1);
    content.chunk(chunk(2, version, Rect::from_ltrb(0.0, -10.0, 1.0, 1.0)));
    content.pop_effect();
    content.pop_effect();
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("a clip under a turn");

    let pixel = Rect::from_ltrb(1.0, 0.0, 2.0, 1.0);
    assert!(
        chunk_meets(owner.current(), pixel, address(root, 2)),
        "the pixel shows the ink"
    );
    assert_eq!(
        reached(owner.current(), owner.current().subtree_cull(pixel)),
        [address(root, 2)],
        "so a walk comes to it"
    );
}

/// Two turns out of the plane, one inside the other, show what they hold where
/// the renderer draws it: each layer drops the depth its matrix gives
/// (ADR-0437), so 45° twice halves a width, where the product of the two would
/// leave none of it. The cull, a repaint, a move of one of the turns and a
/// backdrop under them all read it there.
pub(crate) fn nested_turns_land_what_they_hold_on_the_plane() {
    use std::f64::consts::{FRAC_PI_3, FRAC_PI_4};
    let turned = |by: f64| EffectLayer::from(TransformLayer::at_rest(Matrix4::rotation_y(by)));
    let covers = |owner: &SceneOwner, right: f64, bottom: f64| match owner.patch_damage() {
        DamageRegion::Region(region) => region.rects().iter().any(|rect| {
            (rect.left(), rect.top()) == (0, 0)
                && f64::from(rect.right()) >= right
                && f64::from(rect.bottom()) >= bottom
        }),
        other => panic!("expected a region, got {other:?}"),
    };
    for unshared in [false, true] {
        let name = format!("unshared damage {unshared}");
        let mut owner = SceneOwner::new();
        if unshared {
            owner.force_unshared_damage();
        }
        let mut inner = None;
        // A dot under the turns, a wide square in them and a backdrop of 50 by
        // 50 over both.
        let mut paint = |owner: &mut SceneOwner, dot: ContentVersion, square: ContentVersion| {
            let mut content = BoundaryContent::builder();
            content.chunk(chunk(2, dot, Rect::from_xywh(10.0, 20.0, 2.0, 2.0)));
            content.push_effect(turned(FRAC_PI_4), RenderId::new(1), 0);
            inner = Some(content.push_effect(turned(FRAC_PI_4), RenderId::new(1), 1));
            content.chunk(chunk(3, square, Rect::from_xywh(0.0, 0.0, 100.0, 10.0)));
            let backdrop = BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(1.0)),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 50.0, 50.0),
            );
            content.push_effect(EffectLayer::from(backdrop), RenderId::new(1), 2);
            for _ in 0..3 {
                content.pop_effect();
            }
            let mut writer = owner.writer();
            let root = writer.current().root();
            writer.push(publish(root, content.finish()));
            owner.apply(SURFACE).expect("two turns");
        };
        let mut writer = owner.writer();
        let [first, second, third] =
            [(); 3].map(|()| writer.next_content_version().expect("a version"));
        paint(&mut owner, first, first);

        let version = owner.current();
        for (left, shown) in [(40.0, true), (60.0, false), (-10.0, false)] {
            let rect = Rect::from_xywh(left, 4.0, 1.0, 1.0);
            let walked = reached(version, version.subtree_cull(rect));
            assert_eq!(!walked.is_empty(), shown, "{name}, at {left}: {walked:?}");
        }

        paint(&mut owner, first, second);
        assert!(covers(&owner, 50.0, 10.0), "{name}: the square repainted");
        paint(&mut owner, third, second);
        assert!(
            covers(&owner, 25.0, 50.0),
            "{name}: the dot under a backdrop"
        );

        let root = owner.current().root();
        let content = Arc::clone(owner.current().node(root).expect("the root").content());
        let inner = inner.expect("the inner turn");
        let mut writer = owner.writer();
        let next = writer
            .with_effects(&content, [(inner, turned(FRAC_PI_3))])
            .expect("an update of the inner turn");
        writer.push(SceneOp::Publish {
            node: root,
            content: next,
        });
        owner.apply(SURFACE).expect("the update applies");
        assert!(covers(&owner, 50.0, 10.0), "{name}: the inner turn moved");
    }
}

/// How the squares of a [`grid`] stand in its content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Squares {
    /// Under the boundary itself.
    Bare,
    /// Under one effect.
    UnderOne,
    /// Each under an effect of its own.
    UnderTheirOwn,
}

const GRID: usize = 64;

/// How far each effect of a [`grid`] moves what it holds, both ways.
const MOVED: f64 = 10.0;

fn moved(by: f64) -> EffectLayer {
    EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(by, by, 0.0)))
}

/// `GRID` rows of `GRID` squares, 2 by 2 and 4 apart.
fn grid(squares: Squares) -> SceneOwner {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    if squares == Squares::UnderOne {
        content.push_effect(moved(MOVED), RenderId::new(1), 0);
    }
    for index in 0..GRID * GRID {
        let (column, row) = ((index % GRID) as f64, (index / GRID) as f64);
        let ordinal = u32::try_from(index).expect("a small index");
        if squares == Squares::UnderTheirOwn {
            content.push_effect(moved(MOVED), RenderId::new(1), ordinal);
        }
        content.chunk(chunk(
            ordinal + 2,
            version,
            Rect::from_xywh(4.0 * column, 4.0 * row, 2.0, 2.0),
        ));
        if squares == Squares::UnderTheirOwn {
            content.pop_effect();
        }
    }
    if squares == Squares::UnderOne {
        content.pop_effect();
    }
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("a grid applies");
    owner
}

/// Many siblings are stepped over a block at a time, whether they stand under
/// the boundary, under one effect or each under an effect of its own: the cull
/// tests far fewer reaches than the squares it steps over, and the one it
/// stops at, found to meet, is answered again without a test.
pub(crate) fn many_siblings_take_a_test_per_block() {
    for squares in [Squares::Bare, Squares::UnderOne, Squares::UnderTheirOwn] {
        let owner = grid(squares);
        let version = owner.current();
        let root = version.root();
        let count = GRID * GRID;
        // Where the first square and the last, or the effect around it, stand.
        let (first, last) = match squares {
            Squares::Bare => (0, count - 1),
            Squares::UnderOne => (1, count),
            Squares::UnderTheirOwn => (0, 2 * (count - 1)),
        };
        // Over the last square alone, where the effect moves it.
        let offset = if squares == Squares::Bare { 0.0 } else { MOVED };
        let corner = 4.0 * (GRID - 1) as f64 + offset;
        let rect = Rect::from_xywh(corner + 0.5, corner + 0.5, 1.0, 1.0);
        let mut cull = version.subtree_cull(rect);
        assert_eq!(
            cull.missed(address(root, first)),
            last - first,
            "{squares:?}: every square but the last"
        );
        let tested = cull.reaches_tested();
        assert!(
            tested * 32 < u64::try_from(count).expect("a small grid"),
            "{squares:?}: stepping over {count} squares tested {tested} reaches"
        );
        assert_eq!(
            cull.missed(address(root, last)),
            0,
            "{squares:?}: the last meets"
        );
        assert_eq!(
            cull.reaches_tested(),
            tested,
            "{squares:?}: the entry the run stopped at is not tested again"
        );
    }
}

/// A content built entry by entry as `like` is, each effect with the layer
/// `like` holds for it.
pub(crate) fn rebuilt(like: &BoundaryContent) -> BoundaryContent {
    let mut content = BoundaryContent::builder();
    let mut open: Vec<EntryIndex> = Vec::new();
    for (position, entry) in like.entries().iter().enumerate() {
        while open.last().copied() != entry.parent() {
            open.pop().expect("an entry's parent is open");
            content.pop_effect();
        }
        match entry {
            Entry::Effect { owner, ordinal, .. } => {
                let index = EntryIndex::try_from(position).expect("a small content");
                let layer = like.effect_layer(index).expect("an effect's layer");
                let effect = EffectLayer::try_from(layer.clone()).expect("an effect");
                open.push(content.push_effect(effect, *owner, *ordinal));
            }
            Entry::Chunk { chunk, .. } => {
                content.chunk(Arc::clone(chunk));
            }
            Entry::Slot { node, .. } => {
                content.slot(*node);
            }
        }
    }
    for _ in open {
        content.pop_effect();
    }
    content.finish()
}

/// A root content of up to a few hundred rows, one below another and each a
/// unit high, so a block over a run of them is a band of the surface: some
/// under an effect that moves or clips them, some of these holding a run of
/// rows long enough for blocks of its own.
fn rows(rng: &mut Rng) -> SceneOwner {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    let count = 40 + rng.below(700);
    let (mut row, mut ordinal) = (0, 0);
    while row < count {
        let held = match rng.below(24) {
            0 => 20 + rng.below(40),
            1..=11 => 1,
            _ => 0,
        };
        if held > 0 {
            content.push_effect(row_effect(rng), RenderId::new(1), ordinal);
            ordinal += 1;
        }
        for _ in 0..held.max(1) {
            // Inside a run some rows stand under an effect too.
            let wrapped = held > 1 && rng.below(4) == 0;
            if wrapped {
                content.push_effect(row_effect(rng), RenderId::new(1), ordinal);
                ordinal += 1;
            }
            let owner_id = u32::try_from(row).expect("a small index") + 2;
            let rect = Rect::from_xywh(0.0, row as f64, 100.0, 1.0);
            content.chunk(chunk(owner_id, version, rect));
            if wrapped {
                content.pop_effect();
            }
            row += 1;
        }
        if held > 0 {
            content.pop_effect();
        }
    }
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("a list applies");
    owner
}

/// An effect of [`rows`]: a move by a few of them, now and then a far one, or
/// a clip to a band.
fn row_effect(rng: &mut Rng) -> EffectLayer {
    match rng.below(8) {
        0 => EffectLayer::from(ClipRectLayer::new(
            Rect::from_xywh(0.0, rng.coord(700), 100.0, 40.0),
            Clip::HardEdge,
        )),
        1 => moved(rng.coord(400) - 200.0),
        _ => moved(rng.coord(9) - 4.0),
    }
}

/// A content whose effects were updated a few at a time steps a walk over what
/// one built anew with the same layers does, in as many tests: an update reads
/// again every block over an effect that now draws otherwise, however deep the
/// effect lies, and leaves none wider than it is.
pub(crate) fn an_updated_content_is_culled_as_one_built_anew() {
    let goals = Goals::new();
    let updated_effects = goals.must_times(1_000, "an effect was updated");
    let stepped = goals.must_times(100, "a walk stepped over a block");
    for case in 0..300_u64 {
        let seed = 0xD1B5_4A32_D192_ED03 ^ (case + 1).wrapping_mul(0x2545_F491_4F6C_DD1D);
        let mut rng = Rng(seed);
        let mut owner = rows(&mut rng);
        let root = owner.current().root();
        for _ in 0..3 {
            let content = Arc::clone(owner.current().node(root).expect("the root").content());
            let effects: Vec<EntryIndex> = content.effect_layers().map(|(at, _)| at).collect();
            let mut replaced: Vec<(EntryIndex, EffectLayer)> = Vec::new();
            for effect in effects {
                if rng.below(24) == 0 {
                    replaced.push((effect, row_effect(&mut rng)));
                }
            }
            for _ in &replaced {
                updated_effects.reach();
            }
            let mut writer = owner.writer();
            let next = writer
                .with_effects(&content, replaced)
                .expect("an update of effects the content holds");
            writer.push(SceneOp::Publish {
                node: root,
                content: next,
            });
            drop(content);
            let applied = owner.apply(SURFACE).expect("the update applies");
            owner.restock(applied.released.reclaim());

            let updated = owner.current().clone();
            let anew = rebuilt(updated.node(root).expect("the root").content());
            let mut writer = owner.writer();
            writer.push(publish(root, anew));
            owner.apply(SURFACE).expect("the same content applies");
            for _ in 0..4 {
                let rect = Rect::from_xywh(0.0, rng.coord(740), 10.0, 1.0 + rng.coord(8));
                let answers = |version: &SceneVersion| {
                    let mut answers = Vec::new();
                    let mut cull = version.subtree_cull(rect);
                    walk(version, &mut cull, root, &mut |_, at, _, missed| {
                        answers.push((at, missed));
                    });
                    (answers, cull.reaches_tested())
                };
                let (one, other) = (answers(&updated), answers(owner.current()));
                assert_eq!(one, other, "case {case} (seed {seed:#x}), {rect:?}");
                stepped.reach_if(one.0.iter().any(|(_, missed)| *missed >= 16));
            }
        }
    }
}

/// An update of an effect alone moves what a cull reads of it: a square is
/// entered where its effect now shows it and stepped over where it showed it
/// before, asked about by itself, in the block it stands in and through the
/// effect around it.
pub(crate) fn a_cull_reads_an_effect_where_an_update_moved_it() {
    let far = 300.0;
    for around in [false, true] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        if around {
            content.push_effect(moved(0.0), RenderId::new(1), 0);
        }
        let mut updated = None;
        for index in 0..40_u32 {
            let effect = content.push_effect(moved(0.0), RenderId::new(2), index);
            content.chunk(chunk(
                index + 3,
                version,
                Rect::from_xywh(4.0 * f64::from(index), 0.0, 2.0, 2.0),
            ));
            content.pop_effect();
            if index == 20 {
                updated = Some(effect);
            }
        }
        if around {
            content.pop_effect();
        }
        let content = Arc::new(content.finish());
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::clone(&content),
        });
        owner.apply(SURFACE).expect("a row of moved squares");

        let updated = updated.expect("the twentieth effect");
        let square = address(root, updated.get() + 1);
        let before = Rect::from_xywh(80.5, 0.5, 1.0, 1.0);
        let after = Rect::from_xywh(80.5 + far, far + 0.5, 1.0, 1.0);
        let shows =
            |owner: &SceneOwner, rect| reached(owner.current(), owner.current().subtree_cull(rect));
        assert_eq!(shows(&owner, before), [square], "around {around}: at first");
        assert_eq!(
            shows(&owner, after),
            [],
            "around {around}: nothing there yet"
        );

        let mut writer = owner.writer();
        let next = writer
            .with_effects(&content, [(updated, moved(far))])
            .expect("an update of one transform");
        writer.push(SceneOp::Publish {
            node: root,
            content: next,
        });
        owner.apply(SURFACE).expect("the update applies");
        assert_eq!(
            shows(&owner, after),
            [square],
            "around {around}: where it moved"
        );
        assert_eq!(
            shows(&owner, before),
            [],
            "around {around}: gone from there"
        );
    }
}
