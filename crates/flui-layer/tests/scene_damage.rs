//! A patch's damage is the footprint of its operations under the version
//! before and after it, closed over what filters read, and it covers what a
//! full diff of the two versions finds (ADR-0304 §4, §6, §11).

use rustc_hash::FxHashMap;
use std::sync::Arc;

use flui_foundation::geometry::{Matrix4, Offset, Point, RRect, RSuperellipse, Rect, Size};
use flui_foundation::testing::goals::Goals;
use flui_foundation::{LayerId, RenderId, SurfaceGeneration, TextDirection};
use flui_layer::EffectLayer;
use flui_layer::{
    BackdropFilterLayer, BackdropGroupKey, BoundaryContent, Chunk, ClipPathLayer, ClipRRectLayer,
    ClipRectLayer, ClipSuperellipseLayer, Closures, ColorFilterLayer, ContentToken, ContentVersion,
    DamageBaseline, DamageMode, DamageRect, DamageRegion, Entry, EntryAddress, EntryIndex,
    FollowerLayer, FullReason, GroupComposite, ImageFilterLayer, Layer, LayerDiffer, LayerLink,
    LayerNode, LeaderClip, LeaderLayer, LeaderPart, LeaderParts, OffsetLayer, OpacityLayer,
    PictureLayer, Placement, Region, SceneNodeId, SceneOp, SceneOwner, SceneVersion,
    ShaderMaskLayer, StampedNode, StampedTree, SurfaceKey, TransformLayer, close_over,
    resolve_follower_transform,
};
use flui_painting::paint::{
    BlendMode, BlurStyle, Clip, ColorFilter, ColorMatrix, FilterLength, ImageFilter, ImageSampling,
    ImageTransform, MaskFilter, Path, TileMode,
};
use flui_painting::styling::Color;
use flui_painting::typography::TextBox;
use flui_painting::{Canvas, paint::Paint};

use crate::scene_cull::{address, subtree_meets};

pub(crate) const SURFACE: SurfaceKey = SurfaceKey::new((800, 600), SurfaceGeneration::ZERO);

fn paint(rect: Rect<f64>) -> flui_painting::DisplayList {
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(Color::RED));
    canvas.finish()
}

pub(crate) fn chunk(owner: u32, version: ContentVersion, rect: Rect<f64>) -> Arc<Chunk> {
    Arc::new(Chunk::new(
        RenderId::new(owner as usize),
        0,
        version,
        paint(rect),
    ))
}

pub(crate) fn place(node: SceneNodeId, x: f64, y: f64) -> SceneOp {
    SceneOp::Place {
        node,
        placement: Placement::try_new(Offset::new(x, y)).expect("a finite offset"),
    }
}

pub(crate) fn publish(node: SceneNodeId, content: BoundaryContent) -> SceneOp {
    SceneOp::Publish {
        node,
        content: Arc::new(content),
    }
}

pub(crate) fn covering(l: f64, t: f64, r: f64, b: f64) -> DamageRect {
    DamageRect::try_covering(Rect::from_ltrb(l, t, r, b), SURFACE.size)
        .expect("finite")
        .expect("on the surface")
}

fn rects(damage: DamageRegion) -> Vec<DamageRect> {
    match damage {
        DamageRegion::Region(region) => region.rects().to_vec(),
        other => panic!("expected a region, got {other:?}"),
    }
}

/// Whether one rect of `damage` covers `rect`.
pub(crate) fn covered(damage: &[DamageRect], rect: DamageRect) -> bool {
    damage.iter().any(|outer| {
        outer.left() <= rect.left()
            && outer.top() <= rect.top()
            && outer.right() >= rect.right()
            && outer.bottom() >= rect.bottom()
    })
}

// Patch footprint damage

/// Lines of a width of the screen damage half of it on every side of where they lie, whatever scales
/// them: the box a version stores of them says nothing of the screen.
#[test]
fn lines_of_a_width_of_the_screen_are_damaged_as_wide_as_they_are() {
    // One that slants, a flat one, an upright one and a dot.
    for (points, damaged) in [
        (
            vec![[0.0, 20.0], [10.0, 40.0]],
            covering(97.0, 202.0, 143.0, 213.0),
        ),
        (
            vec![[0.0, 20.0], [10.0, 20.0]],
            covering(97.0, 202.0, 143.0, 208.0),
        ),
        (
            vec![[5.0, 20.0], [5.0, 60.0]],
            covering(117.0, 202.0, 123.0, 218.0),
        ),
        (vec![[5.0, 20.0]], covering(117.0, 202.0, 123.0, 208.0)),
    ] {
        let mesh = flui_painting::LineMesh::builder().line(points).finish();
        recolored_lines_damage(&mesh.expect("points within reach"), damaged);
    }
}

/// Lines 6 pixels wide, drawn anew in another colour, damage `expected`.
fn recolored_lines_damage(mesh: &flui_painting::LineMesh, expected: DamageRect) {
    let mut owner = SceneOwner::new();
    let publish_line = |owner: &mut SceneOwner, color: Color| {
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let mut canvas = Canvas::new();
        canvas.draw_line_mesh(mesh, flui_painting::LineWidth::Physical(6.0), color);
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(TransformLayer::at_rest(
                Matrix4::translation(100.0, 200.0, 0.0) * Matrix4::scaling(4.0, 0.25, 1.0),
            )),
            RenderId::new(1),
            0,
        );
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(1),
            1,
            version,
            canvas.finish(),
        )));
        content.pop_effect();
        writer.push(publish(root, content.finish()));
    };
    publish_line(&mut owner, Color::RED);
    owner.apply(SURFACE).expect("the lines");
    publish_line(&mut owner, Color::BLUE);
    owner.apply(SURFACE).expect("the lines in another colour");
    let damage = rects(owner.patch_damage());
    assert!(covered(&damage, expected), "{damage:?} for {expected:?}");
    assert!(
        !covered(&damage, covering(80.0, 202.0, 81.0, 213.0)),
        "{damage:?}"
    );
}

/// Moving a boundary damages its subtree where it was and where it is, and
/// nothing between.
#[test]
fn a_place_damages_the_subtree_under_both_placements() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (a, b) = (writer.mint_node(), writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    let mut leaf = BoundaryContent::builder();
    leaf.chunk(chunk(1, version, Rect::from_xywh(0.0, 0.0, 40.0, 20.0)));
    writer.push(publish(b, leaf.finish()));
    let mut middle = BoundaryContent::builder();
    middle.slot(b);
    writer.push(publish(a, middle.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(a);
    writer.push(publish(root, top.finish()));
    writer.push(place(a, 100.0, 100.0));
    writer.push(place(b, 10.0, 0.0));
    owner.apply(SURFACE).expect("root -> a -> b");

    let mut writer = owner.writer();
    writer.push(place(a, 400.0, 300.0));
    owner.apply(SURFACE).expect("a move");
    let damage = rects(owner.patch_damage());
    assert_eq!(damage.len(), 2, "{damage:?}");
    assert!(covered(&damage, covering(110.0, 100.0, 150.0, 120.0)));
    assert!(covered(&damage, covering(410.0, 300.0, 450.0, 320.0)));
    assert!(
        !covered(&damage, covering(200.0, 200.0, 201.0, 201.0)),
        "nothing between the two placements"
    );

    // The root's placement offsets the whole scene, as `flatten` draws it.
    let mut writer = owner.writer();
    writer.push(place(root, 50.0, 50.0));
    owner.apply(SURFACE).expect("the root moves");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(410.0, 300.0, 450.0, 320.0)),
        "{damage:?}"
    );
    assert!(
        covered(&damage, covering(460.0, 350.0, 500.0, 370.0)),
        "{damage:?}"
    );
}

/// An effect whose layer changes damages every slot under it, the subtrees
/// they name included, and leaves the entries beside it alone.
#[test]
fn an_effect_chain_change_damages_every_slot_under_it() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (b, c) = (writer.mint_node(), writer.mint_node());
    for (node, owner_id) in [(b, 2), (c, 3)] {
        let version = writer.next_content_version().expect("a version");
        let mut leaf = BoundaryContent::builder();
        leaf.chunk(chunk(
            owner_id,
            version,
            Rect::from_xywh(0.0, 0.0, 30.0, 30.0),
        ));
        writer.push(publish(node, leaf.finish()));
    }
    let beside = writer.next_content_version().expect("a version");
    let beside = chunk(9, beside, Rect::from_xywh(600.0, 500.0, 20.0, 20.0));
    let top = |alpha: f64| {
        let mut top = BoundaryContent::builder();
        top.push_effect(
            EffectLayer::from(OpacityLayer::new(alpha)),
            RenderId::new(1),
            0,
        );
        top.slot(b);
        top.slot(c);
        top.pop_effect();
        top.chunk(Arc::clone(&beside));
        top.finish()
    };
    writer.push(publish(root, top(1.0)));
    writer.push(place(b, 0.0, 0.0));
    writer.push(place(c, 200.0, 0.0));
    owner.apply(SURFACE).expect("an opacity over two slots");

    let mut writer = owner.writer();
    writer.push(publish(root, top(0.5)));
    owner.apply(SURFACE).expect("a fade");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(0.0, 0.0, 30.0, 30.0)),
        "{damage:?}"
    );
    assert!(
        covered(&damage, covering(200.0, 0.0, 230.0, 30.0)),
        "{damage:?}"
    );
    assert!(
        !covered(&damage, covering(600.0, 500.0, 620.0, 520.0)),
        "the chunk beside the effect keeps its pixels: {damage:?}"
    );
}

/// A leader whose boundary moves to another parent moves its follower: the
/// follower is resolved after the operations and damaged under its old and
/// new transform, though its own boundary was not touched.
#[test]
fn a_follower_resolves_after_its_leaders_boundary_moves_parents() {
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (p, q, leader, follower) = (
        writer.mint_node(),
        writer.mint_node(),
        writer.mint_node(),
        writer.mint_node(),
    );
    let mut leading = BoundaryContent::builder();
    leading.push_effect(
        EffectLayer::from(LeaderLayer::new(link, Size::new(10.0, 10.0))),
        RenderId::new(1),
        0,
    );
    writer.push(publish(leader, leading.finish()));
    let version = writer.next_content_version().expect("a version");
    let mut following = BoundaryContent::builder();
    following.push_effect(
        EffectLayer::from(FollowerLayer::new(link)),
        RenderId::new(2),
        0,
    );
    following.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(follower, following.finish()));
    let holding = |child: Option<SceneNodeId>| {
        let mut content = BoundaryContent::builder();
        if let Some(child) = child {
            content.slot(child);
        }
        content.finish()
    };
    writer.push(publish(p, holding(Some(leader))));
    writer.push(publish(q, holding(None)));
    let mut top = BoundaryContent::builder();
    top.slot(p);
    top.slot(q);
    top.slot(follower);
    writer.push(publish(root, top.finish()));
    writer.push(place(p, 100.0, 100.0));
    writer.push(place(q, 500.0, 300.0));
    owner
        .apply(SURFACE)
        .expect("a leader under p, its follower at the root");
    let resolved = owner.followers_resolved();

    let mut writer = owner.writer();
    writer.push(publish(p, holding(None)));
    writer.push(publish(q, holding(Some(leader))));
    owner.apply(SURFACE).expect("the leader moves to q");
    assert!(owner.followers_resolved() > resolved);
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(100.0, 100.0, 120.0, 120.0)),
        "{damage:?}"
    );
    assert!(
        covered(&damage, covering(500.0, 300.0, 520.0, 320.0)),
        "{damage:?}"
    );
}

/// A follower resolves against the leader the scene draws: a leader of the
/// same link in a published node no slot reaches never shadows it, so moving
/// the attached leader moves the follower's footprint.
#[test]
fn an_unattached_leader_never_shadows_the_attached_one() {
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (p, leader, stray, follower) = (
        writer.mint_node(),
        writer.mint_node(),
        writer.mint_node(),
        writer.mint_node(),
    );
    let leading = || {
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(LeaderLayer::new(link, Size::new(10.0, 10.0))),
            RenderId::new(1),
            0,
        );
        content.finish()
    };
    writer.push(publish(leader, leading()));
    let version = writer.next_content_version().expect("a version");
    let mut following = BoundaryContent::builder();
    following.push_effect(
        EffectLayer::from(FollowerLayer::new(link)),
        RenderId::new(2),
        0,
    );
    following.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(follower, following.finish()));
    let mut holding = BoundaryContent::builder();
    holding.slot(leader);
    writer.push(publish(p, holding.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(p);
    top.slot(follower);
    writer.push(publish(root, top.finish()));
    writer.push(place(p, 100.0, 100.0));
    // Indexed after the attached leader, and no slot names it.
    writer.push(publish(stray, leading()));
    owner
        .apply(SURFACE)
        .expect("an attached leader under p and a stray one");

    let mut writer = owner.writer();
    writer.push(place(p, 300.0, 300.0));
    owner.apply(SURFACE).expect("the attached leader moves");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(100.0, 100.0, 120.0, 120.0)),
        "{damage:?}"
    );
    assert!(
        covered(&damage, covering(300.0, 300.0, 320.0, 320.0)),
        "{damage:?}"
    );
}

/// A clip layer that does not clip leaves what it holds outside its shape drawn, so a change
/// there is damaged.
#[test]
fn a_layer_that_clips_nothing_keeps_the_damage_outside_it() {
    let rect = Rect::from_ltrb(10.0, 10.0, 50.0, 50.0);
    for clip in [
        EffectLayer::from(ClipRectLayer::new(rect, Clip::None)),
        EffectLayer::from(ClipRRectLayer::new(
            RRect::from_rect_circular(rect, 4.0),
            Clip::None,
        )),
        EffectLayer::from(ClipPathLayer::new(Path::rectangle(rect), Clip::None)),
        EffectLayer::from(ClipSuperellipseLayer::new(
            RSuperellipse::from_rect_circular(rect, 4.0),
            Clip::None,
        )),
    ] {
        let mut owner = SceneOwner::new();
        let mut draw = |clip: EffectLayer| {
            let mut writer = owner.writer();
            let version = writer.next_content_version().expect("a version");
            let root = writer.current().root();
            let mut content = BoundaryContent::builder();
            content.push_effect(clip, RenderId::new(1), 0);
            content.chunk(chunk(2, version, Rect::from_xywh(200.0, 200.0, 20.0, 20.0)));
            writer.push(publish(root, content.finish()));
            owner.apply(SURFACE).expect("the scene applies");
            rects(owner.patch_damage())
        };
        draw(clip.clone());
        let damage = draw(clip);
        assert!(
            covered(&damage, covering(200.0, 200.0, 220.0, 220.0)),
            "{damage:?}"
        );
    }
}

/// Damage that meets one member of a backdrop group takes the rect over
/// every member: the first member, far from the damage, is redrawn where the
/// group captures. The same filters without a group leave the far one alone,
/// and damage that reaches the near member only through an ungrouped filter
/// it grew over still takes the group.
#[test]
fn damage_under_one_backdrop_group_member_takes_every_member() {
    // (case, grouped, an ungrouped filter between the card and the member)
    for (case, grouped, through) in [
        ("grouped", true, false),
        ("ungrouped", false, false),
        ("grouped, reached through another filter", true, true),
    ] {
        let group = BackdropGroupKey::new();
        let filter = |x: f64, grouped: bool| {
            EffectLayer::from(
                BackdropFilterLayer::new(
                    ImageFilter::blur(FilterLength::new(2.0)),
                    BlendMode::SrcOver,
                    Rect::from_ltrb(x, 10.0, x + 40.0, 50.0),
                )
                .with_group(grouped.then(|| group.clone())),
            )
        };
        let near = if through { 540.0 } else { 490.0 };
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let (first, card) = (writer.mint_node(), writer.mint_node());
        let mut alone = BoundaryContent::builder();
        alone.push_effect(filter(10.0, grouped), RenderId::new(1), 0);
        alone.pop_effect();
        writer.push(publish(first, alone.finish()));
        let version = writer.next_content_version().expect("a version");
        let mut boxed = BoundaryContent::builder();
        boxed.chunk(chunk(2, version, Rect::from_ltrb(500.0, 20.0, 520.0, 40.0)));
        writer.push(publish(card, boxed.finish()));
        let mut top = BoundaryContent::builder();
        top.slot(card);
        top.slot(first);
        if through {
            top.push_effect(filter(490.0, false), RenderId::new(4), 0);
            top.pop_effect();
        }
        top.push_effect(filter(near, grouped), RenderId::new(3), 0);
        top.pop_effect();
        writer.push(publish(root, top.finish()));
        owner.apply(SURFACE).expect("two members and a card");

        let mut writer = owner.writer();
        let version = writer.next_content_version().expect("a version");
        let mut boxed = BoundaryContent::builder();
        boxed.chunk(chunk(2, version, Rect::from_ltrb(500.0, 20.0, 520.0, 40.0)));
        writer.push(publish(card, boxed.finish()));
        owner.apply(SURFACE).expect("the card repaints");
        let damage = rects(owner.patch_damage());
        assert!(
            covered(&damage, covering(near, 10.0, near + 40.0, 50.0)),
            "{case}: the near member: {damage:?}"
        );
        assert_eq!(
            covered(&damage, covering(10.0, 10.0, 50.0, 50.0)),
            grouped,
            "{case}: the far member: {damage:?}"
        );
    }
}

/// A magnifier's bilinear read reaches half a source pixel past its source
/// before the map spreads it: a 10× linear magnifier over 10..20 draws
/// 95..205, and moving it damages all of that.
#[test]
fn a_magnifier_damages_its_sampling_fringe() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let lens = writer.mint_node();
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    content.push_effect(
        EffectLayer::from(ImageFilterLayer::new(
            ImageFilter::try_magnify(Point::new(0.0, 0.0), 10.0).expect("a finite magnifier"),
        )),
        RenderId::new(1),
        0,
    );
    content.chunk(chunk(1, version, Rect::from_ltrb(10.0, 10.0, 20.0, 20.0)));
    writer.push(publish(lens, content.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(lens);
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("a magnifier at the origin");

    let mut writer = owner.writer();
    writer.push(place(lens, 300.0, 0.0));
    owner.apply(SURFACE).expect("the magnifier moves");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(95.0, 95.0, 205.0, 205.0)),
        "{damage:?}"
    );
    assert!(
        covered(&damage, covering(395.0, 95.0, 505.0, 205.0)),
        "{damage:?}"
    );
}

/// A transform filter reads its source in whole device pixels: a box that
/// ends inside one shows there. The 8× bilinear magnifier about x = 98 draws
/// that pixel (96) up to x = 98 − 8 × 0.5 = 94; a nearest scale of 8 across
/// and 2 down draws it up to 98 − 8 = 90. A repaint of the box damages that
/// far, and the cull keeps the node there. A box that ends on a pixel edge
/// shows only as far as its last whole pixel draws (86).
#[test]
fn a_magnifier_reads_a_partly_covered_source_pixel_whole() {
    let magnifier = || ImageFilter::try_magnify(Point::new(98.0, 20.0), 8.0).expect("a magnifier");
    let stretch = || ImageFilter::Transform {
        transform: ImageTransform::try_scale_about(Point::new(98.0, 20.0), 8.0, 2.0)
            .expect("a stretch"),
        sampling: ImageSampling::Nearest,
    };
    let cases = [
        (magnifier(), 96.7, 94.0),
        (magnifier(), 96.1, 94.0),
        (magnifier(), 96.0, 86.0),
        (stretch(), 96.1, 90.0),
    ];
    for (filter, right, shown_to) in cases {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let lens = writer.mint_node();
        let content = |writer: &mut flui_layer::SceneWriter<'_>| {
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            content.push_effect(
                EffectLayer::from(ImageFilterLayer::new(filter.clone())),
                RenderId::new(1),
                0,
            );
            content.chunk(chunk(2, version, Rect::from_ltrb(70.0, 4.0, right, 28.0)));
            content.pop_effect();
            content.finish()
        };
        let first = content(&mut writer);
        writer.push(publish(lens, first));
        let mut top = BoundaryContent::builder();
        top.slot(lens);
        writer.push(publish(root, top.finish()));
        owner.apply(SURFACE).expect("a magnified box");

        let mut writer = owner.writer();
        let next = content(&mut writer);
        writer.push(publish(lens, next));
        owner.apply(SURFACE).expect("the box repaints");
        let damage = rects(owner.patch_damage());
        // A damage rect is whole pixels: the last shown pixel, [shown_to - 1,
        // shown_to), is damaged when a rect on its row reaches `shown_to`.
        assert!(
            damage.iter().any(|rect| rect.top() <= 20
                && rect.bottom() >= 21
                && f64::from(rect.left()) <= shown_to - 1.0
                && f64::from(rect.right()) >= shown_to),
            "a box to {right}: the repaint damages its last shown pixel: {damage:?}"
        );
        assert!(
            subtree_meets(
                owner.current(),
                Rect::from_ltrb(shown_to - 1.0, 20.0, shown_to, 21.0),
                lens
            ),
            "a box to {right}: the cull keeps the node where its last pixel shows"
        );
    }
}

/// Footprints count follower nesting as the renderer does: the follower
/// that draws resolves at depth 0, so a chain of seventeen followers, each
/// leader after the first inside the follower before it, still draws, and
/// moving the first leader damages it.
#[test]
fn a_follower_at_the_nesting_limit_damages_what_it_draws() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (p, anchor) = (writer.mint_node(), writer.mint_node());
    let links: Vec<LayerLink> = (0..17).map(|_| LayerLink::new()).collect();
    let leader = |link: LayerLink| EffectLayer::from(LeaderLayer::new(link, Size::new(10.0, 10.0)));
    let mut first = BoundaryContent::builder();
    first.push_effect(leader(links[0]), RenderId::new(1), 0);
    writer.push(publish(anchor, first.finish()));
    let mut holding = BoundaryContent::builder();
    holding.slot(anchor);
    writer.push(publish(p, holding.finish()));
    let version = writer.next_content_version().expect("a version");
    let mut top = BoundaryContent::builder();
    top.slot(p);
    for (ordinal, pair) in (0_u32..).step_by(2).zip(links.windows(2)) {
        top.push_effect(
            EffectLayer::from(FollowerLayer::new(pair[0])),
            RenderId::new(2),
            ordinal,
        );
        top.push_effect(leader(pair[1]), RenderId::new(2), ordinal + 1);
        top.pop_effect();
        top.pop_effect();
    }
    top.push_effect(
        EffectLayer::from(FollowerLayer::new(links[16])),
        RenderId::new(2),
        100,
    );
    top.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    top.pop_effect();
    writer.push(publish(root, top.finish()));
    writer.push(place(p, 100.0, 100.0));
    owner
        .apply(SURFACE)
        .expect("seventeen followers chained through their leaders");

    let mut writer = owner.writer();
    writer.push(place(p, 300.0, 300.0));
    owner.apply(SURFACE).expect("the first leader moves");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(100.0, 100.0, 120.0, 120.0)),
        "{damage:?}"
    );
    assert!(
        covered(&damage, covering(300.0, 300.0, 320.0, 320.0)),
        "{damage:?}"
    );
}

/// A clip on the leader's branch hides a follower under `LeaderClip::Hide`
/// without changing its transform: the follower's footprint is damaged.
#[test]
fn a_clip_on_the_leaders_branch_that_hides_its_follower_damages_it() {
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (p, leader, follower) = (writer.mint_node(), writer.mint_node(), writer.mint_node());
    let mut leading = BoundaryContent::builder();
    leading.push_effect(
        EffectLayer::from(LeaderLayer::new(link, Size::new(10.0, 10.0))),
        RenderId::new(1),
        0,
    );
    writer.push(publish(leader, leading.finish()));
    let version = writer.next_content_version().expect("a version");
    let mut following = BoundaryContent::builder();
    following.push_effect(
        EffectLayer::from(FollowerLayer::new(link).with_leader_clip(LeaderClip::Hide)),
        RenderId::new(2),
        0,
    );
    following.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(follower, following.finish()));
    let clipped = |clip: Rect<f64>| {
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(ClipRectLayer::new(clip, Clip::HardEdge)),
            RenderId::new(3),
            0,
        );
        content.slot(leader);
        content.finish()
    };
    writer.push(publish(p, clipped(Rect::from_xywh(0.0, 0.0, 50.0, 50.0))));
    let mut top = BoundaryContent::builder();
    top.slot(p);
    top.slot(follower);
    writer.push(publish(root, top.finish()));
    writer.push(place(p, 100.0, 100.0));
    owner
        .apply(SURFACE)
        .expect("a leader inside a clip, its follower at the root");

    let mut writer = owner.writer();
    writer.push(publish(
        p,
        clipped(Rect::from_xywh(200.0, 200.0, 50.0, 50.0)),
    ));
    owner
        .apply(SURFACE)
        .expect("the clip moves off the leader's anchor");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(100.0, 100.0, 120.0, 120.0)),
        "the hidden follower's pixels: {damage:?}"
    );
}

/// An effect that turns moves no follower that stands beside it in the content, though it hides
/// with its leader's clips and the patch names the boundary of both; a clip replaced over the
/// leader hides it, and only then is the place it stood in damaged. As much with every follower
/// resolved as with those passed over.
#[test]
fn an_effect_replaced_beside_followers_moves_none() {
    // A child boundary in the effect may hold a follower or a leader, so the followers are then
    // passed over one by one.
    for (unshared, holds_slot) in [(false, false), (false, true), (true, false), (true, true)] {
        let link = LayerLink::new();
        let mut owner = SceneOwner::new();
        if unshared {
            owner.force_unshared_damage();
        }
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let turned = |by: f64| EffectLayer::from(TransformLayer::moving(Matrix4::rotation_z(by)));
        let clipped = |left: f64| {
            EffectLayer::from(ClipRectLayer::new(
                Rect::from_xywh(left, 0.0, 50.0, 50.0),
                Clip::HardEdge,
            ))
        };
        let square = Rect::from_xywh(0.0, 0.0, 20.0, 20.0);
        let mut content = BoundaryContent::builder();
        let turning = content.push_effect(turned(0.0), RenderId::new(1), 0);
        content.chunk(chunk(1, version, Rect::from_xywh(300.0, 0.0, 20.0, 20.0)));
        if holds_slot {
            let node = writer.mint_node();
            let mut held = BoundaryContent::builder();
            held.chunk(chunk(5, version, Rect::from_xywh(330.0, 0.0, 20.0, 20.0)));
            writer.push(publish(node, held.finish()));
            content.slot(node);
        }
        content.pop_effect();
        let clip = content.push_effect(clipped(0.0), RenderId::new(2), 0);
        let leader = LeaderLayer::new(link, Size::new(10.0, 10.0));
        content.push_effect(leader, RenderId::new(3), 0);
        content.pop_effect();
        content.pop_effect();
        content.push_effect(
            FollowerLayer::new(link).with_leader_clip(LeaderClip::Hide),
            RenderId::new(4),
            0,
        );
        content.chunk(chunk(4, version, square));
        content.pop_effect();
        let content = Arc::new(content.finish());
        let shown = |content: &Arc<BoundaryContent>| SceneOp::Publish {
            node: root,
            content: Arc::clone(content),
        };
        writer.push(shown(&content));
        owner.apply(SURFACE).expect("a pair and a spinner");
        let follower = covering(0.0, 0.0, 20.0, 20.0);

        let resolved = owner.followers_resolved();
        let mut writer = owner.writer();
        let content = writer
            .with_effects(&content, [(turning, turned(0.5))])
            .expect("the turn");
        writer.push(shown(&content));
        owner.apply(SURFACE).expect("the spinner turns");
        let damage = rects(owner.patch_damage());
        assert!(
            !damage
                .iter()
                .any(|rect| rect.left() < 20 && rect.top() < 20),
            "nothing over the follower or its leader changed: {damage:?}"
        );
        assert!(owner.moved_followers().is_empty());
        if !unshared {
            assert_eq!(owner.followers_resolved(), resolved, "passed over");
        }

        let mut writer = owner.writer();
        let content = writer
            .with_effects(&content, [(clip, clipped(100.0))])
            .expect("the clip");
        writer.push(shown(&content));
        owner.apply(SURFACE).expect("the clip leaves the leader");
        let damage = rects(owner.patch_damage());
        assert!(covered(&damage, follower), "it is hidden: {damage:?}");
        assert!(!owner.moved_followers().is_empty());
    }
}

/// An effect that turns over a child boundary moves the follower of a leader in there, though its
/// own content holds neither of the two.
#[test]
fn an_effect_replaced_over_a_nested_leader_moves_its_follower() {
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (led, following) = (writer.mint_node(), writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    let leader = LeaderLayer::new(link, Size::new(10.0, 10.0));
    content.push_effect(leader, RenderId::new(1), 0);
    writer.push(publish(led, content.finish()));
    let mut content = BoundaryContent::builder();
    content.push_effect(FollowerLayer::new(link), RenderId::new(2), 0);
    content.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(following, content.finish()));
    let moved =
        |x: f64| EffectLayer::from(TransformLayer::moving(Matrix4::translation(x, 0.0, 0.0)));
    let mut content = BoundaryContent::builder();
    let over = content.push_effect(moved(0.0), RenderId::new(3), 0);
    content.slot(led);
    content.pop_effect();
    content.slot(following);
    let content = Arc::new(content.finish());
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::clone(&content),
    });
    owner.apply(SURFACE).expect("a leader in a boundary");

    let mut writer = owner.writer();
    let content = writer
        .with_effects(&content, [(over, moved(100.0))])
        .expect("the move");
    writer.push(SceneOp::Publish {
        node: root,
        content,
    });
    owner.apply(SURFACE).expect("the leader's boundary moves");
    let damage = rects(owner.patch_damage());
    for at in [
        covering(0.0, 0.0, 20.0, 20.0),
        covering(100.0, 0.0, 120.0, 20.0),
    ] {
        assert!(covered(&damage, at), "{at:?} in {damage:?}");
    }
    assert!(!owner.moved_followers().is_empty());
}

/// A pair in one boundary stands the same against each other whatever holds the boundary, but
/// shows on the surface only while the root reaches it: a patch that slots the boundary, or leaves
/// it out, moves its follower.
#[test]
fn a_boundary_slotted_or_left_out_moves_its_followers() {
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let pair = writer.mint_node();
    let mut content = BoundaryContent::builder();
    let leader = LeaderLayer::new(link, Size::new(10.0, 10.0));
    content.push_effect(leader, RenderId::new(1), 0);
    content.pop_effect();
    let entry = content.push_effect(FollowerLayer::new(link), RenderId::new(2), 0);
    writer.push(publish(pair, content.finish()));
    writer.push(publish(root, BoundaryContent::builder().finish()));
    owner.apply(SURFACE).expect("a pair no slot reaches");

    let follower = EntryAddress { node: pair, entry };
    for slotted in [true, false] {
        let mut top = BoundaryContent::builder();
        if slotted {
            top.slot(pair);
        }
        owner.writer().push(publish(root, top.finish()));
        owner.apply(SURFACE).expect("the root is recorded anew");
        let shown = owner.current().follower_transform(follower).is_some();
        assert_eq!(
            (shown, owner.moved_followers().holds(follower)),
            (slotted, true),
            "slotted: {slotted}"
        );
    }
}

/// A follower that starts to hide with its leader's clip, nothing over the leader changed, takes
/// with it one that stands by a leader in its subtree, and brings it back when it hides no more:
/// each time the second one has moved, and the place it stood in or comes to is damaged.
#[test]
fn a_follower_that_starts_to_hide_moves_the_followers_of_what_it_holds() {
    let (outer, inner) = (LayerLink::new(), LayerLink::new());
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (led, relay, following) = (writer.mint_node(), writer.mint_node(), writer.mint_node());
    let mut content = BoundaryContent::builder();
    let away = Rect::from_xywh(200.0, 200.0, 50.0, 50.0);
    let clip = EffectLayer::from(ClipRectLayer::new(away, Clip::HardEdge));
    content.push_effect(clip, RenderId::new(1), 0);
    let leader = LeaderLayer::new(outer, Size::new(10.0, 10.0));
    content.push_effect(leader, RenderId::new(2), 0);
    writer.push(publish(led, content.finish()));
    let holding = |clip: LeaderClip| {
        let mut content = BoundaryContent::builder();
        let follower = FollowerLayer::new(outer).with_leader_clip(clip);
        content.push_effect(follower, RenderId::new(3), 0);
        let leader = LeaderLayer::new(inner, Size::new(10.0, 10.0));
        content.push_effect(leader, RenderId::new(4), 0);
        content.finish()
    };
    writer.push(publish(relay, holding(LeaderClip::Escape)));
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    let entry = content.push_effect(FollowerLayer::new(inner), RenderId::new(5), 0);
    content.chunk(chunk(5, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(following, content.finish()));
    let mut top = BoundaryContent::builder();
    for node in [led, relay, following] {
        top.slot(node);
    }
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("a follower of a follower");

    let last = EntryAddress {
        node: following,
        entry,
    };
    for (clip, shown) in [(LeaderClip::Hide, false), (LeaderClip::Escape, true)] {
        let since = owner.current().id();
        owner.writer().push(publish(relay, holding(clip)));
        owner.apply(SURFACE).expect("the first is recorded anew");
        assert_eq!(owner.moved_followers().since(), Some(since));
        assert_eq!(
            (
                owner.current().follower_transform(last).is_some(),
                owner.moved_followers().holds(last)
            ),
            (shown, true),
            "{clip:?}"
        );
        let damage = rects(owner.patch_damage());
        assert!(
            covered(&damage, covering(0.0, 0.0, 20.0, 20.0)),
            "{clip:?}: {damage:?}"
        );
    }
    drop(owner.renew(flui_layer::ResyncReason::Rebuilt));
    let moved = owner.moved_followers();
    assert_eq!((moved.since(), moved.is_empty()), (None, true), "a renewal");
}

/// A follower its leader's clip hides is drawn nowhere, but its boundary's bound holds it where it
/// would stand: the bound follows the leader all the same.
#[test]
fn a_hidden_follower_moves_the_bound_that_holds_it() {
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (led, following) = (writer.mint_node(), writer.mint_node());
    let mut content = BoundaryContent::builder();
    let away = Rect::from_xywh(700.0, 500.0, 50.0, 50.0);
    let clip = EffectLayer::from(ClipRectLayer::new(away, Clip::HardEdge));
    content.push_effect(clip, RenderId::new(1), 0);
    let leader = LeaderLayer::new(link, Size::new(10.0, 10.0));
    content.push_effect(leader, RenderId::new(2), 0);
    writer.push(publish(led, content.finish()));
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    let follower = FollowerLayer::new(link).with_leader_clip(LeaderClip::Hide);
    let entry = content.push_effect(follower, RenderId::new(3), 0);
    content.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(following, content.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(led);
    top.slot(following);
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("a hidden follower");
    let bounds = |owner: &SceneOwner| {
        let at = EntryAddress {
            node: following,
            entry,
        };
        assert_eq!(owner.current().follower_transform(at), None, "hidden");
        let node = owner.current().node(following).expect("its boundary");
        node.subtree_bounds()
    };
    let before = bounds(&owner);
    owner.writer().push(place(led, 100.0, 0.0));
    owner.apply(SURFACE).expect("the leader moves");
    assert_ne!(bounds(&owner), before);
}

/// A follower under `LeaderClip::Hide` that a clip on its leader's branch
/// hides takes with it the leader inside it, and so another follower that
/// escapes clips: the second follower's footprint is damaged, though only
/// the first one's leader branch changed.
#[test]
fn a_hidden_follower_hides_the_followers_of_the_leader_inside_it() {
    let (outer, inner) = (LayerLink::new(), LayerLink::new());
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (p, leader, hiding, escaping) = (
        writer.mint_node(),
        writer.mint_node(),
        writer.mint_node(),
        writer.mint_node(),
    );
    let mut leading = BoundaryContent::builder();
    leading.push_effect(
        EffectLayer::from(LeaderLayer::new(outer, Size::new(10.0, 10.0))),
        RenderId::new(1),
        0,
    );
    writer.push(publish(leader, leading.finish()));
    let mut relay = BoundaryContent::builder();
    relay.push_effect(
        EffectLayer::from(FollowerLayer::new(outer).with_leader_clip(LeaderClip::Hide)),
        RenderId::new(2),
        0,
    );
    relay.push_effect(
        EffectLayer::from(LeaderLayer::new(inner, Size::new(10.0, 10.0))),
        RenderId::new(2),
        1,
    );
    writer.push(publish(hiding, relay.finish()));
    let version = writer.next_content_version().expect("a version");
    let mut following = BoundaryContent::builder();
    following.push_effect(
        EffectLayer::from(FollowerLayer::new(inner)),
        RenderId::new(3),
        0,
    );
    following.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(escaping, following.finish()));
    let clipped = |clip: Rect<f64>| {
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(ClipRectLayer::new(clip, Clip::HardEdge)),
            RenderId::new(4),
            0,
        );
        content.slot(leader);
        content.finish()
    };
    writer.push(publish(p, clipped(Rect::from_xywh(0.0, 0.0, 50.0, 50.0))));
    let mut top = BoundaryContent::builder();
    top.slot(p);
    top.slot(hiding);
    top.slot(escaping);
    writer.push(publish(root, top.finish()));
    writer.push(place(p, 100.0, 100.0));
    owner
        .apply(SURFACE)
        .expect("a follower that hides, holding the leader of one that escapes");

    let mut writer = owner.writer();
    writer.push(publish(
        p,
        clipped(Rect::from_xywh(200.0, 200.0, 50.0, 50.0)),
    ));
    owner
        .apply(SURFACE)
        .expect("the clip moves off the first leader's anchor");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(100.0, 100.0, 120.0, 120.0)),
        "the escaping follower's pixels: {damage:?}"
    );
}

/// A filter under a shrinking ancestor spreads by its kernel shrunk with the
/// content (ADR-0447 §5): a move of its boundary damages where that kernel
/// lands on the surface, even when the shrunk content itself lies off it, and
/// nothing when the kernel does not reach the surface either.
#[test]
fn a_filter_under_a_shrinking_ancestor_damages_its_shrunk_kernel() {
    for (radius, reaches) in [(2_000.0, true), (500.0, false)] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let filtered = writer.mint_node();
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(ImageFilterLayer::new(ImageFilter::dilate(
                FilterLength::new(radius),
            ))),
            RenderId::new(1),
            0,
        );
        content.chunk(chunk(1, version, Rect::from_xywh(0.0, 0.0, 100.0, 100.0)));
        writer.push(publish(filtered, content.finish()));
        let mut top = BoundaryContent::builder();
        top.push_effect(
            EffectLayer::from(TransformLayer::at_rest(
                Matrix4::translation(-10.0, 100.0, 0.0) * Matrix4::scaling(0.01, 0.01, 1.0),
            )),
            RenderId::new(2),
            0,
        );
        top.slot(filtered);
        writer.push(publish(root, top.finish()));
        owner
            .apply(SURFACE)
            .expect("a dilated boundary under a shrink");

        let mut writer = owner.writer();
        writer.push(place(filtered, 10.0, 0.0));
        owner.apply(SURFACE).expect("the boundary moves");
        if reaches {
            let damage = rects(owner.patch_damage());
            assert!(
                covered(&damage, covering(0.0, 90.0, 8.0, 110.0)),
                "the kernel's on-surface pixels: {damage:?}"
            );
        } else {
            assert_eq!(
                owner.patch_damage(),
                DamageRegion::Unchanged,
                "a radius of {radius} ends 4 pixels short of the surface"
            );
        }
    }
}

/// A boundary of thirty thousand nested effects publishes and moves on a
/// thread of 256 KiB of stack: its footprint folds the chain without
/// recursion.
#[test]
fn a_deep_effect_chain_applies_without_recursion() {
    const DEPTH: u32 = 30_000;
    std::thread::Builder::new()
        .stack_size(256 * 1024)
        .spawn(|| {
            let mut owner = SceneOwner::new();
            let mut writer = owner.writer();
            let root = writer.current().root();
            let deep = writer.mint_node();
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            for ordinal in 0..DEPTH {
                content.push_effect(
                    EffectLayer::from(OffsetLayer::new(Offset::new(0.001, 0.0))),
                    RenderId::new(1),
                    ordinal,
                );
            }
            content.chunk(chunk(1, version, Rect::from_ltrb(0.0, 0.0, 10.0, 10.0)));
            writer.push(publish(deep, content.finish()));
            let mut top = BoundaryContent::builder();
            top.slot(deep);
            writer.push(publish(root, top.finish()));
            owner.apply(SURFACE).expect("a deep chain");

            let mut writer = owner.writer();
            writer.push(place(deep, 50.0, 0.0));
            owner.apply(SURFACE).expect("the deep boundary moves");
            let damage = rects(owner.patch_damage());
            assert!(
                covered(&damage, covering(30.0, 0.0, 40.0, 10.0)),
                "the chain's offsets carried: {damage:?}"
            );
            assert!(
                covered(&damage, covering(80.0, 0.0, 90.0, 10.0)),
                "and the placement: {damage:?}"
            );
        })
        .expect("a test thread")
        .join()
        .expect("no stack overflow");
}

/// A clip around a filter under a shrinking effect bounds what the filter's
/// kernel draws there, not the shrunk content alone: moving the boundary
/// damages the clipped dilation.
#[test]
fn a_clip_over_a_shrunk_filter_keeps_its_kernel() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let filtered = writer.mint_node();
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    content.push_effect(
        EffectLayer::from(ClipRectLayer::new(
            Rect::from_ltrb(80.0, 80.0, 90.0, 90.0),
            Clip::HardEdge,
        )),
        RenderId::new(1),
        0,
    );
    content.push_effect(
        EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(0.01, 0.01, 1.0))),
        RenderId::new(1),
        1,
    );
    content.push_effect(
        EffectLayer::from(ImageFilterLayer::new(ImageFilter::dilate(
            FilterLength::new(2_000.0),
        ))),
        RenderId::new(1),
        2,
    );
    content.chunk(chunk(
        1,
        version,
        Rect::from_ltrb(10_000.0, 10_000.0, 10_100.0, 10_100.0),
    ));
    writer.push(publish(filtered, content.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(filtered);
    writer.push(publish(root, top.finish()));
    owner
        .apply(SURFACE)
        .expect("a dilation clipped under a shrink");

    let mut writer = owner.writer();
    writer.push(place(filtered, 5.0, 0.0));
    owner.apply(SURFACE).expect("the boundary moves");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(80.0, 80.0, 95.0, 90.0)),
        "the clipped dilation at both placements: {damage:?}"
    );
}

/// The same clip over a shrunk filter when the filter arrives in a slotted
/// child: growing the parent's bounds keeps its kernel through the
/// clip, so moving the parent damages the clipped dilation.
#[test]
fn a_clip_over_a_shrunk_slotted_filter_keeps_its_kernel() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (parent, child) = (writer.mint_node(), writer.mint_node());
    writer.push(publish(child, BoundaryContent::builder().finish()));
    let mut clipped = BoundaryContent::builder();
    clipped.push_effect(
        EffectLayer::from(ClipRectLayer::new(
            Rect::from_ltrb(80.0, 80.0, 90.0, 90.0),
            Clip::HardEdge,
        )),
        RenderId::new(1),
        0,
    );
    clipped.push_effect(
        EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(0.01, 0.01, 1.0))),
        RenderId::new(1),
        1,
    );
    clipped.slot(child);
    writer.push(publish(parent, clipped.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(parent);
    writer.push(publish(root, top.finish()));
    owner
        .apply(SURFACE)
        .expect("an empty child under a clip and a shrink");

    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let mut filtered = BoundaryContent::builder();
    filtered.push_effect(
        EffectLayer::from(ImageFilterLayer::new(ImageFilter::dilate(
            FilterLength::new(2_000.0),
        ))),
        RenderId::new(2),
        0,
    );
    filtered.chunk(chunk(
        2,
        version,
        Rect::from_ltrb(10_000.0, 10_000.0, 10_100.0, 10_100.0),
    ));
    writer.push(publish(child, filtered.finish()));
    owner.apply(SURFACE).expect("the child takes a dilation");

    let mut writer = owner.writer();
    writer.push(place(parent, 5.0, 0.0));
    owner.apply(SURFACE).expect("the parent moves");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(80.0, 80.0, 95.0, 90.0)),
        "the clipped dilation at both placements: {damage:?}"
    );
}

/// A filtered boundary's filter inputs are read only once the damage meets
/// it, and then in one fold of its content: fifty nested blurs over two
/// hundred chunks cost one visit of each filter when a node far away
/// moves, never a pass over the chunks, and each version's entries once
/// when a chunk under them changes. A blur of 1 reaches 6 pixels, so the fifty
/// reach 300 of the 490 between the chunks and the far node.
#[test]
fn filter_inputs_are_read_once_the_damage_reaches_them() {
    const FILTERS: u32 = 50;
    const CHUNKS: u32 = 200;
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (filtered, mover) = (writer.mint_node(), writer.mint_node());
    let blurred = |writer: &mut flui_layer::SceneWriter<'_>, changed: f64| {
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        for ordinal in 0..FILTERS {
            content.push_effect(
                EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                    1.0,
                )))),
                RenderId::new(1),
                ordinal,
            );
        }
        for index in 0..CHUNKS {
            let height = if index == 0 { changed } else { 10.0 };
            content.chunk(chunk(
                1,
                version,
                Rect::from_xywh(500.0, f64::from(index), 10.0, height),
            ));
        }
        content.finish()
    };
    let content = blurred(&mut writer, 10.0);
    writer.push(publish(filtered, content));
    let version = writer.next_content_version().expect("a version");
    let mut far = BoundaryContent::builder();
    far.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
    writer.push(publish(mover, far.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(filtered);
    top.slot(mover);
    writer.push(publish(root, top.finish()));
    owner
        .apply(SURFACE)
        .expect("nested blurs and a node far from them");

    let reads = owner.filter_input_reads();
    let mut writer = owner.writer();
    writer.push(place(mover, 0.0, 20.0));
    owner.apply(SURFACE).expect("the far node moves");
    let missed = owner.filter_input_reads() - reads;
    assert_eq!(
        missed,
        2 * u64::from(FILTERS),
        "damage that misses them visits each version's filters, not its chunks"
    );

    let mut writer = owner.writer();
    let content = blurred(&mut writer, 12.0);
    writer.push(publish(filtered, content));
    owner.apply(SURFACE).expect("a chunk under the blurs grows");
    assert_eq!(
        owner.filter_input_reads() - reads - missed,
        2 * u64::from(FILTERS) + 2 * u64::from(FILTERS + CHUNKS),
        "each version's filters, then one fold of each version"
    );

    let mut writer = owner.writer();
    writer.push(place(mover, 480.0, 100.0));
    owner
        .apply(SURFACE)
        .expect("the far node moves into what the blurs spread to");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(500.0, 0.0, 510.0, 209.0)),
        "the damage takes the chunks the blurs under it read: {damage:?}"
    );
}

/// Followers pair across a patch in one pass over a republished boundary's
/// links and none over a kept one: two thousand sibling followers read
/// nothing when another node moves, and each side's links once when their
/// boundary is republished.
#[test]
fn sibling_followers_pair_in_one_pass_over_their_links() {
    const FOLLOWERS: u32 = 2_000;
    let links: Vec<LayerLink> = (0..4).map(|_| LayerLink::new()).collect();
    let crowd = |extra: u32| {
        let mut content = BoundaryContent::builder();
        for ordinal in 0..FOLLOWERS + extra {
            let link = links[usize::try_from(ordinal).expect("a small index") % links.len()];
            content.push_effect(
                EffectLayer::from(FollowerLayer::new(link)),
                RenderId::new(1),
                ordinal,
            );
            content.pop_effect();
        }
        content.finish()
    };
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (crowded, mover) = (writer.mint_node(), writer.mint_node());
    writer.push(publish(crowded, crowd(0)));
    writer.push(publish(mover, BoundaryContent::builder().finish()));
    let mut top = BoundaryContent::builder();
    top.slot(crowded);
    top.slot(mover);
    writer.push(publish(root, top.finish()));
    owner
        .apply(SURFACE)
        .expect("two thousand sibling followers");

    let reads = owner.follower_pairing_reads();
    let mut writer = owner.writer();
    writer.push(place(mover, 5.0, 5.0));
    owner.apply(SURFACE).expect("another node moves");
    assert_eq!(owner.follower_pairing_reads(), reads, "a kept boundary");

    let mut writer = owner.writer();
    writer.push(publish(crowded, crowd(1)));
    owner.apply(SURFACE).expect("one follower more");
    assert_eq!(
        owner.follower_pairing_reads() - reads,
        u64::from(2 * FOLLOWERS + 1),
        "each side's links once"
    );
}

/// A follower whose leader leaves the scene is drawn where it stands alone, or
/// nowhere: the patch that republishes the leader's boundary without it names
/// no node over the follower, and still damages the place it leaves.
#[test]
fn a_follower_whose_leader_leaves_damages_both_places() {
    for shown in [true, false] {
        let link = LayerLink::new();
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let (leader, follower) = (writer.mint_node(), writer.mint_node());
        let version = writer.next_content_version().expect("a version");
        let mut leading = BoundaryContent::builder();
        leading.push_effect(
            EffectLayer::from(LeaderLayer::new(link, Size::new(10.0, 10.0))),
            RenderId::new(1),
            0,
        );
        writer.push(publish(leader, leading.finish()));
        let mut following = BoundaryContent::builder();
        following.push_effect(
            EffectLayer::from(FollowerLayer::new(link).with_show_when_unlinked(shown)),
            RenderId::new(2),
            0,
        );
        following.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
        writer.push(publish(follower, following.finish()));
        let mut top = BoundaryContent::builder();
        top.slot(leader);
        top.slot(follower);
        writer.push(publish(root, top.finish()));
        writer.push(place(leader, 100.0, 100.0));
        writer.push(place(follower, 300.0, 300.0));
        owner.apply(SURFACE).expect("a follower by its leader");

        let mut writer = owner.writer();
        writer.push(publish(leader, BoundaryContent::builder().finish()));
        owner.apply(SURFACE).expect("the leader leaves");
        let damage = rects(owner.patch_damage());
        assert!(
            covered(&damage, covering(100.0, 100.0, 120.0, 120.0)),
            "shown {shown}: the place it leaves: {damage:?}"
        );
        assert_eq!(
            covered(&damage, covering(300.0, 300.0, 320.0, 320.0)),
            shown,
            "its own place: {damage:?}"
        );
    }
}

/// A patch off the chain of every follower and of its leader resolves none of
/// them, a thousand in one boundary or not; one that moves the boundary the
/// leaders stand in resolves each and damages where it came from and went.
#[test]
fn a_patch_off_every_chain_resolves_no_follower() {
    const PAIRS: u32 = 1_000;
    let links: Vec<LayerLink> = (0..PAIRS).map(|_| LayerLink::new()).collect();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (leaders, followers, turning) =
        (writer.mint_node(), writer.mint_node(), writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    let mut led = BoundaryContent::builder();
    let mut following = BoundaryContent::builder();
    for (ordinal, &link) in (0..PAIRS).zip(&links) {
        let leader = LeaderLayer::new(link, Size::new(10.0, 10.0));
        led.push_effect(EffectLayer::from(leader), RenderId::new(1), ordinal);
        led.pop_effect();
        let follower = EffectLayer::from(FollowerLayer::new(link));
        following.push_effect(follower, RenderId::new(2), ordinal);
        following.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
        following.pop_effect();
    }
    let turned = |by: f64| {
        let mut content = BoundaryContent::builder();
        let turn = TransformLayer::moving(Matrix4::rotation_z(by));
        content.push_effect(EffectLayer::from(turn), RenderId::new(3), 0);
        content.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
        content.pop_effect();
        content.finish()
    };
    writer.push(publish(leaders, led.finish()));
    writer.push(publish(followers, following.finish()));
    writer.push(publish(turning, turned(0.0)));
    let mut top = BoundaryContent::builder();
    for child in [leaders, turning, followers] {
        top.slot(child);
    }
    writer.push(publish(root, top.finish()));
    writer.push(place(turning, 300.0, 300.0));
    owner
        .apply(SURFACE)
        .expect("a thousand pairs and a spinner");

    let resolved = owner.followers_resolved();
    let mut writer = owner.writer();
    writer.push(publish(turning, turned(0.5)));
    owner.apply(SURFACE).expect("the spinner turns");
    let turned = rects(owner.patch_damage());
    assert!(
        covered(&turned, covering(300.0, 300.0, 305.0, 305.0)),
        "{turned:?}"
    );
    assert_eq!(owner.followers_resolved(), resolved, "off every chain");

    let mut writer = owner.writer();
    writer.push(place(leaders, 100.0, 100.0));
    owner.apply(SURFACE).expect("the leaders move");
    assert!(owner.followers_resolved() - resolved >= u64::from(PAIRS));
    let damage = rects(owner.patch_damage());
    for at in [
        covering(0.0, 0.0, 20.0, 20.0),
        covering(100.0, 100.0, 120.0, 120.0),
    ] {
        assert!(covered(&damage, at), "{at:?} in {damage:?}");
    }
}

/// Filters spread by the sum of the kernels along a chain and the maximum
/// across siblings, a magnifier scaling what it takes: each stack, inside a
/// boundary under a 0.01 scale over 10 000..10 100, draws over the device
/// span given, and moving the boundary by one device pixel damages both
/// ends of it.
#[test]
fn nested_filter_kernels_add_along_the_chain() {
    let dilate = || ImageFilter::dilate(FilterLength::new(2_000.0));
    let blur = || ImageFilter::blur(FilterLength::new(500.0));
    let magnify = || {
        ImageFilter::try_magnify(Point::new(10_050.0, 10_050.0), 2.0).expect("a finite magnifier")
    };
    // Outermost first; the renderer's span: a dilate grows 20 px, a blur of
    // sigma 5 grows its reach of 2 x 8 + 3 = 19 px, a 2x magnifier about the
    // centre doubles what it takes, half a source pixel of read and one of
    // rounding included. Three deep, so that the outermost filter's own
    // closure, which sees its input's kernel, does not stand in for the sum.
    let stacks: [(&str, Vec<ImageFilter>, (f64, f64)); 4] = [
        (
            "three dilates",
            vec![dilate(), dilate(), dilate()],
            (40.0, 161.0),
        ),
        (
            "dilate over two blurs",
            vec![dilate(), blur(), blur()],
            (42.0, 159.0),
        ),
        ("three blurs", vec![blur(), blur(), blur()], (43.0, 158.0)),
        (
            "two dilates over a magnifier over a dilate",
            vec![dilate(), dilate(), magnify(), dilate()],
            (18.0, 183.0),
        ),
    ];
    for (name, filters, (left, right)) in stacks {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let filtered = writer.mint_node();
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        for (ordinal, filter) in (0_u32..).zip(filters) {
            content.push_effect(
                EffectLayer::from(ImageFilterLayer::new(filter)),
                RenderId::new(1),
                ordinal,
            );
        }
        content.chunk(chunk(
            1,
            version,
            Rect::from_ltrb(10_000.0, 10_000.0, 10_100.0, 10_100.0),
        ));
        writer.push(publish(filtered, content.finish()));
        let mut top = BoundaryContent::builder();
        top.push_effect(
            EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(0.01, 0.01, 1.0))),
            RenderId::new(2),
            0,
        );
        top.slot(filtered);
        writer.push(publish(root, top.finish()));
        owner.apply(SURFACE).expect("a filter stack under a shrink");

        let mut writer = owner.writer();
        writer.push(place(filtered, 100.0, 0.0));
        owner.apply(SURFACE).expect("the boundary moves");
        let damage = rects(owner.patch_damage());
        assert!(
            covered(&damage, covering(left, 100.0, left + 1.0, 101.0)),
            "{name}: the old left end {left}: {damage:?}"
        );
        assert!(
            covered(&damage, covering(right, 100.0, right + 1.0, 101.0)),
            "{name}: the new right end {right}: {damage:?}"
        );
    }
}

/// Resolving nested followers costs their chains below the lowest common
/// ancestor: twelve followers, each with its leader beside it inside the one
/// before, resolve at most once in each version (24 resolutions), whether or not they hide with their
/// leader's clips, where both chains taken from the surface resolve every enclosing follower again
/// (531 440).
#[test]
fn nested_followers_resolve_below_their_common_ancestor() {
    for clip in [LeaderClip::Escape, LeaderClip::Hide] {
        nested_followers_resolve_once(clip);
    }
}

fn nested_followers_resolve_once(clip: LeaderClip) {
    const LEVELS: usize = 12;
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mover = writer.mint_node();
    let version = writer.next_content_version().expect("a version");
    writer.push(publish(mover, BoundaryContent::builder().finish()));
    let mut top = BoundaryContent::builder();
    top.slot(mover);
    for level in 0..LEVELS {
        let link = LayerLink::new();
        let ordinal = u32::try_from(2 * level).expect("a small level");
        top.push_effect(
            EffectLayer::from(LeaderLayer::with_offset(
                link,
                Size::new(10.0, 10.0),
                Offset::new(1.0, 1.0),
            )),
            RenderId::new(1),
            ordinal,
        );
        top.pop_effect();
        top.push_effect(
            EffectLayer::from(FollowerLayer::new(link).with_leader_clip(clip)),
            RenderId::new(1),
            ordinal + 1,
        );
    }
    top.chunk(chunk(1, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("twelve nested followers");

    let resolved = owner.followers_resolved();
    let mut writer = owner.writer();
    writer.push(place(mover, 5.0, 5.0));
    owner.apply(SURFACE).expect("an unrelated move");
    let steps = owner.followers_resolved() - resolved;
    assert!(
        steps <= u64::try_from(2 * LEVELS).expect("a small count"),
        "{clip:?}: {steps} resolutions for {LEVELS} levels"
    );
}

/// A patch that changes no pixel damages nothing: a content republished
/// with the same entries, or a change to a node the root does not reach.
#[test]
fn a_patch_that_changes_no_pixel_damages_nothing() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (a, loose) = (writer.mint_node(), writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    let drawn = chunk(1, version, Rect::from_xywh(10.0, 10.0, 40.0, 40.0));
    let content = |drawn: &Arc<Chunk>| {
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::clone(drawn));
        content.finish()
    };
    writer.push(publish(a, content(&drawn)));
    writer.push(publish(loose, content(&drawn)));
    let mut top = BoundaryContent::builder();
    top.slot(a);
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("a drawn leaf and a loose one");

    let mut writer = owner.writer();
    writer.push(publish(a, content(&drawn)));
    let moved = writer.next_content_version().expect("a version");
    writer.push(publish(
        loose,
        content(&chunk(1, moved, Rect::from_xywh(300.0, 300.0, 9.0, 9.0))),
    ));
    writer.push(place(loose, 50.0, 50.0));
    owner
        .apply(SURFACE)
        .expect("the same entries, and a loose change");
    assert_eq!(owner.patch_damage(), DamageRegion::Unchanged);
}

/// Damage that meets what a backdrop blur reads takes the backdrop and its
/// reach, though the backdrop itself did not change (ADR-0304 §6).
#[test]
fn damage_under_a_backdrop_takes_what_it_reads() {
    let leaf = |version: ContentVersion| {
        let mut content = BoundaryContent::builder();
        content.chunk(chunk(2, version, Rect::from_xywh(190.0, 190.0, 20.0, 20.0)));
        content.finish()
    };
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let a = writer.mint_node();
    let version = writer.next_content_version().expect("a version");
    writer.push(publish(a, leaf(version)));
    let mut top = BoundaryContent::builder();
    top.slot(a);
    top.push_effect(
        EffectLayer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(2.0)),
            BlendMode::SrcOver,
            Rect::from_xywh(200.0, 200.0, 100.0, 100.0),
        )),
        RenderId::new(1),
        0,
    );
    top.pop_effect();
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("a leaf under a backdrop");

    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    writer.push(publish(a, leaf(version)));
    owner.apply(SURFACE).expect("a repaint under the backdrop");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(193.0, 193.0, 307.0, 307.0)),
        "{damage:?}"
    );
}

/// New images of a texture damage the device footprint of each attached
/// entry that draws it, closed over the backdrop that reads one of them, and
/// nothing else: not a sibling, not an unattached node that draws it, nothing
/// for a texture no entry draws (ADR-0304 §9).
#[test]
fn a_texture_frame_damages_the_footprint_of_its_users() {
    let (texture, other) = (
        flui_painting::paint::TextureId::new(7),
        flui_painting::paint::TextureId::new(8),
    );
    let drawing = |version: ContentVersion, at: Rect<f64>| {
        let mut canvas = Canvas::new();
        canvas.draw_texture(
            texture,
            at,
            None,
            flui_painting::paint::FilterQuality::Low,
            1.0,
        );
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            version,
            canvas.finish(),
        )));
        content.finish()
    };
    let small = Rect::from_xywh(10.0, 10.0, 20.0, 20.0);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (a, b, c, loose) = (
        writer.mint_node(),
        writer.mint_node(),
        writer.mint_node(),
        writer.mint_node(),
    );
    let version = writer.next_content_version().expect("a version");
    writer.push(publish(a, drawing(version, small)));
    let version = writer.next_content_version().expect("a version");
    writer.push(publish(
        b,
        drawing(version, Rect::from_xywh(0.0, 0.0, 30.0, 30.0)),
    ));
    let version = writer.next_content_version().expect("a version");
    let mut plain = BoundaryContent::builder();
    plain.chunk(chunk(4, version, Rect::from_xywh(0.0, 0.0, 30.0, 30.0)));
    writer.push(publish(c, plain.finish()));
    let version = writer.next_content_version().expect("a version");
    writer.push(publish(loose, drawing(version, small)));
    let mut top = BoundaryContent::builder();
    top.slot(a);
    top.slot(b);
    top.push_effect(
        EffectLayer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new(2.0)),
            BlendMode::SrcOver,
            Rect::from_xywh(290.0, 290.0, 60.0, 60.0),
        )),
        RenderId::new(1),
        0,
    );
    top.pop_effect();
    top.slot(c);
    writer.push(publish(root, top.finish()));
    writer.push(place(a, 100.0, 100.0));
    writer.push(place(b, 300.0, 300.0));
    writer.push(place(c, 500.0, 100.0));
    owner
        .apply(SURFACE)
        .expect("two users, a plain sibling and a loose user");

    let version = owner.current();
    // One scratch serves every call: each clears what it reads.
    let mut scratch = flui_layer::RedrawScratch::default();
    let damage = rects(version.texture_damage([texture], SURFACE.size, &mut scratch));
    assert!(
        covered(&damage, covering(110.0, 110.0, 130.0, 130.0)),
        "the chunk's texture draw: {damage:?}"
    );
    assert!(
        covered(&damage, covering(283.0, 283.0, 357.0, 357.0)),
        "the user under the backdrop and what the backdrop reads: {damage:?}"
    );
    let sibling = covering(500.0, 100.0, 530.0, 130.0);
    assert!(
        damage.iter().all(|rect| !rect.overlaps(sibling)),
        "the plain sibling: {damage:?}"
    );
    // Unplaced and unslotted, the loose user would land on its own draw's
    // rect, which nothing attached meets.
    let loose = covering(10.0, 10.0, 30.0, 30.0);
    assert!(
        damage.iter().all(|rect| !rect.overlaps(loose)),
        "the loose user draws nowhere: {damage:?}"
    );
    assert_eq!(
        version.texture_damage([other], SURFACE.size, &mut scratch),
        DamageRegion::Unchanged,
        "a texture no entry draws"
    );
    assert_eq!(
        version.texture_damage([], SURFACE.size, &mut scratch),
        DamageRegion::Unchanged
    );
}

/// [`DamageBaseline::damage_for`] answers a frame's whole damage: what its patch damaged, the users
/// of the textures with a new image, and the threshold over both. Every host asks it alone
/// (ADR-0304 §9).
#[test]
fn a_frame_s_damage_is_composed_in_one_place() {
    let (texture, unused) = (
        flui_painting::paint::TextureId::new(7),
        flui_painting::paint::TextureId::new(8),
    );
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (user, plain) = (writer.mint_node(), writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    let mut canvas = Canvas::new();
    canvas.draw_texture(
        texture,
        Rect::from_xywh(0.0, 0.0, 400.0, 300.0),
        None,
        flui_painting::paint::FilterQuality::Low,
        1.0,
    );
    let mut drawing = BoundaryContent::builder();
    drawing.chunk(Arc::new(Chunk::new(
        RenderId::new(2),
        0,
        version,
        canvas.finish(),
    )));
    writer.push(publish(user, drawing.finish()));
    let version = writer.next_content_version().expect("a version");
    let mut leaf = BoundaryContent::builder();
    leaf.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 200.0, 200.0)));
    writer.push(publish(plain, leaf.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(user);
    top.slot(plain);
    writer.push(publish(root, top.finish()));
    writer.push(place(user, 0.0, 0.0));
    writer.push(place(plain, 500.0, 300.0));
    owner.apply(SURFACE).expect("a texture's user and a box");

    // The user is a quarter of the surface, the box it repaints beside it a twelfth.
    let mut raster = DamageBaseline::new(DamageMode::On { full_above: 0.3 });
    let mut scratch = flui_layer::RedrawScratch::default();
    let first = owner.publication();
    assert_eq!(
        raster.damage_for(&first, SURFACE, [texture], &mut scratch),
        DamageRegion::Full(FullReason::FirstFrame),
        "damage already full keeps its reason"
    );
    assert_eq!(
        format!("{scratch:?}"),
        format!("{:?}", flui_layer::RedrawScratch::default()),
        "and reads no texture's users"
    );
    let shown = first.scene.id();
    raster.set_shown(shown, SURFACE);
    drop(owner.completed(Some(shown)));

    owner.apply(SURFACE).expect("an empty patch");
    let still = owner.publication();
    assert_eq!(
        raster.damage_for(&still, SURFACE, [unused], &mut scratch),
        DamageRegion::Unchanged,
        "a texture nothing draws damages nothing"
    );
    let user_alone = covering(0.0, 0.0, 400.0, 300.0);
    assert_eq!(
        rects(raster.damage_for(&still, SURFACE, [texture], &mut scratch)),
        [user_alone],
        "a patch of nothing, and the texture's user"
    );

    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let mut leaf = BoundaryContent::builder();
    leaf.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 200.0, 200.0)));
    writer.push(publish(plain, leaf.finish()));
    owner.apply(SURFACE).expect("the box repaints");
    let repainted = owner.publication();
    let boxed = covering(500.0, 300.0, 700.0, 500.0);
    assert_eq!(
        rects(raster.damage_for(&repainted, SURFACE, [], &mut scratch)),
        [boxed],
        "a patch, and no texture"
    );
    assert_eq!(
        raster.damage_for(&repainted, SURFACE, [texture], &mut scratch),
        DamageRegion::Full(FullReason::AboveThreshold),
        "each is under the threshold, and the two together are not"
    );
    let mut wider = raster;
    wider.set_mode(DamageMode::On { full_above: 0.5 });
    let mut both = rects(wider.damage_for(&repainted, SURFACE, [texture], &mut scratch));
    both.sort_by_key(|rect| rect.left());
    assert_eq!(both, [user_alone, boxed], "both, under a wider threshold");
}

/// A version draws a texture when an attached entry draws it: a loose
/// node's draw and a texture nothing names draw nothing.
#[test]
fn a_version_draws_only_the_textures_of_attached_users() {
    let (attached, loose_only, unnamed) = (
        flui_painting::paint::TextureId::new(7),
        flui_painting::paint::TextureId::new(9),
        flui_painting::paint::TextureId::new(8),
    );
    let drawing = |texture, version: ContentVersion| {
        let mut canvas = Canvas::new();
        canvas.draw_texture(
            texture,
            Rect::from_xywh(10.0, 10.0, 20.0, 20.0),
            None,
            flui_painting::paint::FilterQuality::Low,
            1.0,
        );
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::new(Chunk::new(
            RenderId::new(2),
            0,
            version,
            canvas.finish(),
        )));
        content.finish()
    };
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (a, loose) = (writer.mint_node(), writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    writer.push(publish(a, drawing(attached, version)));
    let version = writer.next_content_version().expect("a version");
    writer.push(publish(loose, drawing(loose_only, version)));
    let mut top = BoundaryContent::builder();
    top.slot(a);
    writer.push(publish(root, top.finish()));
    writer.push(place(a, 100.0, 100.0));
    owner.apply(SURFACE).expect("an attached and a loose user");

    let version = owner.current();
    assert!(version.draws_texture(attached));
    assert!(
        !version.draws_texture(loose_only),
        "the loose user is not drawn"
    );
    assert!(!version.draws_texture(unnamed));
}

// patch_damage_covers_diff_damage

/// A small deterministic generator, so a failing case is reproducible by its
/// seed.
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub(crate) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    pub(crate) fn coord(&mut self, max: usize) -> f64 {
        self.below(max) as f64
    }

    pub(crate) fn rect(&mut self) -> Rect<f64> {
        Rect::from_xywh(
            self.coord(700),
            self.coord(500),
            5.0 + self.coord(115),
            5.0 + self.coord(115),
        )
    }
}

/// A chunk of a [`Model`]: a red box, and in about one of five a blurred one, whose blur a map
/// that scales the axes apart takes as wide along both.
fn model_chunk(owner: u32, version: ContentVersion, rect: Rect<f64>) -> Arc<Chunk> {
    if rect.width() % 5.0 != 0.0 {
        return chunk(owner, version, rect);
    }
    let mut canvas = Canvas::new();
    let blur = MaskFilter::blur(BlurStyle::Normal, 4.0).expect("a positive sigma");
    canvas.draw_rect(rect, &Paint::fill(Color::RED).with_mask_filter(blur));
    Arc::new(Chunk::new(
        RenderId::new(owner as usize),
        0,
        version,
        canvas.finish(),
    ))
}

/// One entry of a model boundary.
#[derive(Clone)]
pub(crate) enum Item {
    Chunk {
        owner: u32,
        version: ContentVersion,
        rect: Rect<f64>,
    },
    Effect {
        owner: u32,
        layer: EffectLayer,
        /// A clip around it alone, for a filter whose output only a clip bounds.
        clip: Option<Rect<f64>>,
        items: Vec<Item>,
    },
    Slot(usize),
}

/// The scene a case drives, as plain data: node 0 is the root.
pub(crate) struct Model {
    pub(crate) ids: Vec<SceneNodeId>,
    pub(crate) items: Vec<Vec<Item>>,
    owners: u32,
    leader: Option<(usize, LayerLink)>,
    /// What makes its effects.
    effect: fn(&mut Rng) -> EffectLayer,
    /// What makes its foreground filters, each under a clip of its own; `None` for a model of none.
    filter: Option<fn(&mut Rng) -> EffectLayer>,
    /// How many boundaries it has at most.
    most: usize,
    /// The nodes retired since: no slot names one and no patch touches it.
    pub(crate) gone: Vec<bool>,
    /// Whether a slot may stand under an effect.
    nested_slots: bool,
    /// Whether a patch may move a boundary to another parent, leave it
    /// unattached, add one and retire one, and slots share an effect.
    reshapes: bool,
    /// How many contents [`mutate`] published with a few chunks replaced, each where the one before
    /// it lay, and how many with one that lies elsewhere.
    replaced: [u64; 2],
}

impl Model {
    /// A model of up to eight boundaries whose damage the full diff bounds:
    /// it cuts no backdrop by a clip above it, so every slot stands at the
    /// top of its boundary, where no clip is.
    fn bounded_by_the_diff() -> Self {
        Self {
            filter: Some(foreground_filter),
            nested_slots: false,
            ..Self::of(effect, 8)
        }
    }

    /// A model of up to `most` boundaries, some of them slotted under the
    /// effects `effect` makes.
    pub(crate) fn of(effect: fn(&mut Rng) -> EffectLayer, most: usize) -> Self {
        Self {
            ids: Vec::new(),
            gone: Vec::new(),
            items: Vec::new(),
            owners: 0,
            leader: None,
            effect,
            most,
            filter: None,
            nested_slots: true,
            reshapes: false,
            replaced: [0, 0],
        }
    }

    /// [`Self::of`], whose tree the patches change too, and whose
    /// boundaries stand several to an effect.
    pub(crate) fn reshaped(effect: fn(&mut Rng) -> EffectLayer, most: usize) -> Self {
        Self {
            reshapes: true,
            ..Self::of(effect, most)
        }
    }

    /// The same scene over the nodes `ids`.
    pub(crate) fn over(&self, ids: Vec<SceneNodeId>) -> Self {
        Self {
            ids,
            items: self.items.clone(),
            owners: self.owners,
            leader: self.leader,
            effect: self.effect,
            most: self.most,
            filter: self.filter,
            nested_slots: self.nested_slots,
            gone: self.gone.clone(),
            reshapes: self.reshapes,
            replaced: self.replaced,
        }
    }

    /// Adds a boundary with nothing in it, slotted nowhere.
    fn add(&mut self, id: SceneNodeId) -> usize {
        self.ids.push(id);
        self.items.push(Vec::new());
        self.gone.push(false);
        self.ids.len() - 1
    }

    /// Whether `node` stands in the subtree of `top`.
    fn inside(&self, node: usize, top: usize) -> bool {
        node == top
            || slots(&self.items[top])
                .into_iter()
                .any(|child| self.inside(node, child))
    }

    /// Takes the slot of `child` out of its parent, which is returned.
    fn take_slot(&mut self, child: usize) -> Option<usize> {
        let parent = self
            .items
            .iter()
            .position(|items| slots(items).contains(&child))?;
        drop_slot(&mut self.items[parent], child);
        Some(parent)
    }

    /// Slots `child` in `parent`: often beside others under an effect it
    /// has, else under one or two of its own or at the top.
    fn hold_slot(&mut self, rng: &mut Rng, parent: usize, child: usize) {
        let effects = plain_effects(&self.items[parent]);
        if !effects.is_empty() && rng.chance(60) {
            let at = effects[rng.below(effects.len())];
            let Item::Effect { items, .. } = &mut self.items[parent][at] else {
                unreachable!("the position holds an effect");
            };
            items.insert(rng.below(items.len() + 1), Item::Slot(child));
            return;
        }
        let slot = if rng.chance(50) {
            Item::Effect {
                owner: self.owner(),
                layer: (self.effect)(rng),
                clip: None,
                items: vec![if rng.chance(30) {
                    Item::Effect {
                        owner: self.owner(),
                        layer: (self.effect)(rng),
                        clip: None,
                        items: vec![Item::Slot(child)],
                    }
                } else {
                    Item::Slot(child)
                }],
            }
        } else {
            Item::Slot(child)
        };
        let at = rng.below(self.items[parent].len() + 1);
        self.items[parent].insert(at, slot);
    }

    fn owner(&mut self) -> u32 {
        self.owners += 1;
        self.owners
    }

    pub(crate) fn content(&self, node: usize) -> BoundaryContent {
        fn build(model: &Model, builder: &mut flui_layer::ContentBuilder, items: &[Item]) {
            for item in items {
                match item {
                    Item::Chunk {
                        owner,
                        version,
                        rect,
                    } => {
                        builder.chunk(model_chunk(*owner, *version, *rect));
                    }
                    Item::Effect {
                        owner,
                        layer,
                        clip,
                        items,
                    } => {
                        let owner = RenderId::new(*owner as usize);
                        if let Some(clip) = clip {
                            let clip = ClipRectLayer::hard_edge(*clip);
                            builder.push_effect(EffectLayer::from(clip), owner, 1);
                        }
                        builder.push_effect(layer.clone(), owner, 0);
                        build(model, builder, items);
                        builder.pop_effect();
                        if clip.is_some() {
                            builder.pop_effect();
                        }
                    }
                    Item::Slot(child) => {
                        builder.slot(model.ids[*child]);
                    }
                }
            }
        }
        let mut builder = BoundaryContent::builder();
        build(self, &mut builder, &self.items[node]);
        builder.finish()
    }
}

/// An effect the oracle bounds the way the patch does: an opacity, an
/// affine transform, a clip or a backdrop blur.
pub(crate) fn effect(rng: &mut Rng) -> EffectLayer {
    match rng.below(4) {
        0 => EffectLayer::from(OpacityLayer::new([0.3, 0.6, 1.0][rng.below(3)])),
        1 => {
            // Out of the plane, a chain of layers is not the product of its
            // matrices: each drops the depth its own gives (ADR-0437). Half to
            // the last bit across: the two walks fold a chain in different
            // orders, and an edge a rounding error past a whole pixel in one of
            // them would take a pixel more there, of which it covers nothing a
            // renderer shows.
            let mut sideways = Matrix4::rotation_y(std::f64::consts::FRAC_PI_3);
            sideways.m[0] = 0.5;
            let shape = [
                Matrix4::scaling(0.5, 0.5, 1.0),
                Matrix4::scaling(1.0, 0.25, 1.0),
                Matrix4::IDENTITY,
                Matrix4::scaling(2.0, 2.0, 1.0),
                sideways,
            ][rng.below(5)];
            let matrix =
                Matrix4::translation(rng.coord(200) - 100.0, rng.coord(200) - 100.0, 0.0) * shape;
            // A moving translation carries a pixel (ADR-0425 §3).
            EffectLayer::from(if rng.below(2) == 0 {
                TransformLayer::at_rest(matrix)
            } else {
                TransformLayer::moving(matrix)
            })
        }
        2 => EffectLayer::from(ClipRectLayer::hard_edge(rng.rect())),
        _ => EffectLayer::from(BackdropFilterLayer::new(
            ImageFilter::blur(FilterLength::new([1.0, 3.0][rng.below(2)])),
            BlendMode::SrcOver,
            rng.rect(),
        )),
    }
}

/// An effect that draws all its clip allows, a tint that colours transparent pixels, a blur that
/// smears or tiles its content or a group that erases, or a filter that keeps to its content's pixels. Not one that
/// spreads its content by a kernel: the diff places what is under one anywhere in its clips, which
/// bounds no patch.
fn foreground_filter(rng: &mut Rng) -> EffectLayer {
    match rng.below(4) {
        3 => EffectLayer::from(OpacityLayer::group(
            GroupComposite::new([0.0, 1.0][rng.below(2)], BlendMode::DstIn),
            Offset::ZERO,
        )),
        0 => EffectLayer::from(ColorFilterLayer::new(ColorFilter::Mode {
            color: Color::BLUE,
            blend_mode: [BlendMode::Src, BlendMode::SrcIn][rng.below(2)],
        })),
        1 => {
            // It makes a transparent pixel a fifth opaque.
            let mut values = *ColorMatrix::identity().values();
            values[19] = 0.2;
            EffectLayer::from(ImageFilterLayer::new(ImageFilter::Matrix(
                ColorMatrix::new(values),
            )))
        }
        _ => {
            let sigma = FilterLength::new([1.0, 3.0][rng.below(2)]);
            let edges = [TileMode::Clamp, TileMode::Repeat, TileMode::Mirror][rng.below(3)];
            EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur_with_tile_mode(
                sigma, sigma, edges,
            )))
        }
    }
}

fn new_chunk(rng: &mut Rng, model: &mut Model, writer: &mut flui_layer::SceneWriter<'_>) -> Item {
    Item::Chunk {
        owner: model.owner(),
        version: writer.next_content_version().expect("a version"),
        rect: rng.rect(),
    }
}

/// A random tree of the boundaries `model` allows, with a leader in one of them
/// and its follower drawn last by the root.
pub(crate) fn initial(rng: &mut Rng, owner: &mut SceneOwner, model: &mut Model) {
    let mut writer = owner.writer();
    let count = 2 + rng.below(model.most - 1);
    model.add(writer.current().root());
    for node in 1..count {
        model.add(writer.mint_node());
        let parent = rng.below(node);
        if model.reshapes {
            model.hold_slot(rng, parent, node);
            continue;
        }
        let slot = Item::Slot(node);
        let slot = if model.nested_slots && rng.chance(30) {
            Item::Effect {
                owner: model.owner(),
                layer: (model.effect)(rng),
                clip: None,
                items: vec![slot],
            }
        } else {
            slot
        };
        model.items[parent].push(slot);
    }
    for node in 0..count {
        for _ in 0..rng.below(4) {
            let item = if rng.chance(70) {
                new_chunk(rng, model, &mut writer)
            } else {
                let items = vec![new_chunk(rng, model, &mut writer)];
                let (layer, clip) = match model.filter {
                    Some(filter) if rng.chance(50) => (filter(rng), Some(rng.rect())),
                    _ => ((model.effect)(rng), None),
                };
                Item::Effect {
                    owner: model.owner(),
                    layer,
                    clip,
                    items,
                }
            };
            let at = rng.below(model.items[node].len() + 1);
            model.items[node].insert(at, item);
        }
    }
    if rng.chance(50) && count > 1 {
        let link = LayerLink::new();
        let node = 1 + rng.below(count - 1);
        let owner = model.owner();
        model.items[node].insert(
            0,
            Item::Effect {
                owner,
                clip: None,
                layer: EffectLayer::from(LeaderLayer::with_offset(
                    link,
                    Size::new(10.0, 10.0),
                    Offset::new(rng.coord(100), rng.coord(100)),
                )),
                items: Vec::new(),
            },
        );
        let items = vec![new_chunk(rng, model, &mut writer)];
        let owner = model.owner();
        model.items[0].push(Item::Effect {
            owner,
            layer: EffectLayer::from(FollowerLayer::new(link)),
            clip: None,
            items,
        });
        model.leader = Some((node, link));
    }
    for node in (0..count).rev() {
        writer.push(publish(model.ids[node], model.content(node)));
        if node > 0 {
            writer.push(place(model.ids[node], rng.coord(400), rng.coord(300)));
        }
    }
    owner.apply(SURFACE).expect("a generated scene applies");
}

/// The children `items` slots, nested ones included.
fn slots(items: &[Item]) -> Vec<usize> {
    let mut children = Vec::new();
    for item in items {
        match item {
            Item::Chunk { .. } => {}
            Item::Effect { items, .. } => children.extend(slots(items)),
            Item::Slot(child) => children.push(*child),
        }
    }
    children
}

/// Drops the slot of `child` out of `items`.
fn drop_slot(items: &mut Vec<Item>, child: usize) {
    items.retain(|item| !matches!(item, Item::Slot(slotted) if *slotted == child));
    for item in items {
        if let Item::Effect { items, .. } = item {
            drop_slot(items, child);
        }
    }
}

/// The positions of the top-level effects of `items` that link nothing.
fn plain_effects(items: &[Item]) -> Vec<usize> {
    (0..items.len())
        .filter(|&index| {
            matches!(&items[index], Item::Effect { layer, .. }
                if !matches!(layer.as_layer(), Layer::Leader(_) | Layer::Follower(_)))
        })
        .collect()
}

/// The chunks of `items`, as paths of top-level and nested positions.
fn chunk_paths(items: &[Item]) -> Vec<(usize, Option<usize>)> {
    let mut paths = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item {
            Item::Chunk { .. } => paths.push((index, None)),
            Item::Effect { items, .. } => {
                for (inner, item) in items.iter().enumerate() {
                    if matches!(item, Item::Chunk { .. }) {
                        paths.push((index, Some(inner)));
                    }
                }
            }
            Item::Slot(_) => {}
        }
    }
    paths
}

/// Moves `node` to another parent or leaves it unattached, adds a boundary to
/// it, or retires it when it holds none.
fn reshape(
    rng: &mut Rng,
    writer: &mut flui_layer::SceneWriter<'_>,
    model: &mut Model,
    node: usize,
    ops: &mut Vec<SceneOp>,
    republish: &mut Vec<usize>,
) {
    match rng.below(4) {
        0 if model.ids.len() < model.most => {
            let child = model.add(writer.mint_node());
            let drawn = new_chunk(rng, model, writer);
            model.items[child].push(drawn);
            model.hold_slot(rng, node, child);
            republish.extend([node, child]);
        }
        1 if node > 0
            && slots(&model.items[node]).is_empty()
            && model.leader.is_none_or(|(leader, _)| leader != node)
            && writer.current().node(model.ids[node]).is_some() =>
        {
            republish.extend(model.take_slot(node));
            model.gone[node] = true;
            model.items[node].clear();
            ops.push(SceneOp::Retire {
                node: model.ids[node],
            });
        }
        _ if node > 0 => {
            republish.extend(model.take_slot(node));
            let parent = rng.below(model.ids.len());
            if !model.gone[parent] && !model.inside(parent, node) {
                model.hold_slot(rng, parent, node);
                republish.push(parent);
            }
        }
        _ => {}
    }
}

/// The chunks of `after` that are newer than the ones `before`, of the same entries, holds.
fn redrawn(before: &BoundaryContent, after: &BoundaryContent) -> Vec<(EntryIndex, Arc<Chunk>)> {
    assert_eq!(before.entries().len(), after.entries().len());
    (before.entries().iter().zip(after.entries()))
        .enumerate()
        .filter_map(|(at, entries)| match entries {
            (Entry::Chunk { chunk: old, .. }, Entry::Chunk { chunk, .. })
                if old.version() != chunk.version() =>
            {
                let at = EntryIndex::try_from(at).expect("a small content");
                Some((at, Arc::clone(chunk)))
            }
            _ => None,
        })
        .collect()
}

/// One random patch of one to three marks, moves, effect changes, added or
/// dropped chunks, swaps and leader moves, and of a model that reshapes its
/// tree, moved, added and retired boundaries; returns its operation count.
pub(crate) fn mutate(
    rng: &mut Rng,
    owner: &mut SceneOwner,
    model: &mut Model,
    plant: bool,
) -> usize {
    let mut writer = owner.writer();
    let mut ops = Vec::new();
    let mut republish = Vec::new();
    // Whether the chunks of a boundary are all that changed in it.
    let mut only_chunks: FxHashMap<usize, bool> = FxHashMap::default();
    let count = model.ids.len();
    for _ in 0..=rng.below(3) {
        let node = rng.below(count);
        if model.gone[node] {
            continue;
        }
        let asked = republish.len();
        let kind = rng.below(if model.reshapes { 10 } else { 6 });
        match kind {
            0 => {
                let paths = chunk_paths(&model.items[node]);
                if paths.is_empty() {
                    continue;
                }
                let (outer, inner) = paths[rng.below(paths.len())];
                let version = writer.next_content_version().expect("a version");
                let moved = rng.chance(50).then(|| rng.rect());
                let item = match inner {
                    None => &mut model.items[node][outer],
                    Some(inner) => match &mut model.items[node][outer] {
                        Item::Effect { items, .. } => &mut items[inner],
                        _ => unreachable!("a nested path is under an effect"),
                    },
                };
                if let Item::Chunk {
                    version: old, rect, ..
                } = item
                {
                    *old = version;
                    if let Some(moved) = moved {
                        *rect = moved;
                    }
                }
                republish.push(node);
            }
            1 => {
                ops.push(place(model.ids[node], rng.coord(400), rng.coord(300)));
            }
            2 => {
                let effects = plain_effects(&model.items[node]);
                if effects.is_empty() {
                    continue;
                }
                let index = effects[rng.below(effects.len())];
                match (&mut model.items[node][index], model.filter) {
                    (
                        Item::Effect {
                            clip: Some(clip), ..
                        },
                        _,
                    ) if rng.chance(50) => *clip = rng.rect(),
                    (
                        Item::Effect {
                            layer,
                            clip: Some(_),
                            ..
                        },
                        Some(filter),
                    ) => *layer = filter(rng),
                    (Item::Effect { layer, .. }, _) => *layer = (model.effect)(rng),
                    _ => unreachable!("the position holds an effect"),
                }
                republish.push(node);
            }
            3 => {
                let paths: Vec<usize> = (0..model.items[node].len())
                    .filter(|&index| matches!(model.items[node][index], Item::Chunk { .. }))
                    .collect();
                if rng.chance(50) && !paths.is_empty() {
                    model.items[node].remove(paths[rng.below(paths.len())]);
                } else {
                    let item = new_chunk(rng, model, &mut writer);
                    let at = rng.below(model.items[node].len() + 1);
                    model.items[node].insert(at, item);
                }
                republish.push(node);
            }
            4 => {
                let items = &mut model.items[node];
                let pairs: Vec<usize> = (1..items.len())
                    .filter(|&index| {
                        matches!(items[index - 1], Item::Chunk { .. })
                            && matches!(items[index], Item::Chunk { .. })
                    })
                    .collect();
                if pairs.is_empty() {
                    continue;
                }
                let at = pairs[rng.below(pairs.len())];
                items.swap(at - 1, at);
                republish.push(node);
            }
            6..=8 => reshape(rng, &mut writer, model, node, &mut ops, &mut republish),
            _ => {
                let Some((leader, link)) = model.leader else {
                    continue;
                };
                let at = model.items[leader]
                    .iter()
                    .position(|item| {
                        matches!(item, Item::Effect { layer, .. } if matches!(layer.as_layer(), Layer::Leader(_)))
                    })
                    .expect("the leader's boundary holds it");
                let Item::Effect { layer, .. } = &mut model.items[leader][at] else {
                    unreachable!("the position holds the leader");
                };
                *layer = EffectLayer::from(LeaderLayer::with_offset(
                    link,
                    Size::new(10.0, 10.0),
                    Offset::new(rng.coord(300), rng.coord(300)),
                ));
                republish.push(leader);
            }
        }
        for &changed in &republish[asked..] {
            *only_chunks.entry(changed).or_insert(true) &= kind == 0;
        }
    }
    republish.retain(|&node| !model.gone[node]);
    republish.sort_unstable();
    republish.dedup();
    for node in republish {
        let content = Arc::new(model.content(node));
        // A repaint of a few render objects publishes their chunks in the content before.
        let before = writer.current().node(model.ids[node]);
        let content = match before {
            Some(before) if only_chunks[&node] && rng.chance(70) => {
                let before = Arc::clone(before.content());
                let drawn = redrawn(&before, &content);
                let moved = drawn.iter().any(|(at, chunk)| {
                    !matches!(&before.entries()[at.get()], Entry::Chunk { chunk: held, .. }
                        if held.bounds() == chunk.bounds())
                });
                model.replaced[usize::from(moved)] += 1;
                writer.with_chunks(&before, drawn).expect("its own chunks")
            }
            _ => content,
        };
        ops.push(SceneOp::Publish {
            node: model.ids[node],
            content,
        });
    }
    let total = ops.len();
    for op in ops {
        writer.push(op);
    }
    if plant && total > 0 {
        owner.plant_lost_footprint(rng.below(total));
    }
    owner.apply(SURFACE).expect("a generated patch applies");
    total
}

/// The full diff the patch damage is checked against (ADR-0304 §11): each
/// boundary and each chunk is a stamped layer whose token changes with its
/// recording, so the differ pairs them across versions, and each follower
/// is baked into the transform it resolves to, so the differ sees where its
/// content lands instead of damaging it every frame.
pub(crate) struct Oracle {
    differ: LayerDiffer,
    ids: FxHashMap<(SceneNodeId, u8, usize), RenderId>,
    tokens: FxHashMap<ContentVersion, ContentToken>,
    nodes: FxHashMap<SceneNodeId, ContentToken>,
    surface: ContentToken,
}

impl Oracle {
    pub(crate) fn new() -> Self {
        Self {
            differ: LayerDiffer::new(DamageMode::On { full_above: 2.0 }),
            ids: FxHashMap::default(),
            tokens: FxHashMap::default(),
            nodes: FxHashMap::default(),
            surface: ContentToken::mint(),
        }
    }

    fn id(&mut self, key: (SceneNodeId, u8, usize)) -> RenderId {
        let next = self.ids.len() + 1;
        *self.ids.entry(key).or_insert_with(|| RenderId::new(next))
    }

    pub(crate) fn diff(&mut self, version: &SceneVersion) -> (DamageRegion, Closures) {
        let stamped = self.stamped(version);
        let mut baked = StampedTree::new(copy(&stamped, stamped.root(), None));
        let root = baked.root();
        bake(&stamped, stamped.root(), &mut baked, root);
        let damage = self.differ.diff(&baked, SURFACE.size);
        (damage, self.differ.closures().clone())
    }

    fn stamped(&mut self, version: &SceneVersion) -> StampedTree {
        let root = version.root();
        let node = |oracle: &mut Self, id: SceneNodeId, offset: Offset<f64>| {
            let token = oracle
                .nodes
                .entry(id)
                .or_insert_with(ContentToken::mint)
                .clone();
            LayerNode::new(Layer::from(OffsetLayer::new(offset)))
                .with_boundary(oracle.id((id, 0, 0)), token)
        };
        let placement = version.node(root).expect("a root").placement().offset();
        // A constant surface boundary above the root, so a root placement is
        // a child's move the differ pairs, not an unpairable root.
        let surface = self.surface.clone();
        let mut tree = StampedTree::new(
            LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                .with_boundary(self.id((root, 2, 0)), surface),
        );
        let top = tree.push_child(tree.root(), node(self, root, placement));
        let mut pending = vec![(root, top)];
        while let Some((id, at)) = pending.pop() {
            let content = Arc::clone(version.node(id).expect("a slot's node").content());
            let mut placed: Vec<LayerId> = Vec::with_capacity(content.entries().len());
            let mut layers = content.effect_layers();
            for entry in content.entries() {
                let parent = entry.parent().map_or(at, |index| placed[index.get()]);
                let layer = match entry {
                    Entry::Effect { .. } => {
                        let (_, layer) = layers.next().expect("an effect has a layer");
                        tree.push_child(parent, layer.clone())
                    }
                    Entry::Chunk { chunk, .. } => {
                        let token = self
                            .tokens
                            .entry(chunk.version())
                            .or_insert_with(ContentToken::mint)
                            .clone();
                        let key = (id, 1, chunk.owner().name().as_u64() as usize);
                        let stamp = self.id(key);
                        tree.push_child(
                            parent,
                            LayerNode::new(Layer::from(PictureLayer::new(
                                chunk.commands().clone(),
                            )))
                            .with_boundary(stamp, token),
                        )
                    }
                    Entry::Slot { node: child, .. } => {
                        let offset = version
                            .node(*child)
                            .expect("a slot's node")
                            .placement()
                            .offset();
                        let layer = node(self, *child, offset);
                        let layer = tree.push_child(parent, layer);
                        pending.push((*child, layer));
                        layer
                    }
                };
                placed.push(layer);
            }
        }
        tree
    }
}

fn copy(tree: &StampedTree, id: LayerId, layer: Option<Layer>) -> StampedNode {
    let node = tree.get(id).expect("a node of the tree");
    let copied = LayerNode::new(layer.unwrap_or_else(|| node.layer().clone()));
    match tree.stamp(id) {
        Some(stamp) => copied.with_boundary(stamp.render_id(), stamp.content().clone()),
        None => StampedNode::from(copied),
    }
}

/// Copies `from`'s children into `to`, each follower as the transform it
/// resolves to, or left out with its subtree when it resolves to nothing.
fn bake(tree: &StampedTree, from: LayerId, baked: &mut StampedTree, to: LayerId) {
    for &child in tree.children(from).expect("a node of the tree") {
        let node = tree.get(child).expect("a child of the tree");
        let layer = match node.layer() {
            Layer::Follower(_) => match resolve_follower_transform(tree, child) {
                Some(transform) => Some(Layer::from(TransformLayer::at_rest(transform))),
                None => continue,
            },
            _ => None,
        };
        let copied = baked.push_child(to, copy(tree, child, layer));
        bake(tree, child, baked, copied);
    }
}

/// Whether `patch` covers `diff`. The patch's region holds every effect it
/// meets, by the effects the differ found. The differ answers one rect, which
/// closes over every effect its bounding box meets, so the patch's region is
/// compared the same way: its bounds, closed over the same effects.
pub(crate) fn covers(patch: DamageRegion, diff: DamageRegion, closures: &Closures) -> bool {
    match (patch, diff) {
        (_, DamageRegion::Unchanged) | (DamageRegion::Full(_), _) => true,
        (_, DamageRegion::Full(_)) | (DamageRegion::Unchanged, DamageRegion::Region(_)) => false,
        (DamageRegion::Region(patch), DamageRegion::Region(diff)) => {
            let DamageRegion::Region(held) =
                close_over(DamageRegion::Region(patch), closures, SURFACE.size)
            else {
                return false;
            };
            if !held
                .rects()
                .iter()
                .all(|rect| covered(patch.rects(), *rect))
            {
                return false;
            }
            match close_over(
                DamageRegion::Region(Region::new(patch.bounds())),
                closures,
                SURFACE.size,
            ) {
                DamageRegion::Region(closed) => covered(&[closed.bounds()], diff.bounds()),
                DamageRegion::Full(_) => true,
                DamageRegion::Unchanged => false,
            }
        }
    }
}

/// Runs `cases` random scenes of three patches each; the first case whose
/// patch damage misses the diff's, by seed and step.
fn first_miss(cases: u64, plant: bool) -> Option<String> {
    for case in 0..cases {
        let seed = 0x9E37_79B9_7F4A_7C15 ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut rng = Rng(seed);
        let mut owner = SceneOwner::new();
        let mut model = Model::bounded_by_the_diff();
        let mut oracle = Oracle::new();
        initial(&mut rng, &mut owner, &mut model);
        let _ = oracle.diff(owner.current());
        for step in 0..3 {
            mutate(&mut rng, &mut owner, &mut model, plant);
            let (diff, closures) = oracle.diff(owner.current());
            let patch = owner.patch_damage();
            if !covers(patch, diff, &closures) {
                return Some(format!(
                    "case {case} (seed {seed:#x}) step {step}: patch {patch:?} misses diff {diff:?}"
                ));
            }
        }
    }
    None
}

/// Random trees, marks, moves and followers: the patch damage covers the
/// full diff of the versions before and after, and a planted patch that
/// drops one operation's footprint is caught.
pub(crate) fn patch_damage_covers_diff_damage() {
    if let Some(miss) = first_miss(10_000, false) {
        panic!("{miss}");
    }
    assert!(
        first_miss(10_000, true).is_some(),
        "a patch that drops one operation's footprint passes the oracle"
    );
}

/// Random trees, marks, moves and followers, each run on two owners from one
/// seed: the damage of every patch read through each node's chain folded
/// once for all its chunks equals the damage read entry by entry, each
/// through its own chain, as it equals the damage of an effect update read
/// from what the versions share.
pub(crate) fn shared_chain_reads_damage_as_each_entry_read_alone() {
    let goals = Goals::new();
    let damaged = goals.must("a patch damaged a region, so a chunk was landed");
    let in_place = goals.must_times(100, "chunks were replaced where they lay");
    let elsewhere = goals.must_times(100, "a chunk was replaced by one elsewhere");
    for case in 0..2_000_u64 {
        let seed = 0x6A09_E667_F3BC_C909 ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let run = |unshared: bool| {
            let mut rng = Rng(seed);
            let mut owner = SceneOwner::new();
            if unshared {
                owner.force_unshared_damage();
            }
            let mut model = Model::of(effect, 8);
            initial(&mut rng, &mut owner, &mut model);
            let mut seen = vec![owner.patch_damage()];
            for _ in 0..3 {
                mutate(&mut rng, &mut owner, &mut model, false);
                seen.push(owner.patch_damage());
            }
            in_place.reach_if(model.replaced[0] > 0);
            elsewhere.reach_if(model.replaced[1] > 0);
            seen
        };
        let (shared, alone) = (run(false), run(true));
        assert_eq!(shared, alone, "case {case} (seed {seed:#x})");
        damaged.reach_if(
            shared
                .iter()
                .any(|damage| matches!(damage, DamageRegion::Region(_))),
        );
    }
}

/// Two rows move, one in a list that stands and one in a list that moved itself: each is damaged
/// where it was and where it is, and nowhere between, whichever list is read first.
pub(crate) fn a_row_is_damaged_where_its_own_list_showed_it() {
    for standing_first in [true, false] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let [standing, moving] = [(); 2].map(|()| writer.mint_node());
        let rows = [standing, moving].map(|list| {
            let row = writer.mint_node();
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            content.chunk(chunk(1, version, Rect::from_ltrb(0.0, 0.0, 10.0, 10.0)));
            writer.push(publish(row, content.finish()));
            let mut content = BoundaryContent::builder();
            content.slot(row);
            writer.push(publish(list, content.finish()));
            row
        });
        let mut top = BoundaryContent::builder();
        top.slot(standing);
        top.slot(moving);
        writer.push(publish(root, top.finish()));
        writer.push(place(moving, 0.0, 300.0));
        writer.push(place(rows[1], 100.0, 0.0));
        owner.apply(SURFACE).expect("two lists of one row");

        let mut writer = owner.writer();
        let mut moves = [place(rows[0], 0.0, 50.0), place(rows[1], 0.0, 0.0)];
        if !standing_first {
            moves.reverse();
        }
        for op in moves {
            writer.push(op);
        }
        writer.push(place(moving, 400.0, 300.0));
        owner.apply(SURFACE).expect("both rows move");
        let damage = rects(owner.patch_damage());
        for (at, drawn) in [
            (
                "the standing list's, before",
                covering(0.0, 0.0, 10.0, 10.0),
            ),
            (
                "the standing list's, after",
                covering(0.0, 50.0, 10.0, 60.0),
            ),
            (
                "the moved list's, before",
                covering(100.0, 300.0, 110.0, 310.0),
            ),
            (
                "the moved list's, after",
                covering(400.0, 300.0, 410.0, 310.0),
            ),
        ] {
            assert!(covered(&damage, drawn), "{at}: {damage:?}");
        }
        // Where the row stood in its list, had the list been where it is now.
        let never = covering(500.0, 300.0, 510.0, 310.0);
        assert!(
            !damage.iter().any(|rect| rect.overlaps(never)),
            "standing list first {standing_first}: {damage:?}"
        );
    }
}

/// A node under a clip whose fractional edge covers a pixel in part is
/// kept by a cull of that pixel and
/// damaged in it, where its exact geometry misses the clip: the
/// renderer shows the node's ink there at the product of both coverages.
#[test]
fn damage_under_a_fractional_clip_edge_takes_the_shared_pixel() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let node = writer.mint_node();
    let boxed = |writer: &mut flui_layer::SceneWriter<'_>| {
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        content.chunk(chunk(2, version, Rect::from_ltrb(70.0, 4.0, 89.3, 28.0)));
        content.finish()
    };
    let content = boxed(&mut writer);
    writer.push(publish(node, content));
    let mut top = BoundaryContent::builder();
    top.push_effect(
        EffectLayer::from(ClipRectLayer::new(
            Rect::from_ltrb(89.6, 0.0, 128.0, 40.0),
            Clip::AntiAlias,
        )),
        RenderId::new(1),
        0,
    );
    top.slot(node);
    top.pop_effect();
    writer.push(publish(root, top.finish()));
    writer.push(place(node, 0.0, 0.0));
    owner.apply(SURFACE).expect("a box under a clip");

    let mut writer = owner.writer();
    let content = boxed(&mut writer);
    writer.push(publish(node, content));
    owner.apply(SURFACE).expect("the box repaints");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(89.0, 4.0, 90.0, 28.0)),
        "the pixel the clip's edge shares with the box: {damage:?}"
    );
    // A cull of only that pixel keeps the node, which a clip in the root's
    // content holds.
    assert!(
        subtree_meets(
            owner.current(),
            Rect::from_ltrb(89.0, 4.0, 90.0, 28.0),
            node
        ),
        "the cull keeps the node for the shared pixel"
    );
}

/// What [`content_clip_repaint`] saw.
struct Repainted {
    damage: DamageRegion,
    /// Whether a cull of the pixels keeps the holder.
    kept: bool,
    /// Whether it keeps the box in it.
    drawn: bool,
}

/// A holder slotted at the origin of the root, whose own content clips a box
/// with an anti-aliased `clip`, under `transform` outside the clip
/// when there is one, the box painted a second time and `pixels` asked of a cull after.
fn content_clip_repaint(
    clip: Rect<f64>,
    boxed: Rect<f64>,
    transform: Option<Matrix4>,
    pixels: Rect<f64>,
) -> Repainted {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let holder = writer.mint_node();
    let content = |writer: &mut flui_layer::SceneWriter<'_>| {
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        if let Some(transform) = transform {
            content.push_effect(
                EffectLayer::from(TransformLayer::at_rest(transform)),
                RenderId::new(3),
                0,
            );
        }
        content.push_effect(
            EffectLayer::from(ClipRectLayer::new(clip, Clip::AntiAlias)),
            RenderId::new(1),
            0,
        );
        content.chunk(chunk(2, version, boxed));
        content.pop_effect();
        if transform.is_some() {
            content.pop_effect();
        }
        content.finish()
    };
    let first = content(&mut writer);
    writer.push(publish(holder, first));
    let mut top = BoundaryContent::builder();
    top.slot(holder);
    writer.push(publish(root, top.finish()));
    writer.push(place(holder, 0.0, 0.0));
    owner.apply(SURFACE).expect("a clipped box");

    let mut writer = owner.writer();
    let next = content(&mut writer);
    writer.push(publish(holder, next));
    owner.apply(SURFACE).expect("the box repaints");
    let version = owner.current();
    let entry = 1 + usize::from(transform.is_some());
    Repainted {
        damage: owner.patch_damage(),
        kept: subtree_meets(version, pixels, holder),
        drawn: version.subtree_cull(pixels).missed(address(holder, entry)) == 0,
    }
}

#[test]
fn a_clip_in_a_nodes_own_content_keeps_the_pixel_it_shares() {
    let column = Rect::from_ltrb(89.0, 4.0, 90.0, 28.0);
    // (row, the clip's left edge, the box's right edge)
    for (name, left, right) in [
        ("a box short of the clip", 89.6, 89.3),
        ("a box up to the clip", 89.6, 89.6),
        ("a box 0.9 short, in the clip's edge pixel", 89.95, 89.05),
    ] {
        let Repainted { damage, kept, .. } = content_clip_repaint(
            Rect::from_ltrb(left, 0.0, 128.0, 40.0),
            Rect::from_ltrb(70.0, 4.0, right, 28.0),
            None,
            column,
        );
        let damage = shown(damage);
        assert!(
            covered(&damage, covering(89.0, 4.0, 90.0, 28.0)),
            "{name}: the repaint damages the pixel the clip's edge shows it in: {damage:?}"
        );
        assert!(kept, "{name}: a cull of that pixel keeps the holder");
    }
    // A box a pixel and more short of the clip shows nowhere, however the content scales the two.
    // The bound the holder stores knows no scale above it, so a cull may still enter the holder,
    // and drops the box there.
    for scale in [None, Some(0.25), Some(0.5), Some(2.0)] {
        let to = |device: f64| device / scale.unwrap_or(1.0);
        let Repainted { damage, drawn, .. } = content_clip_repaint(
            Rect::from_ltrb(to(89.6), 0.0, to(128.0), to(40.0)),
            Rect::from_ltrb(to(70.0), to(4.0), to(88.4), to(28.0)),
            scale.map(|scale| Matrix4::scaling(scale, scale, 1.0)),
            column,
        );
        let damage = shown(damage);
        assert!(
            damage.is_empty(),
            "a box apart from the clip under {scale:?}: {damage:?}"
        );
        assert!(
            !drawn,
            "a box apart from the clip under {scale:?}: a cull drops it"
        );
    }
}

#[test]
fn a_clip_in_a_nodes_own_content_under_a_scale_below_1_keeps_the_pixel_it_shares() {
    for (name, transform, clip, boxed, pixels) in [
        // The clip's edge at 179.2 lands at 89.6 and the box's at 178.1 at
        // 89.05: 1.1 apart in their space, one pixel on the surface.
        (
            "a scale of 0.5",
            Matrix4::scaling(0.5, 0.5, 1.0),
            Rect::from_ltrb(179.2, 0.0, 256.0, 80.0),
            Rect::from_ltrb(140.0, 8.0, 178.1, 56.0),
            Rect::from_ltrb(89.0, 4.0, 90.0, 28.0),
        ),
        // The same gap along y, the axis the map shrinks, while it grows x.
        (
            "a scale of 2 across and 0.5 down",
            Matrix4::scaling(2.0, 0.5, 1.0),
            Rect::from_ltrb(0.0, 179.2, 64.0, 256.0),
            Rect::from_ltrb(35.0, 140.0, 60.0, 178.1),
            Rect::from_ltrb(70.0, 89.0, 120.0, 90.0),
        ),
        // Turned out of the plane by 60°, a length across it is halved.
        (
            "a turn about Y",
            Matrix4::rotation_y(std::f64::consts::FRAC_PI_3),
            Rect::from_ltrb(179.2, 0.0, 256.0, 40.0),
            Rect::from_ltrb(140.0, 4.0, 178.1, 28.0),
            Rect::from_ltrb(89.0, 4.0, 90.0, 28.0),
        ),
        // The first row mirrored: a reflection grows lengths as its turn does.
        (
            "a mirror scaling by 0.5",
            Matrix4::scaling(-0.5, 0.5, 1.0),
            Rect::from_ltrb(-256.0, 0.0, -179.2, 80.0),
            Rect::from_ltrb(-178.1, 8.0, -140.0, 56.0),
            Rect::from_ltrb(89.0, 4.0, 90.0, 28.0),
        ),
    ] {
        let Repainted { damage, kept, .. } =
            content_clip_repaint(clip, boxed, Some(transform), pixels);
        let damage = shown(damage);
        let shared = DamageRect::try_covering(pixels, SURFACE.size)
            .expect("finite")
            .expect("on the surface");
        assert!(
            covered(&damage, shared),
            "{name}: the repaint damages the shared pixels: {damage:?}"
        );
        assert!(kept, "{name}: a cull of the shared pixels keeps the holder");
    }
}

/// The bound a node stores of what stands under a perspective is anywhere, so a cull inside the
/// clip there enters the node, though the clip cuts its box away whole.
#[test]
fn a_node_with_a_perspective_is_entered_by_every_cull() {
    for (entry, kept) in [(3, true), (2, false)] {
        let mut transform = Matrix4::IDENTITY;
        // x feeds w, which divides what it maps, or z, which the plane drops.
        transform.m[entry] = 0.001;
        let Repainted { kept: met, .. } = content_clip_repaint(
            Rect::from_ltrb(89.6, 0.0, 128.0, 40.0),
            Rect::from_ltrb(70.0, 4.0, 80.0, 28.0),
            Some(transform),
            Rect::from_ltrb(100.0, 4.0, 101.0, 28.0),
        );
        assert_eq!(met, kept, "a cull inside the clip, entry {entry}");
    }
}

/// A layer over an anti-aliased clip damages every pixel the clip shows some of
/// its ink in, where the map above them turns the two: such a pixel can touch
/// the clip and the ink beside the corner of what they share, and between the
/// two where they share nothing.
#[test]
fn a_layer_over_a_turned_clip_damages_the_pixels_beside_what_it_shows() {
    use std::f64::consts::FRAC_PI_4;
    let turned = |x: f64, across: f64| {
        Matrix4::translation(x, 10.0, 0.0)
            * Matrix4::scaling(across, 1.0, 1.0)
            * Matrix4::rotation_z(FRAC_PI_4)
    };
    // The clip and the ink of the first two share [0, 0, 1, 1], whose corner
    // (1, 0) lands short of the pixel's left edge, which both cross below and
    // above it. Those of the third stand 1.2 apart along x, less than the
    // diagonal of the pixel that holds a point of each.
    for (name, map, ink, clip, pixel) in [
        (
            "a turn",
            turned(20.29, 1.0),
            Rect::from_ltrb(0.0, -10.0, 1.0, 1.0),
            Rect::from_ltrb(0.0, 0.0, 10.0, 1.0),
            covering(21.0, 10.0, 22.0, 11.0),
        ),
        (
            "a turn in a stretch",
            turned(20.0, 10.0),
            Rect::from_ltrb(0.0, -10.0, 1.0, 1.0),
            Rect::from_ltrb(0.0, 0.0, 10.0, 1.0),
            covering(28.0, 10.0, 29.0, 11.0),
        ),
        (
            "apart by less than a diagonal",
            turned(20.75, 1.0),
            Rect::from_ltrb(0.0, 0.0, 1.0, 10.0),
            Rect::from_ltrb(2.2, 0.0, 12.0, 10.0),
            covering(18.0, 14.0, 19.0, 15.0),
        ),
    ] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        let effects = [
            EffectLayer::from(TransformLayer::at_rest(map)),
            EffectLayer::from(OpacityLayer::new(0.5)),
            EffectLayer::from(ClipRectLayer::new(clip, Clip::AntiAlias)),
        ];
        let mut opacity = None;
        for (ordinal, effect) in (0..).zip(effects) {
            let at = content.push_effect(effect, RenderId::new(1), ordinal);
            if ordinal == 1 {
                opacity = Some(at);
            }
        }
        content.chunk(chunk(2, version, ink));
        for _ in 0..3 {
            content.pop_effect();
        }
        let content = Arc::new(content.finish());
        writer.push(SceneOp::Publish {
            node: root,
            content: Arc::clone(&content),
        });
        owner.apply(SURFACE).expect("a clip under a turn");

        let opacity = opacity.expect("the layer over the clip");
        let mut writer = owner.writer();
        let faded = writer
            .with_effects(
                &content,
                [(opacity, EffectLayer::from(OpacityLayer::new(0.9)))],
            )
            .expect("an update of the opacity");
        writer.push(SceneOp::Publish {
            node: root,
            content: faded,
        });
        owner.apply(SURFACE).expect("the layer fades");
        let damage = shown(owner.patch_damage());
        assert!(covered(&damage, pixel), "{name}: {damage:?}");
    }
}

/// A follower over an anti-aliased clip over a box, its leader under a
/// scale of 0.5: the box ends 1.1 short of the clip in the follower's
/// space, one pixel on the surface. The fold takes the scale the follower
/// resolves to, so the cull keeps the follower's node and a move of the
/// leader damages the pixel it leaves and the one it comes to.
#[test]
fn a_follower_over_a_content_clip_takes_the_scale_it_resolves_to() {
    let scale = 0.5;
    let local = 1.0 / scale;
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (leader, follower) = (writer.mint_node(), writer.mint_node());
    let mut leading = BoundaryContent::builder();
    leading.push_effect(
        EffectLayer::from(LeaderLayer::new(link, Size::new(10.0, 10.0))),
        RenderId::new(1),
        0,
    );
    leading.pop_effect();
    writer.push(publish(leader, leading.finish()));
    let version = writer.next_content_version().expect("a version");
    let mut following = BoundaryContent::builder();
    following.push_effect(
        EffectLayer::from(FollowerLayer::new(link)),
        RenderId::new(2),
        0,
    );
    following.push_effect(
        EffectLayer::from(ClipRectLayer::new(
            Rect::from_ltrb(89.6 * local, 0.0, 128.0 * local, 40.0 * local),
            Clip::AntiAlias,
        )),
        RenderId::new(4),
        0,
    );
    following.chunk(chunk(
        5,
        version,
        Rect::from_ltrb(70.0 * local, 4.0 * local, 89.05 * local, 28.0 * local),
    ));
    following.pop_effect();
    following.pop_effect();
    writer.push(publish(follower, following.finish()));
    let mut top = BoundaryContent::builder();
    top.push_effect(
        EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(scale, scale, 1.0))),
        RenderId::new(3),
        0,
    );
    top.slot(leader);
    top.pop_effect();
    top.slot(follower);
    writer.push(publish(root, top.finish()));
    writer.push(place(leader, 0.0, 0.0));
    writer.push(place(follower, 0.0, 0.0));
    owner
        .apply(SURFACE)
        .expect("a follower of a leader under a scale");
    assert!(
        subtree_meets(
            owner.current(),
            Rect::from_ltrb(89.0, 4.0, 90.0, 28.0),
            follower
        ),
        "a cull of the shared pixel keeps the follower's node"
    );

    let mut writer = owner.writer();
    writer.push(place(leader, 0.0, 100.0 * local));
    owner.apply(SURFACE).expect("the leader moves");
    let damage = shown(owner.patch_damage());
    assert!(
        covered(&damage, covering(89.0, 4.0, 90.0, 28.0))
            && covered(&damage, covering(89.0, 104.0, 90.0, 128.0)),
        "the move damages the pixel the box leaves and the one it comes to: {damage:?}"
    );
}

/// A holder whose content is a scale of 0.5 over an anti-aliased clip over
/// a child far from it, whose repaint moves its box to 0.55 short of the
/// clip's edge, in the pixel the edge
/// covers in part: the repaint grows the holder's bound by the
/// strip, so a cull of that pixel keeps the holder.
#[test]
fn a_child_under_a_content_clip_grows_its_parent_by_the_pixel_it_shares() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let holder = writer.mint_node();
    let child = writer.mint_node();
    let boxed = |writer: &mut flui_layer::SceneWriter<'_>, right: f64| {
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        content.chunk(chunk(2, version, Rect::from_ltrb(140.0, 8.0, right, 56.0)));
        content.finish()
    };
    let content = boxed(&mut writer, 150.0);
    writer.push(publish(child, content));
    let mut held = BoundaryContent::builder();
    held.push_effect(
        EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(0.5, 0.5, 1.0))),
        RenderId::new(3),
        0,
    );
    held.push_effect(
        EffectLayer::from(ClipRectLayer::new(
            Rect::from_ltrb(179.2, 0.0, 256.0, 80.0),
            Clip::AntiAlias,
        )),
        RenderId::new(1),
        0,
    );
    held.slot(child);
    held.pop_effect();
    held.pop_effect();
    writer.push(publish(holder, held.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(holder);
    writer.push(publish(root, top.finish()));
    writer.push(place(child, 0.0, 0.0));
    writer.push(place(holder, 0.0, 0.0));
    owner.apply(SURFACE).expect("a clipped child");

    let mut writer = owner.writer();
    let content = boxed(&mut writer, 178.1);
    writer.push(publish(child, content));
    owner.apply(SURFACE).expect("the child repaints");
    assert!(
        subtree_meets(
            owner.current(),
            Rect::from_ltrb(89.0, 4.0, 90.0, 28.0),
            holder
        ),
        "a cull of the shared pixel keeps the holder"
    );
}

/// How a test moves a clip.
#[derive(Debug, Clone, Copy)]
enum ClipMove {
    /// The holder publishes its content again, its box kept.
    Republish,
    /// The holder publishes its content again with its box repainted.
    Repaint,
    /// A composited-layer update replaces the clip alone.
    Update,
}
#[test]
fn a_moved_clip_in_a_nodes_own_content_damages_the_pixel_it_shared() {
    // Edges on the surface, under the ancestors' scales: under 0.5 the box
    // ends 1.1 short of the clip in the holder's space, under two of 0.5 2.2
    // short, one pixel on the surface either way.
    let half: &[f64] = &[0.5];
    let quarter: &[f64] = &[0.5, 0.5];
    let rows = [
        (89.6, 95.0, 89.3, &[][..]),
        (95.0, 89.6, 89.3, &[][..]),
        (89.6, 95.0, 89.05, half),
        (95.0, 89.6, 89.05, half),
        (89.6, 95.0, 89.05, quarter),
    ];
    for (from, to, right, ancestors) in rows {
        for how in [ClipMove::Republish, ClipMove::Repaint, ClipMove::Update] {
            let local = 1.0 / ancestors.iter().product::<f64>();
            let clip = |left: f64| {
                EffectLayer::from(ClipRectLayer::new(
                    Rect::from_ltrb(left * local, 0.0, 128.0 * local, 40.0 * local),
                    Clip::AntiAlias,
                ))
            };
            let mut owner = SceneOwner::new();
            let mut writer = owner.writer();
            let root = writer.current().root();
            let holder = writer.mint_node();
            let boxed = |writer: &mut flui_layer::SceneWriter<'_>| {
                let version = writer.next_content_version().expect("a version");
                chunk(
                    2,
                    version,
                    Rect::from_ltrb(70.0 * local, 4.0 * local, right * local, 28.0 * local),
                )
            };
            let content = |left: f64, boxed: &Arc<Chunk>| {
                let mut content = BoundaryContent::builder();
                let entry = content.push_effect(clip(left), RenderId::new(1), 0);
                content.chunk(Arc::clone(boxed));
                content.pop_effect();
                (entry, Arc::new(content.finish()))
            };
            let mut drawn = boxed(&mut writer);
            let (entry, first) = content(from, &drawn);
            writer.push(SceneOp::Publish {
                node: holder,
                content: Arc::clone(&first),
            });
            let mut top = BoundaryContent::builder();
            for (index, &scale) in ancestors.iter().enumerate() {
                top.push_effect(
                    EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(scale, scale, 1.0))),
                    RenderId::new(3 + index),
                    0,
                );
            }
            top.slot(holder);
            for _ in ancestors {
                top.pop_effect();
            }
            writer.push(publish(root, top.finish()));
            writer.push(place(holder, 0.0, 0.0));
            owner.apply(SURFACE).expect("a clipped box");

            let mut writer = owner.writer();
            let moved = match how {
                ClipMove::Republish => content(to, &drawn).1,
                ClipMove::Repaint => {
                    drawn = boxed(&mut writer);
                    content(to, &drawn).1
                }
                ClipMove::Update => writer
                    .with_effects(&first, [(entry, clip(to))])
                    .expect("the clip's entry"),
            };
            writer.push(SceneOp::Publish {
                node: holder,
                content: moved,
            });
            owner.apply(SURFACE).expect("the clip moves");
            let damage = shown(owner.patch_damage());
            assert!(
                covered(&damage, covering(89.0, 4.0, 90.0, 28.0)),
                "{how:?} from {from} to {to} under {ancestors:?}: the pixel the box shows in \
                 before or after: {damage:?}"
            );
        }
    }
}

#[test]
fn a_repaint_in_a_scrolled_viewport_damages_only_what_it_shows() {
    // A viewport 100 high, scrolled by 37.5, over rows 20 high: row 3 lies
    // inside it, row 6 across its lower edge, rows 7 and 8 below it.
    let rows = 10;
    let scroll = 37.5;
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let holder = writer.mint_node();
    let first = writer.next_content_version().expect("a version");
    let mut chunks: Vec<Arc<Chunk>> = (0..rows)
        .map(|row| {
            let top = f64::from(row) * 20.0;
            chunk(
                10 + row,
                first,
                Rect::from_ltrb(0.0, top, 100.0, top + 20.0),
            )
        })
        .collect();
    let viewport = |chunks: &[Arc<Chunk>]| {
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(ClipRectLayer::new(
                Rect::from_ltrb(0.0, 0.0, 100.0, 100.0),
                Clip::AntiAlias,
            )),
            RenderId::new(1),
            0,
        );
        content.push_effect(
            EffectLayer::from(OffsetLayer::new(Offset::new(0.0, -scroll))),
            RenderId::new(2),
            0,
        );
        for chunk in chunks {
            content.chunk(Arc::clone(chunk));
        }
        content.pop_effect();
        content.pop_effect();
        content.finish()
    };
    writer.push(publish(holder, viewport(&chunks)));
    let mut top = BoundaryContent::builder();
    top.slot(holder);
    writer.push(publish(root, top.finish()));
    writer.push(place(holder, 0.0, 0.0));
    owner.apply(SURFACE).expect("a scrolled viewport");

    for (row, expected) in [
        (3_u32, Some(covering(0.0, 22.5, 100.0, 42.5))),
        (6, Some(covering(0.0, 82.5, 100.0, 100.0))),
        (7, None),
        (8, None),
    ] {
        let mut writer = owner.writer();
        let version = writer.next_content_version().expect("a version");
        let mut next = chunks.clone();
        let top = f64::from(row) * 20.0;
        next[row as usize] = chunk(
            10 + row,
            version,
            Rect::from_ltrb(0.0, top, 100.0, top + 20.0),
        );
        writer.push(publish(holder, viewport(&next)));
        chunks = next;
        owner.apply(SURFACE).expect("one row repaints");
        let damage = shown(owner.patch_damage());
        assert_eq!(
            damage,
            expected.into_iter().collect::<Vec<DamageRect>>(),
            "row {row}: the damage is what the viewport shows of it"
        );
    }
}

/// A scale below 1 above a node makes a device pixel wider than a unit of the node's space, so
/// a box several units short of the clip in the node's own content may share a pixel with it.
/// The bound the node stores does not know that scale: a cull of the pixel keeps the node all
/// the same, and a move of it damages the pixel it leaves and the one it comes to.
///
/// Fails against a stored bound that takes a device pixel as no wider than a unit.
#[test]
fn an_ancestor_scale_below_1_keeps_the_pixel_a_content_clip_shares() {
    for scale in [0.5, 0.25, 0.1] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let holder = writer.mint_node();
        let version = writer.next_content_version().expect("a version");
        // On the surface the box ends at 89.05 and the clip starts at 89.6.
        let device = |l: f64, t: f64, r: f64, b: f64| {
            Rect::from_ltrb(l / scale, t / scale, r / scale, b / scale)
        };
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(ClipRectLayer::new(
                device(89.6, 0.0, 128.0, 40.0),
                Clip::AntiAlias,
            )),
            RenderId::new(1),
            0,
        );
        content.chunk(chunk(2, version, device(70.0, 4.0, 89.05, 28.0)));
        content.pop_effect();
        writer.push(publish(holder, content.finish()));
        let mut top = BoundaryContent::builder();
        top.push_effect(
            EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(scale, scale, 1.0))),
            RenderId::new(3),
            0,
        );
        top.slot(holder);
        top.pop_effect();
        writer.push(publish(root, top.finish()));
        writer.push(place(holder, 0.0, 0.0));
        owner.apply(SURFACE).expect("a clipped box under a scale");
        let shared = Rect::from_ltrb(89.0, 4.0, 90.0, 28.0);
        assert!(
            subtree_meets(owner.current(), shared, holder),
            "a cull of the shared pixel keeps the holder under {scale}"
        );
        owner.writer().push(place(holder, 0.0, 100.0 / scale));
        owner.apply(SURFACE).expect("the holder moves");
        let damage = shown(owner.patch_damage());
        for pixel in [
            covering(89.0, 4.0, 90.0, 28.0),
            covering(89.0, 104.0, 90.0, 128.0),
        ] {
            assert!(
                covered(&damage, pixel),
                "under {scale} the move damages {pixel:?}: {damage:?}"
            );
        }
    }
}

/// A shadow's blur is scaled with its box, so a transform that squeezes one axis squeezes its reach
/// along it: a repaint, a move and a cull take the pixels it reaches there and none further,
/// whether the transform stands in the content of the shadow or above its boundary, and through a
/// clip between the two.
///
/// Fails against a reach taken by the longer axis, which meets the pixels further out.
#[test]
fn a_blur_under_a_scale_of_the_axes_apart_is_scaled_with_its_box() {
    let blurred = |version: ContentVersion| {
        let mut canvas = Canvas::new();
        let blur = MaskFilter::blur(BlurStyle::Normal, 5.0).expect("a positive sigma");
        let paint = Paint::fill(Color::RED).with_mask_filter(blur);
        canvas.draw_rect(Rect::from_ltrb(100.0, 1000.0, 200.0, 2000.0), &paint);
        Arc::new(Chunk::new(RenderId::new(2), 0, version, canvas.finish()))
    };
    let squeezed = || EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(1.0, 0.1, 1.0)));
    let clip = || {
        EffectLayer::from(ClipRectLayer::hard_edge(Rect::from_ltrb(
            0.0, 0.0, 800.0, 9000.0,
        )))
    };
    // The box shows from 100 to 200 on the surface, and the blur a pixel and a half past it.
    let above = Rect::from_ltrb(140.0, 98.75, 150.0, 99.0);
    let below = Rect::from_ltrb(140.0, 201.0, 150.0, 201.25);
    let past = Rect::from_ltrb(140.0, 90.0, 150.0, 91.0);
    for (named, around, inside) in [
        ("over its boundary", vec![squeezed()], vec![]),
        ("in its content", vec![], vec![squeezed()]),
        ("over a clip of its content", vec![squeezed()], vec![clip()]),
    ] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let holder = writer.mint_node();
        let under = |effects: &[EffectLayer], fill: &dyn Fn(&mut flui_layer::ContentBuilder)| {
            let mut content = BoundaryContent::builder();
            for (at, effect) in effects.iter().enumerate() {
                content.push_effect(effect.clone(), RenderId::new(3 + at), 0);
            }
            fill(&mut content);
            for _ in effects {
                content.pop_effect();
            }
            content.finish()
        };
        let shadow = |version: ContentVersion| {
            under(&inside, &|content| {
                content.chunk(blurred(version));
            })
        };
        let version = writer.next_content_version().expect("a version");
        writer.push(publish(holder, shadow(version)));
        writer.push(publish(
            root,
            under(&around, &|content| {
                content.slot(holder);
            }),
        ));
        writer.push(place(holder, 0.0, 0.0));
        owner.apply(SURFACE).expect("a shadow under a squeeze");
        let entry = inside.len();
        for pixel in [above, below] {
            let version = owner.current();
            assert!(
                subtree_meets(version, pixel, holder),
                "{named}: a cull of {pixel:?} keeps the boundary"
            );
            assert_eq!(
                version.subtree_cull(pixel).missed(address(holder, entry)),
                0,
                "{named}: a cull of {pixel:?} keeps the shadow"
            );
        }
        assert!(
            !subtree_meets(owner.current(), past, holder),
            "{named}: a cull of {past:?} leaves the boundary"
        );
        let version = owner.writer().next_content_version().expect("a version");
        owner.writer().push(publish(holder, shadow(version)));
        owner.apply(SURFACE).expect("the shadow repaints");
        let repainted = shown(owner.patch_damage());
        owner.writer().push(place(holder, 300.0, 0.0));
        owner.apply(SURFACE).expect("the shadow moves");
        let moved = shown(owner.patch_damage());
        for (how, damage) in [("a repaint", repainted), ("a move", moved)] {
            for pixel in [above, below] {
                let pixel = DamageRect::try_covering(pixel, SURFACE.size)
                    .expect("finite")
                    .expect("on the surface");
                assert!(
                    covered(&damage, pixel),
                    "{named}: {how} damages {pixel:?}: {damage:?}"
                );
            }
            let past = DamageRect::try_covering(past, SURFACE.size)
                .expect("finite")
                .expect("on the surface");
            assert!(
                !covered(&damage, past),
                "{named}: {how} leaves {past:?}: {damage:?}"
            );
        }
    }
}

/// The rects of `damage`, none when the patch changed nothing.
pub(crate) fn shown(damage: DamageRegion) -> Vec<DamageRect> {
    match damage {
        DamageRegion::Unchanged => Vec::new(),
        other => rects(other),
    }
}

/// The root's content: one red box under a transform `layer`, the box
/// `chunk` shared by every content this builds.
fn under_transform(layer: TransformLayer, chunk: &Arc<Chunk>) -> BoundaryContent {
    let mut content = BoundaryContent::builder();
    content.push_effect(EffectLayer::from(layer), RenderId::new(1), 0);
    content.chunk(Arc::clone(chunk));
    content.pop_effect();
    content.finish()
}

/// A patch that changes only a transform's motion is one damage: the scope's
/// footprint with the pixel a moving translation carries, whichever way the
/// motion flips (ADR-0425 §3, §7). A matrix whose depth or common scale does
/// not reach the plane is a translation there too, and is carried as one.
#[test]
fn a_motion_flip_damages_the_scope_once() {
    let mut doubled = Matrix4::translation(10.25, 20.5, 0.0);
    for entry in &mut doubled.m {
        *entry *= 2.0;
    }
    for (name, matrix) in [
        ("in the plane", Matrix4::translation(10.25, 20.5, 0.0)),
        ("out of the plane", Matrix4::translation(10.25, 20.5, 5.0)),
        ("under a common scale", doubled),
    ] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let boxed = chunk(2, version, Rect::from_xywh(0.0, 0.0, 40.0, 20.0));
        writer.push(publish(
            root,
            under_transform(TransformLayer::at_rest(matrix), &boxed),
        ));
        owner
            .apply(SURFACE)
            .expect("a box under a settled translation");

        // The box lands on [10.25, 20.5, 50.25, 40.5]; moving, a pixel more on
        // every side, which covers where it was at rest.
        let carried = vec![covering(9.25, 19.5, 51.25, 41.5)];
        for (flip, layer) in [
            ("to moving", TransformLayer::moving(matrix)),
            ("to rest", TransformLayer::at_rest(matrix)),
        ] {
            let mut writer = owner.writer();
            writer.push(publish(root, under_transform(layer, &boxed)));
            owner.apply(SURFACE).expect("the motion flips");
            assert_eq!(
                rects(owner.patch_damage()),
                carried,
                "a translation {name}, {flip}"
            );
        }
    }
}

/// Under a moving translation every footprint the scene maps out grows by the
/// device pixel the engine carries it by: a chunk of the content inside the
/// layer, a child boundary placed under it, and that child repainted alone,
/// and the cull keeps the child for that pixel (ADR-0425 §3).
#[test]
fn a_moving_link_adds_a_pixel_to_every_footprint_below_it() {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let child = writer.mint_node();
    let leaf = |writer: &mut flui_layer::SceneWriter<'_>| {
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        content.chunk(chunk(3, version, Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
        content.finish()
    };
    let top = |writer: &mut flui_layer::SceneWriter<'_>, mask: Rect<f64>| {
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(TransformLayer::moving(Matrix4::translation(
                10.25, 30.5, 0.0,
            ))),
            RenderId::new(1),
            0,
        );
        content.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
        // A clip inside the moving scope that starts where the child's box
        // does: it is carried with the box, so it keeps the carried pixel.
        content.push_effect(
            EffectLayer::from(ClipRectLayer::new(
                Rect::from_xywh(100.0, 0.0, 200.0, 10.0),
                Clip::HardEdge,
            )),
            RenderId::new(4),
            0,
        );
        content.slot(child);
        content.pop_effect();
        // A shader mask inside it changes its own bounds, carried too.
        content.push_effect(
            EffectLayer::from(ShaderMaskLayer::new(
                flui_painting::paint::Shader::solid(Color::WHITE),
                BlendMode::SrcOver,
                mask,
            )),
            RenderId::new(5),
            0,
        );
        content.chunk(chunk(6, version, Rect::from_xywh(300.0, 0.0, 1.0, 1.0)));
        content.pop_effect();
        content.pop_effect();
        content.finish()
    };
    let content = leaf(&mut writer);
    writer.push(publish(child, content));
    let content = top(&mut writer, Rect::from_xywh(300.0, 0.0, 50.0, 50.0));
    writer.push(publish(root, content));
    writer.push(place(child, 100.0, 0.0));
    owner
        .apply(SURFACE)
        .expect("a box and a child under a moving translation");

    // The child's box lands on [110.25, 30.5, 120.25, 40.5], covered by
    // [110, 30, 121, 41]; the carried pixel reaches column 109.
    assert!(
        subtree_meets(
            owner.current(),
            Rect::from_ltrb(109.0, 35.0, 110.0, 36.0),
            child
        ),
        "the cull keeps the child for the carried pixel"
    );

    let mut writer = owner.writer();
    let content = top(&mut writer, Rect::from_xywh(300.0, 0.0, 50.0, 50.0));
    writer.push(publish(root, content));
    owner
        .apply(SURFACE)
        .expect("the content inside the layer repaints");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(9.25, 29.5, 31.25, 51.5)),
        "the content's chunk: {damage:?}"
    );
    assert!(
        covered(&damage, covering(309.25, 29.5, 361.25, 81.5)),
        "the shader mask's bounds: {damage:?}"
    );

    // The mask's bounds change: the effect damages its old and new extent,
    // each carried.
    let mut writer = owner.writer();
    let content = top(&mut writer, Rect::from_xywh(300.0, 0.0, 60.0, 50.0));
    writer.push(publish(root, content));
    owner.apply(SURFACE).expect("the shader mask grows");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(309.25, 29.5, 371.25, 81.5)),
        "the shader mask's extent: {damage:?}"
    );

    let mut writer = owner.writer();
    let content = leaf(&mut writer);
    writer.push(publish(child, content));
    owner.apply(SURFACE).expect("the child repaints alone");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(109.25, 29.5, 121.25, 41.5)),
        "the slotted child: {damage:?}"
    );

    let mut writer = owner.writer();
    writer.push(place(child, 190.0, 0.0));
    owner.apply(SURFACE).expect("the child moves");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(109.25, 29.5, 121.25, 41.5)),
        "the placement it leaves: {damage:?}"
    );
    assert!(
        covered(&damage, covering(199.25, 29.5, 211.25, 41.5)),
        "the placement it comes to: {damage:?}"
    );
}

/// A popup's subtree is on a surface of its own: neither its arrival nor a repaint inside it
/// damages the window, by the patch or by the tree diff (ADR-0536 §5).
///
/// Red-check: give `Layer::Popup` no link.
/// ```diff
/// src/scene/geometry/links.rs
/// -        Layer::Popup(popup) => out.push(Link::Popup(popup.page())),
/// ```
///
/// Red-check: have the differ descend into `Layer::Popup`.
/// ```diff
/// src/damage/differ.rs
/// -                Layer::Popup(_) => continue,
/// ```
#[test]
fn a_popups_subtree_reaches_nothing_of_its_window() {
    let page = Rect::from_xywh(100.0, 100.0, 200.0, 150.0);
    let popup = flui_foundation::IdMint::new().next().expect("an id");
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut child = None;
    writer.push(publish(root, BoundaryContent::builder().finish()));
    owner.apply(SURFACE).expect("an empty window");

    let mut oracle = Oracle::new();
    let _ = oracle.diff(owner.current());
    let mut paint = |arrives: bool| {
        let mut writer = owner.writer();
        let child = *child.get_or_insert_with(|| writer.mint_node());
        let version = writer.next_content_version().expect("a version");
        let mut leaf = BoundaryContent::builder();
        leaf.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
        writer.push(publish(child, leaf.finish()));
        if arrives {
            let mut top = BoundaryContent::builder();
            top.push_effect(
                EffectLayer::from(flui_layer::PopupLayer::new(popup, page)),
                RenderId::new(1),
                0,
            );
            top.slot(child);
            top.pop_effect();
            writer.push(publish(root, top.finish()));
            writer.push(place(child, 100.0, 100.0));
        }
        owner.apply(SURFACE).expect("a child under a popup");
        (owner.patch_damage(), oracle.diff(owner.current()).0)
    };
    let none = (DamageRegion::Unchanged, DamageRegion::Unchanged);
    assert_eq!(paint(true), none, "the popup opened");
    assert_eq!(paint(false), none, "its page repainted");
}

/// A repaint inside a mesh surface damages the whole viewport the scene showing it is drawn
/// over, and nothing outside it: the subtree can show anywhere on the mesh, and is not drawn at
/// its place in the boundary's space (ADR-0438). The child here is laid out across the
/// viewport's right edge and repaints a corner square inside it.
#[test]
fn a_repaint_inside_a_mesh_surface_damages_its_viewport() {
    let viewport = Rect::from_xywh(100.0, 100.0, 200.0, 150.0);
    let bounds = Rect::from_xywh(100.0, 100.0, 400.0, 80.0);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let child = writer.mint_node();
    let version = writer.next_content_version().expect("a version");
    let mut leaf = BoundaryContent::builder();
    leaf.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
    writer.push(publish(child, leaf.finish()));
    let mut top = BoundaryContent::builder();
    top.push_effect(
        EffectLayer::from(flui_layer::MeshSurfaceLayer::new(
            flui_painting::scene3d::MeshSurfaceId::mint(),
            bounds,
            viewport,
        )),
        RenderId::new(1),
        0,
    );
    top.slot(child);
    top.pop_effect();
    writer.push(publish(root, top.finish()));
    writer.push(place(child, 100.0, 100.0));
    owner.apply(SURFACE).expect("a child under a mesh surface");

    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let mut leaf = BoundaryContent::builder();
    leaf.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 10.0, 10.0)));
    writer.push(publish(child, leaf.finish()));
    owner.apply(SURFACE).expect("the child repaints");
    let damage = rects(owner.patch_damage());
    assert!(
        covered(&damage, covering(100.0, 100.0, 300.0, 250.0)),
        "the whole viewport: {damage:?}"
    );
    assert!(
        damage.iter().all(|rect| rect.left() >= 99
            && rect.top() >= 99
            && rect.right() <= 301
            && rect.bottom() <= 251),
        "nothing outside the viewport: {damage:?}"
    );
}

/// Once warm, `LayerDiffer::diff` over 200 stamped boundaries with ancestor clips, filters,
/// backdrop closures, and swapped paint order allocates zero heap blocks.
pub(crate) fn warm_layer_differ_over_200_boundaries_allocates_zero_heap() {
    use flui_foundation::testing::heap::{CountingAllocator, HeapCounts};

    assert!(
        CountingAllocator::is_installed(),
        "the layer contracts count allocations"
    );

    let root_token = ContentToken::mint();
    let tokens: Vec<ContentToken> = (0..200).map(|_| ContentToken::mint()).collect();
    let mut swapped_token = ContentToken::mint();

    let build_scene = |swap_front_pair: bool, active_token: &ContentToken| -> StampedTree {
        let mut tree = StampedTree::new(
            LayerNode::new(Layer::from(OffsetLayer::new(Offset::ZERO)))
                .with_boundary(RenderId::new(1), root_token.clone()),
        );
        let root = tree.root();
        let clipped = tree.push_child(
            root,
            LayerNode::new(Layer::from(flui_layer::ClipRectLayer::new(
                Rect::from_xywh(0.0, 0.0, 800.0, 600.0),
                flui_painting::paint::Clip::HardEdge,
            ))),
        );
        let filtered = tree.push_child(
            clipped,
            LayerNode::new(Layer::from(ImageFilterLayer::new(ImageFilter::blur(
                FilterLength::new(2.0),
            )))),
        );
        let _backdrop = tree.push_child(
            filtered,
            LayerNode::new(Layer::from(BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(1.5)),
                BlendMode::SrcOver,
                Rect::from_xywh(0.0, 0.0, 120.0, 120.0),
            ))),
        );

        let mut order: Vec<usize> = (0..200).collect();
        if swap_front_pair {
            order.swap(0, 1);
        }
        for idx in order {
            let mut canvas = Canvas::new();
            let x = f64::from((idx % 20) as u32 * 30);
            let y = f64::from((idx / 20) as u32 * 30);
            canvas.draw_rect(
                Rect::from_xywh(x, y, 24.0, 24.0),
                &flui_painting::paint::Paint::fill(flui_painting::styling::Color::RED),
            );
            let pic = canvas.finish();
            let token = if idx == 42 {
                active_token.clone()
            } else {
                tokens[idx].clone()
            };
            tree.push_child(
                filtered,
                LayerNode::new(Layer::from(PictureLayer::new(pic)))
                    .with_boundary(RenderId::new(idx + 2), token),
            );
        }
        tree
    };

    let scene_a = build_scene(false, &tokens[42]);
    let scene_b = build_scene(true, &swapped_token);
    swapped_token = ContentToken::mint();
    let scene_c = build_scene(false, &swapped_token);

    let mut differ = LayerDiffer::new(DamageMode::On { full_above: 1.0 });
    let _ = differ.diff(&scene_a, (800, 600));
    let _ = differ.diff(&scene_b, (800, 600));

    let before = HeapCounts::now();
    let r1 = differ.diff(&scene_c, (800, 600));
    let r2 = differ.diff(&scene_b, (800, 600));
    let counts = HeapCounts::now().since(before);

    assert!(
        matches!(r1, DamageRegion::Region(_)),
        "expected partial damage, got {r1:?}"
    );
    assert!(
        matches!(r2, DamageRegion::Region(_)),
        "expected partial damage, got {r2:?}"
    );
    assert_eq!(
        counts.allocations, 0,
        "warm LayerDiffer::diff over 200 boundaries must allocate 0 heap blocks, got {counts:?}"
    );
}

/// A range that ends elsewhere inside the same rectangle moves the follower
/// at its end, and both places are damaged; the same parts published again in
/// another `Arc` damage nothing.
#[test]
fn a_range_that_ends_elsewhere_damages_the_follower_at_its_end() {
    let link = LayerLink::new();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (leader, follower) = (writer.mint_node(), writer.mint_node());
    let ending =
        |x: f64| {
            let at = |x| TextBox::new(Rect::from_xywh(x, 0.0, 0.0, 10.0), TextDirection::Ltr);
            let mut content = BoundaryContent::builder();
            content.push_effect(
                EffectLayer::from(LeaderLayer::new(link, Size::new(200.0, 10.0)).with_parts(
                    Arc::new(LeaderParts::new(at(0.0), at(x), Box::new([at(0.0), at(x)]))),
                )),
                RenderId::new(1),
                0,
            );
            content.finish()
        };
    writer.push(publish(leader, ending(50.0)));
    let version = writer.next_content_version().expect("a version");
    let mut following = BoundaryContent::builder();
    following.push_effect(
        EffectLayer::from(FollowerLayer::new(link).with_leader_part(LeaderPart::End)),
        RenderId::new(2),
        0,
    );
    following.chunk(chunk(2, version, Rect::from_xywh(0.0, 0.0, 20.0, 20.0)));
    writer.push(publish(follower, following.finish()));
    let mut top = BoundaryContent::builder();
    top.slot(leader);
    top.slot(follower);
    writer.push(publish(root, top.finish()));
    owner.apply(SURFACE).expect("a follower at the range's end");

    let mut writer = owner.writer();
    writer.push(publish(leader, ending(50.0)));
    owner.apply(SURFACE).expect("the same range");
    assert_eq!(owner.patch_damage(), DamageRegion::Unchanged);

    let mut writer = owner.writer();
    writer.push(publish(leader, ending(120.0)));
    owner.apply(SURFACE).expect("the range ends elsewhere");
    let damage = rects(owner.patch_damage());
    for place in [
        covering(50.0, 0.0, 70.0, 20.0),
        covering(120.0, 0.0, 140.0, 20.0),
    ] {
        assert!(covered(&damage, place), "{place:?} in {damage:?}");
    }
}
