//! A boundary's stored bounds follow from the version alone, whatever
//! patches led to it, so a boundary that drew far away once weighs on no
//! later footprint (ADR-0304 §4).

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{
    BoundaryContent, Bounds, ClipRectLayer, ContentVersion, DamageRect, DamageRegion, Effect,
    FullReason, ImageFilterLayer, OpacityLayer, Placement, SceneError, SceneNodeId, SceneOp,
    SceneOwner, SceneVersion, Spring, SpringTrack, TrackSample, TrackTime, TransformLayer,
    TransformTrack,
};
use flui_painting::paint::{ImageFilter, ImageSampling, ImageTransform};

use crate::scene_damage::{Model, Rng, SURFACE, chunk, effect, initial, mutate, publish};

fn place(node: SceneNodeId, x: f64, y: f64) -> SceneOp {
    SceneOp::Place {
        node,
        placement: Placement::try_new(Offset::new(x, y)).expect("a finite offset"),
    }
}

fn bounds(version: &SceneVersion, node: SceneNodeId) -> (Bounds, f64) {
    version.node(node).expect("a live node").subtree_bounds()
}

/// A turn by a quarter, exactly: `Matrix4::rotation_z` leaves a rounding of
/// the cosine where this has 0, and mixes a rect's sides by that much.
fn quarter_turn() -> Matrix4 {
    Matrix4::new(
        0.0, 1.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    )
}

/// The effects a bound crosses in every way a chain has: those the full diff
/// bounds, two turns, an exact quarter turn, a mirror, a blur, whose kernel a
/// clip spends, and a motion track, under which nothing has a bound.
fn any_effect(rng: &mut Rng) -> Effect {
    let turned = |turn: Matrix4| {
        Effect::from(TransformLayer::at_rest(
            Matrix4::translation(300.0, 200.0, 0.0) * turn,
        ))
    };
    match rng.below(40) {
        0..=3 => turned(Matrix4::rotation_z(0.3)),
        4 | 5 => turned(Matrix4::rotation_z(std::f64::consts::FRAC_PI_2)),
        6..=9 => turned(quarter_turn()),
        10..=13 => mirror(),
        14..=17 => Effect::from(ImageFilterLayer::new(ImageFilter::blur(3.0))),
        18..=23 => Effect::from(ClipRectLayer::hard_edge(rng.rect())),
        24 => sliding(),
        25 => Effect::from(ImageFilterLayer::new(turning_filter())),
        _ => effect(rng),
    }
}

/// A filter that shows its source turned.
fn turning_filter() -> ImageFilter {
    let (sin, cos) = 0.3_f64.sin_cos();
    ImageFilter::Transform {
        transform: ImageTransform::try_new(cos, sin, -sin, cos, 0.0, 0.0)
            .expect("a turn has an inverse"),
        sampling: ImageSampling::Linear,
    }
}

/// A slide on a spring, whose place no bound knows while it runs.
fn sliding() -> Effect {
    let spring = Spring::try_with_damping_ratio(1.0, 400.0, 1.0).expect("a spring");
    let start = TrackTime::from_nanos(5_000_000);
    let track = SpringTrack::try_released(spring, start, TrackSample::resting(200.0), 0.0, 0.5)
        .expect("a spring track");
    Effect::from(TransformLayer::tracked(
        Matrix4::IDENTITY,
        TransformTrack::translation(track.into(), track.into()),
    ))
}

/// `model`'s scene, placed as `version` places it, published by one patch of
/// an owner of its own.
fn afresh(model: &Model, version: &SceneVersion) -> (SceneOwner, Vec<SceneNodeId>) {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let mut ids = vec![writer.current().root()];
    ids.resize_with(model.ids.len(), || writer.mint_node());
    let copy = model.over(ids.clone());
    for (at, &node) in ids.iter().enumerate() {
        if model.gone[at] {
            continue;
        }
        writer.push(publish(node, copy.content(at)));
        writer.push(SceneOp::Place {
            node,
            placement: version
                .node(model.ids[at])
                .expect("a live node")
                .placement(),
        });
    }
    owner.apply(SURFACE).expect("the model applies afresh");
    (owner, ids)
}

/// Random trees under every kind of effect, changed by random patches that
/// repaint, move, add and retire boundaries: after each, every boundary's
/// stored bounds and kernel are those of an owner that published the same
/// scene in one patch.
pub(crate) fn stored_bounds_are_a_function_of_the_version() {
    let mut drew_back = 0_u32;
    let mut gone = 0_usize;
    for case in 0..4_000_u64 {
        let seed = 0x3C6E_F372_FE94_F82B ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut rng = Rng(seed);
        let mut owner = SceneOwner::new();
        let mut model = Model::reshaped(any_effect, 24);
        initial(&mut rng, &mut owner, &mut model);
        for step in 0..6 {
            let before = owner.current().clone();
            mutate(&mut rng, &mut owner, &mut model, false);
            let version = owner.current();
            let (fresh, ids) = afresh(&model, version);
            for (at, (&node, &again)) in model.ids.iter().zip(&ids).enumerate() {
                if model.gone[at] {
                    continue;
                }
                let stored = bounds(version, node);
                assert_eq!(
                    stored,
                    bounds(fresh.current(), again),
                    "case {case} (seed {seed:#x}) step {step}: node {node:?}"
                );
                let was = before.node(node).map(|node| node.subtree_bounds().0);
                if let (Some(Bounds::Finite(was)), Bounds::Finite(is)) = (was, stored.0) {
                    drew_back += u32::from(was != is && was.contains_rect(&is));
                }
            }
        }
        gone += model.gone.iter().filter(|gone| **gone).count();
    }
    assert!(drew_back > 0, "no boundary ever drew back");
    assert!(gone > 0, "no boundary was ever retired");
}

/// Rows of a list under the effects `over`, the outermost first, 20 pixels
/// each below the last, each showing its own rect, in a boundary the root
/// slots.
struct ListScene {
    owner: SceneOwner,
    list: SceneNodeId,
    content: Arc<BoundaryContent>,
    rows: Vec<SceneNodeId>,
}

const ROW: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 100.0, 20.0);

fn row_top(at: usize) -> f64 {
    20.0 * f64::from(u32::try_from(at).expect("a short list"))
}

impl ListScene {
    fn showing(rects: &[Rect<f64>], over: &[Effect]) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let list = writer.mint_node();
        let rows: Vec<_> = rects.iter().map(|_| writer.mint_node()).collect();
        let mut around = BoundaryContent::builder();
        around.slot(list);
        writer.push(publish(root, around.finish()));
        let mut content = BoundaryContent::builder();
        for (at, over) in (1..).zip(over) {
            content.push_effect(over.clone(), RenderId::new(at), 0);
        }
        for &row in &rows {
            content.slot(row);
        }
        let content = Arc::new(content.finish());
        writer.push(SceneOp::Publish {
            node: list,
            content: Arc::clone(&content),
        });
        for (at, (&row, &rect)) in rows.iter().zip(rects).enumerate() {
            let version = writer.next_content_version().expect("a version");
            writer.push(publish(row, badge_content(None, rect, version)));
            writer.push(place(row, 0.0, row_top(at)));
        }
        owner.apply(SURFACE).expect("a list of rows");
        Self {
            owner,
            list,
            content,
            rows,
        }
    }

    /// Repaints row `at` as `rect`.
    fn show_row(&mut self, at: usize, rect: Rect<f64>) {
        let mut writer = self.owner.writer();
        let version = writer.next_content_version().expect("a version");
        writer.push(publish(self.rows[at], badge_content(None, rect, version)));
        self.owner.apply(SURFACE).expect("a row repaints");
    }

    fn bounds(&self) -> (Bounds, f64) {
        bounds(self.owner.current(), self.list)
    }
}

/// One row of a list repaints at a time, wider and then back, under every
/// kind of effect all the rows share: the list's bound is each time that of a
/// list published with its rows as they are. Under a turn or a turning filter
/// a corner of the rows' box is none of a row's, so no row answers for it.
pub(crate) fn rows_under_one_effect_keep_the_lists_bound() {
    let at_rest = |matrix: Matrix4| Effect::from(TransformLayer::at_rest(matrix));
    let filter = |filter: ImageFilter| Effect::from(ImageFilterLayer::new(filter));
    let clip = |rect: Rect<f64>| Effect::from(ClipRectLayer::hard_edge(rect));
    let turn = Matrix4::rotation_z(0.3);
    for (named, over) in [
        ("no effect", vec![]),
        ("a turn", vec![at_rest(turn)]),
        ("a quarter turn", vec![at_rest(quarter_turn())]),
        ("a mirror", vec![mirror()]),
        ("a blur", vec![filter(ImageFilter::blur(3.0))]),
        ("a turning filter", vec![filter(turning_filter())]),
        (
            "a clip across the rows",
            vec![clip(Rect::from_ltrb(30.0, 5.0, 300.0, 155.0))],
        ),
        (
            "a clip between the rows",
            vec![clip(Rect::from_ltrb(150.0, 30.0, 180.0, 60.0))],
        ),
        (
            "a clip over a move, as a scrolled viewport has them",
            vec![
                clip(Rect::from_ltrb(0.0, 0.0, 250.0, 100.0)),
                at_rest(Matrix4::translation(40.0, -50.0, 0.0)),
            ],
        ),
    ] {
        let mut rects = [ROW; 8];
        let mut list = ListScene::showing(&rects, &over);
        for (at, rect) in [
            (6, Rect::from_ltrb(200.0, 0.0, 400.0, 20.0)),
            (3, Rect::from_ltrb(200.0, 0.0, 300.0, 20.0)),
            (6, ROW),
            (3, ROW),
            (3, Rect::from_ltrb(20.0, 0.0, 60.0, 20.0)),
            (0, Rect::from_ltrb(40.0, 8.0, 50.0, 12.0)),
            (7, Rect::from_ltrb(40.0, 8.0, 50.0, 12.0)),
        ] {
            rects[at] = rect;
            list.show_row(at, rect);
            assert_eq!(
                list.bounds(),
                ListScene::showing(&rects, &over).bounds(),
                "{named}: row {at} shows {rect:?}"
            );
        }
    }
}

/// A mirror about the block axis.
fn mirror() -> Effect {
    Effect::from(TransformLayer::at_rest(Matrix4::scaling(-1.0, 1.0, 1.0)))
}

/// Rows placed anew read one chain in either version, however many they are.
/// A row that repaints while its neighbours hold what it gives up has no
/// content folded but its own, under whatever takes a side to a side; one that
/// alone held a side has its list folded once. An effect update folds its
/// content and reads no slot to attach or detach a child.
pub(crate) fn a_patch_reads_no_more_of_a_longer_list() {
    let inset = Rect::from_ltrb(0.0, 0.0, 90.0, 20.0);
    let faded = |alpha: f64| Effect::from(OpacityLayer::new(alpha));
    for rows in [40, 400] {
        let shown = vec![ROW; rows];
        for (named, over) in [
            ("an opacity", vec![faded(1.0)]),
            (
                "a quarter turn",
                vec![Effect::from(TransformLayer::at_rest(quarter_turn()))],
            ),
            ("a mirror", vec![mirror()]),
            (
                "a clip over a move",
                vec![
                    Effect::from(ClipRectLayer::hard_edge(Rect::from_ltrb(
                        0.0, 0.0, 500.0, 9_000.0,
                    ))),
                    Effect::from(TransformLayer::at_rest(Matrix4::translation(
                        20.0, 10.0, 0.0,
                    ))),
                ],
            ),
        ] {
            let mut list = ListScene::showing(&shown, &over);
            let entries = u64::try_from(rows + over.len()).expect("a short list");
            let folded = |list: &mut ListScene, rect| {
                let reads = list.owner.bounds_reads();
                list.show_row(rows / 2, rect);
                list.owner.bounds_reads() - reads
            };
            assert_eq!(folded(&mut list, inset), 0, "{rows} rows under {named}");
            let wide = Rect::from_ltrb(0.0, 0.0, 200.0, 20.0);
            assert_eq!(
                folded(&mut list, wide),
                1,
                "{named}: a row reaches out, and only the root, of one slot, is read anew"
            );
            assert_eq!(
                folded(&mut list, inset),
                entries + 1,
                "{named}: the one row that reached so far draws back"
            );
        }

        let mut list = ListScene::showing(&shown, &[faded(1.0)]);
        let slots = u64::try_from(rows).expect("a short list");
        let chains = list.owner.placed_chains();
        let mut writer = list.owner.writer();
        for (at, &row) in list.rows.iter().enumerate() {
            writer.push(place(row, 0.0, row_top(at) - 5.0));
        }
        list.owner.apply(SURFACE).expect("the list scrolls");
        assert_eq!(
            list.owner.placed_chains() - chains,
            2,
            "{rows} rows of one list: its chain before and after"
        );

        let (read, folded) = (list.owner.slot_reads(), list.owner.bounds_reads());
        let (effect, _) = list.content.effect_layers().next().expect("the opacity");
        let mut writer = list.owner.writer();
        let updated = writer
            .with_effects(&list.content, [(effect, faded(0.5))])
            .expect("an effect entry");
        writer.push(SceneOp::Publish {
            node: list.list,
            content: updated,
        });
        list.owner.apply(SURFACE).expect("the list fades");
        assert_eq!(list.owner.slot_reads(), read, "{rows} rows fade");
        assert_eq!(list.owner.bounds_reads() - folded, slots + 1);

        let mut again = BoundaryContent::builder();
        for &row in &list.rows {
            again.slot(row);
        }
        list.owner.writer().push(publish(list.list, again.finish()));
        list.owner
            .apply(SURFACE)
            .expect("the list is painted again");
        assert_eq!(
            list.owner.slot_reads() - read,
            2 * slots,
            "a content painted again is read before and after"
        );
    }
}

/// A page boundary holding a card boundary holding a badge boundary, each
/// 20 pixels in from the last, with `over` above the badge's own paint.
struct Scene {
    owner: SceneOwner,
    page: SceneNodeId,
    badge: SceneNodeId,
}

const BADGE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 10.0, 10.0);

fn badge_content(
    over: Option<Effect>,
    rect: Rect<f64>,
    version: ContentVersion,
) -> BoundaryContent {
    let mut content = BoundaryContent::builder();
    if let Some(over) = over {
        content.push_effect(over, RenderId::new(1), 0);
    }
    content.chunk(chunk(2, version, rect));
    content.finish()
}

impl Scene {
    fn new(over: Option<Effect>) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let (page, card, badge) = (writer.mint_node(), writer.mint_node(), writer.mint_node());
        for (parent, child) in [(root, page), (page, card), (card, badge)] {
            let mut content = BoundaryContent::builder();
            content.slot(child);
            writer.push(publish(parent, content.finish()));
        }
        let version = writer.next_content_version().expect("a version");
        writer.push(publish(badge, badge_content(over, BADGE, version)));
        for node in [page, card, badge] {
            writer.push(place(node, 20.0, 20.0));
        }
        owner
            .apply(SURFACE)
            .expect("a page over a card over a badge");
        Self { owner, page, badge }
    }

    /// Repaints the badge as `rect`, and nothing above it.
    fn show_badge(&mut self, rect: Rect<f64>) {
        let mut writer = self.owner.writer();
        let version = writer.next_content_version().expect("a version");
        writer.push(publish(self.badge, badge_content(None, rect, version)));
        self.owner.apply(SURFACE).expect("the badge repaints");
    }

    /// The damage of moving the page alone, by ten pixels to the right.
    fn move_page(&mut self) -> DamageRegion {
        self.owner.writer().push(place(self.page, 30.0, 20.0));
        self.owner.apply(SURFACE).expect("the page moves");
        self.owner.patch_damage()
    }
}

fn rects(damage: DamageRegion) -> Vec<DamageRect> {
    match damage {
        DamageRegion::Region(region) => region.rects().to_vec(),
        other => panic!("expected a region, got {other:?}"),
    }
}

fn covering(l: f64, t: f64, r: f64, b: f64) -> DamageRect {
    DamageRect::try_covering(Rect::from_ltrb(l, t, r, b), SURFACE.size)
        .expect("finite")
        .expect("on the surface")
}

/// Once a badge that slid on a motion track has settled, moving the page two
/// boundaries above it repaints the badge's old and new place, not the
/// window; while it slides the page has no bound.
pub(crate) fn a_settled_track_leaves_its_ancestors_bounded() {
    let mut scene = Scene::new(Some(sliding()));
    assert_eq!(
        scene.move_page(),
        DamageRegion::Full(FullReason::Unbounded),
        "a tracked badge can land anywhere"
    );

    let mut scene = Scene::new(Some(sliding()));
    scene.show_badge(BADGE);
    assert_eq!(
        rects(scene.move_page()),
        [covering(60.0, 60.0, 80.0, 70.0)],
        "the settled badge at its old and its new place"
    );
}

/// A badge that drew across the page once and then drew back leaves the
/// boundaries above it as small as itself.
pub(crate) fn a_child_that_drew_back_shrinks_its_ancestors() {
    let mut scene = Scene::new(None);
    scene.show_badge(Rect::from_ltrb(0.0, 0.0, 700.0, 500.0));
    scene.show_badge(BADGE);
    assert_eq!(
        rects(scene.move_page()),
        [covering(60.0, 60.0, 80.0, 70.0)],
        "the badge as it is now at both places"
    );
}

/// An effect update attaches and detaches nothing: retiring a child its
/// content still slots in the same patch is refused, and a later repaint that
/// drops the slot lets the child go.
pub(crate) fn an_effect_update_still_holds_its_children() {
    let shifted =
        |dx: f64| Effect::from(TransformLayer::moving(Matrix4::translation(dx, 0.0, 0.0)));
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let child = writer.mint_node();
    let mut content = BoundaryContent::builder();
    let effect = content.push_effect(shifted(0.0), RenderId::new(1), 0);
    content.slot(child);
    content.pop_effect();
    let content = Arc::new(content.finish());
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::clone(&content),
    });
    let version = writer.next_content_version().expect("a version");
    let mut own = BoundaryContent::builder();
    own.chunk(chunk(2, version, BADGE));
    writer.push(publish(child, own.finish()));
    owner.apply(SURFACE).expect("a root over a child");

    let mut writer = owner.writer();
    let updated = writer
        .with_effects(&content, [(effect, shifted(5.0))])
        .expect("an effect entry");
    writer.push(SceneOp::Publish {
        node: root,
        content: updated,
    });
    writer.push(SceneOp::Retire { node: child });
    assert_eq!(
        owner.apply(SURFACE).err(),
        Some(SceneError::RetiredInUse(child))
    );

    let mut writer = owner.writer();
    let updated = writer
        .with_effects(&content, [(effect, shifted(5.0))])
        .expect("an effect entry");
    writer.push(SceneOp::Publish {
        node: root,
        content: updated,
    });
    owner.apply(SURFACE).expect("the effect update alone");
    let parent = |owner: &SceneOwner| {
        let node = owner.current().node(child).expect("a live child");
        node.parent()
    };
    assert_eq!(parent(&owner), Some(root));

    let mut writer = owner.writer();
    writer.push(publish(root, BoundaryContent::builder().finish()));
    writer.push(SceneOp::Retire { node: child });
    owner.apply(SURFACE).expect("a child no slot names retires");
}
