//! A boundary's stored bounds follow from the version alone, whatever
//! patches led to it, so a boundary that drew far away once weighs on no
//! later footprint (ADR-0304 §4).

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{
    BoundaryContent, Bounds, ClipRectLayer, ContentVersion, DamageRect, DamageRegion, Effect,
    FullReason, ImageFilterLayer, Placement, SceneError, SceneNodeId, SceneOp, SceneOwner,
    SceneVersion, Spring, SpringTrack, TrackSample, TrackTime, TransformLayer, TransformTrack,
};
use flui_painting::paint::ImageFilter;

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

/// The effects a bound crosses in every way a chain has: those the full diff
/// bounds, a turn, a quarter turn, a mirror, and a blur, whose kernel a clip
/// spends.
fn any_effect(rng: &mut Rng) -> Effect {
    let turned = |radians: f64| {
        Effect::from(TransformLayer::at_rest(
            Matrix4::translation(300.0, 200.0, 0.0) * Matrix4::rotation_z(radians),
        ))
    };
    match rng.below(9) {
        0 => turned(0.3),
        1 => turned(std::f64::consts::FRAC_PI_2),
        2 => Effect::from(TransformLayer::at_rest(Matrix4::scaling(-1.0, 1.0, 1.0))),
        3 => Effect::from(ImageFilterLayer::new(ImageFilter::blur(3.0))),
        4 => Effect::from(ClipRectLayer::hard_edge(rng.rect())),
        _ => effect(rng),
    }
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
        writer.push(publish(node, copy.content(at)));
    }
    for (&from, &to) in model.ids.iter().zip(&ids) {
        writer.push(SceneOp::Place {
            node: to,
            placement: version.node(from).expect("a live node").placement(),
        });
    }
    owner.apply(SURFACE).expect("the model applies afresh");
    (owner, ids)
}

/// Random trees under every kind of effect, changed by random patches: after
/// each, every boundary's stored bounds and kernel are those of an owner that
/// published the same scene in one patch.
pub(crate) fn stored_bounds_are_a_function_of_the_version() {
    let mut drew_back = 0_u32;
    for case in 0..4_000_u64 {
        let seed = 0x3C6E_F372_FE94_F82B ^ (case + 1).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let mut rng = Rng(seed);
        let mut owner = SceneOwner::new();
        let mut model = Model::of(any_effect, 24);
        initial(&mut rng, &mut owner, &mut model);
        for step in 0..6 {
            let before = owner.current().clone();
            mutate(&mut rng, &mut owner, &mut model, false);
            let version = owner.current();
            let (fresh, ids) = afresh(&model, version);
            for (&node, &again) in model.ids.iter().zip(&ids) {
                let stored = bounds(version, node);
                assert_eq!(
                    stored,
                    bounds(fresh.current(), again),
                    "case {case} (seed {seed:#x}) step {step}: node {node:?}"
                );
                if let (Bounds::Finite(was), Bounds::Finite(is)) =
                    (bounds(&before, node).0, stored.0)
                {
                    drew_back += u32::from(was != is && was.contains_rect(&is));
                }
            }
        }
    }
    assert!(drew_back > 0, "no boundary ever drew back");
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
    let spring = Spring::try_with_damping_ratio(1.0, 400.0, 1.0).expect("a spring");
    let start = TrackTime::from_nanos(5_000_000);
    let track = SpringTrack::try_released(spring, start, TrackSample::resting(200.0), 0.0, 0.5)
        .expect("a spring track");
    let sliding = || {
        Effect::from(TransformLayer::tracked(
            Matrix4::IDENTITY,
            TransformTrack::translation(track.into(), track.into()),
        ))
    };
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
