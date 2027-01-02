//! A boundary's stored bounds follow from the version alone, whatever
//! patches led to it, so a boundary that drew far away once weighs on no
//! later footprint (ADR-0304 §4).

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Point, Rect, Size};
use flui_foundation::testing::goals::Goals;
use flui_layer::{
    BoundaryContent, Chunk, ClipRectLayer, ContentExtent, ContentVersion, DamageRect, DamageRegion,
    EffectLayer, Entry, FollowerLayer, ImageFilterLayer, Layer, LayerLink, LeaderLayer,
    OffsetLayer, OpacityLayer, Placement, SceneError, SceneNodeId, SceneOp, SceneOwner,
    SceneVersion, Spring, SpringTrack, SubtreeBounds, TrackSample, TrackTime, TransformLayer,
    TransformTrack,
};
use flui_painting::Canvas;
use flui_painting::paint::{
    BlurStyle, FilterLength, ImageFilter, ImageSampling, ImageTransform, MaskFilter, Paint,
};
use flui_painting::styling::Color;

use crate::scene_damage::{Model, Rng, SURFACE, chunk, effect, initial, mutate, publish};

fn place(node: SceneNodeId, x: f64, y: f64) -> SceneOp {
    SceneOp::Place {
        node,
        placement: Placement::try_new(Offset::new(x, y)).expect("a finite offset"),
    }
}

fn bounds(version: &SceneVersion, node: SceneNodeId) -> SubtreeBounds {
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
/// clip spends, and a motion track, whose bound holds its whole way.
fn any_effect(rng: &mut Rng) -> EffectLayer {
    let turned = |turn: Matrix4| {
        EffectLayer::from(TransformLayer::at_rest(
            Matrix4::translation(300.0, 200.0, 0.0) * turn,
        ))
    };
    match rng.below(40) {
        0..=3 => turned(Matrix4::rotation_z(0.3)),
        4 | 5 => turned(Matrix4::rotation_z(std::f64::consts::FRAC_PI_2)),
        6..=9 => turned(quarter_turn()),
        10..=13 => mirror(),
        14..=17 => EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
            3.0,
        )))),
        18..=23 => EffectLayer::from(ClipRectLayer::hard_edge(rng.rect())),
        24 => sliding(),
        25 => EffectLayer::from(ImageFilterLayer::new(turning_filter())),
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

/// A slide on a spring from 200 pixels right and down to its rest, with no overshoot.
fn sliding() -> EffectLayer {
    let spring = Spring::try_with_damping_ratio(1.0, 400.0, 1.0).expect("a spring");
    let start = TrackTime::from_nanos(5_000_000);
    let track = SpringTrack::try_released(spring, start, TrackSample::resting(200.0), 0.0, 0.5)
        .expect("a spring track");
    EffectLayer::from(TransformLayer::tracked(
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
    let goals = Goals::new();
    let drew_back = goals.must("a boundary drew back");
    let gone = goals.must("a boundary was retired");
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
                let was = before.node(node).map(|node| node.subtree_bounds().bounds);
                if let (Some(ContentExtent::Finite(was)), ContentExtent::Finite(is)) =
                    (was, stored.bounds)
                {
                    drew_back.reach_if(was != is && was.contains_rect(&is));
                }
            }
        }
        gone.reach_if(model.gone.contains(&true));
    }
}

/// Rows of a list under the effects `over`, the outermost first, 20 pixels
/// each below the last, each showing its own rect, in a boundary the root
/// slots.
struct ListScene {
    owner: SceneOwner,
    list: SceneNodeId,
    content: Arc<BoundaryContent>,
    rows: Vec<SceneNodeId>,
    /// How wide each row is blurred, 0 for a sharp one.
    sigmas: Vec<f64>,
}

const ROW: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 100.0, 20.0);

/// A row that shows `rect`, blurred by `sigma`, 0 for a sharp one.
fn row_content(rect: Rect<f64>, sigma: f64, version: ContentVersion) -> BoundaryContent {
    let Some(blur) = MaskFilter::blur(BlurStyle::Normal, sigma) else {
        return badge_content(None, rect, version);
    };
    let mut canvas = Canvas::new();
    canvas.draw_rect(rect, &Paint::fill(Color::RED).with_mask_filter(blur));
    let mut content = BoundaryContent::builder();
    content.chunk(Arc::new(Chunk::new(
        RenderId::new(2),
        0,
        version,
        canvas.finish(),
    )));
    content.finish()
}

fn row_top(at: usize) -> f64 {
    20.0 * f64::from(u32::try_from(at).expect("a short list"))
}

impl ListScene {
    fn showing(rects: &[Rect<f64>], over: &[EffectLayer]) -> Self {
        Self::blurring(rects, over, &vec![0.0; rects.len()])
    }

    /// The rows blurred each by its own of `sigmas`.
    fn blurring(rects: &[Rect<f64>], over: &[EffectLayer], sigmas: &[f64]) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let list = writer.mint_node();
        let rows: Vec<_> = rects.iter().map(|_| writer.mint_node()).collect();
        let mut around = BoundaryContent::builder();
        around.slot(list);
        for link in over.iter().filter_map(followed) {
            around.push_effect(turned(), RenderId::new(1), 0);
            around.push_effect(
                EffectLayer::from(LeaderLayer::new(link, Size::new(10.0, 10.0))),
                RenderId::new(2),
                0,
            );
            around.pop_effect();
            around.pop_effect();
        }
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
            writer.push(publish(row, row_content(rect, sigmas[at], version)));
            writer.push(place(row, 0.0, row_top(at)));
        }
        owner.apply(SURFACE).expect("a list of rows");
        Self {
            owner,
            list,
            content,
            rows,
            sigmas: sigmas.to_vec(),
        }
    }

    /// The same rows, each slotted under the effect `over` has for it.
    fn each_under(mut self, over: impl Fn(usize) -> EffectLayer) -> Self {
        let mut content = BoundaryContent::builder();
        for (at, &row) in self.rows.iter().enumerate() {
            content.push_effect(over(at), RenderId::new(at + 1), 0);
            content.slot(row);
            content.pop_effect();
        }
        self.content = Arc::new(content.finish());
        self.owner.writer().push(SceneOp::Publish {
            node: self.list,
            content: Arc::clone(&self.content),
        });
        self.owner
            .apply(SURFACE)
            .expect("the list is painted again");
        self
    }

    /// The rows under `over`, one after another, each that `own` has an effect for under that too.
    fn rows_under(
        &self,
        over: &[EffectLayer],
        own: impl Fn(usize) -> Option<EffectLayer>,
    ) -> SceneOp {
        let mut content = BoundaryContent::builder();
        for (at, over) in (1..).zip(over) {
            content.push_effect(over.clone(), RenderId::new(at), 0);
        }
        for (at, &row) in self.rows.iter().enumerate() {
            let own = own(at);
            let under = own.is_some();
            if let Some(own) = own {
                content.push_effect(own, RenderId::new(over.len() + at + 1), 0);
            }
            content.slot(row);
            if under {
                content.pop_effect();
            }
        }
        publish(self.list, content.finish())
    }

    /// Row `at` painted as `rect`.
    fn row_as(&mut self, at: usize, rect: Rect<f64>) -> SceneOp {
        let mut writer = self.owner.writer();
        let version = writer.next_content_version().expect("a version");
        publish(self.rows[at], row_content(rect, self.sigmas[at], version))
    }

    /// Applies `ops` as one patch.
    fn patch(&mut self, ops: impl IntoIterator<Item = SceneOp>) -> Result<(), SceneError> {
        let mut writer = self.owner.writer();
        for op in ops {
            writer.push(op);
        }
        self.owner.apply(SURFACE).map(drop)
    }

    /// Repaints row `at` as `rect`.
    fn show_row(&mut self, at: usize, rect: Rect<f64>) {
        self.reads_to_show(&[(at, rect)]);
    }

    /// Repaints each row as its rect in one patch, and answers how many effects
    /// and slots bringing the stored bounds up to date read.
    fn reads_to_show(&mut self, rows: &[(usize, Rect<f64>)]) -> u64 {
        let reads = self.owner.bounds_reads();
        let mut writer = self.owner.writer();
        for &(at, rect) in rows {
            let version = writer.next_content_version().expect("a version");
            let content = row_content(rect, self.sigmas[at], version);
            writer.push(publish(self.rows[at], content));
        }
        self.owner.apply(SURFACE).expect("the rows repaint");
        self.owner.bounds_reads() - reads
    }

    /// Repaints row `at` as `rect` blurred by `sigma`, and answers what [`Self::reads_to_show`] does.
    fn reads_to_blur(&mut self, at: usize, rect: Rect<f64>, sigma: f64) -> u64 {
        self.sigmas[at] = sigma;
        self.reads_to_show(&[(at, rect)])
    }

    /// Repaints row `at` as a dot inside it turned by `degrees`, and answers what
    /// [`Self::reads_to_show`] does.
    fn reads_to_turn(&mut self, at: usize, degrees: f64) -> u64 {
        let reads = self.owner.bounds_reads();
        let mut writer = self.owner.writer();
        let version = writer.next_content_version().expect("a version");
        let turn =
            Matrix4::translation(50.0, 10.0, 0.0) * Matrix4::rotation_z(degrees.to_radians());
        let dot = Rect::from_ltrb(-3.0, -2.0, 3.0, 2.0);
        let mut content = BoundaryContent::builder();
        content.push_effect(
            EffectLayer::from(TransformLayer::at_rest(turn)),
            RenderId::new(3),
            0,
        );
        content.chunk(chunk(2, version, dot));
        content.pop_effect();
        writer.push(publish(self.rows[at], content.finish()));
        self.owner.apply(SURFACE).expect("the row turns");
        self.owner.bounds_reads() - reads
    }

    fn bounds(&self) -> SubtreeBounds {
        bounds(self.owner.current(), self.list)
    }
}

/// What `effect` follows, if it is a follower.
fn followed(effect: &EffectLayer) -> Option<LayerLink> {
    match effect.as_layer() {
        Layer::Follower(follower) => Some(follower.link()),
        _ => None,
    }
}

/// A turn that mixes the four sides of a rect.
fn turned() -> EffectLayer {
    EffectLayer::from(TransformLayer::at_rest(Matrix4::rotation_z(0.3)))
}

/// One row of a list repaints at a time, wider and then back, under every
/// kind of effect all the rows share: the list's bound is each time that of a
/// list published with its rows as they are. Under a turn or a turning filter
/// a corner of the rows' box is none of a row's, so no row answers for it. A blur in some of
/// the rows is in the list's bound as a list published at once has it.
#[test]
fn rows_under_one_effect_keep_the_lists_bound() {
    let at_rest = |matrix: Matrix4| EffectLayer::from(TransformLayer::at_rest(matrix));
    let filter = |filter: ImageFilter| EffectLayer::from(ImageFilterLayer::new(filter));
    let clip = |rect: Rect<f64>| EffectLayer::from(ClipRectLayer::hard_edge(rect));
    for (named, over) in [
        ("no effect", vec![]),
        ("a turn", vec![turned()]),
        (
            "a follower of a turned leader",
            vec![EffectLayer::from(FollowerLayer::new(LayerLink::new()))],
        ),
        ("a quarter turn", vec![at_rest(quarter_turn())]),
        ("a mirror", vec![mirror()]),
        (
            "a blur",
            vec![filter(ImageFilter::blur(FilterLength::new(3.0)))],
        ),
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
        (
            "a clip around the rows",
            vec![clip(Rect::from_ltrb(-20.0, -20.0, 150.0, 180.0))],
        ),
        (
            "a scale whose axes differ by less than a pixel shows",
            vec![at_rest(Matrix4::scaling(0.11, 0.11 * (1.0 + 1e-10), 1.0))],
        ),
        (
            "a clip under a scale whose area is past `f64`",
            vec![
                at_rest(Matrix4::scaling(1e200, 1e200, 1.0)),
                clip(Rect::from_ltrb(-50.0, -50.0, 250.0, 200.0)),
            ],
        ),
        (
            "a clip under a scale of the axes apart",
            vec![
                at_rest(Matrix4::scaling(1.0, 0.1, 1.0)),
                clip(Rect::from_ltrb(-50.0, -50.0, 250.0, 100.0)),
            ],
        ),
    ] {
        for (drawn, mut sigmas) in [
            ("sharp", [0.0; 8]),
            ("some blurred", [0.0, 0.0, 3.0, 0.0, 0.0, 3.0, 0.0, 0.0]),
        ] {
            let mut rects = [ROW; 8];
            let mut list = ListScene::blurring(&rects, &over, &sigmas);
            for (at, rect) in [
                (6, Rect::from_ltrb(200.0, 0.0, 400.0, 20.0)),
                (3, Rect::from_ltrb(200.0, 0.0, 300.0, 20.0)),
                (6, ROW),
                (3, ROW),
                (3, Rect::from_ltrb(0.0, 0.0, 200.0, 20.0)),
                (3, Rect::from_ltrb(20.0, 0.0, 60.0, 20.0)),
                (0, Rect::from_ltrb(40.0, 8.0, 50.0, 12.0)),
                (7, Rect::from_ltrb(40.0, 8.0, 50.0, 12.0)),
            ] {
                rects[at] = rect;
                list.show_row(at, rect);
                assert_eq!(
                    list.bounds(),
                    ListScene::blurring(&rects, &over, &sigmas).bounds(),
                    "{named}, {drawn}: row {at} shows {rect:?}"
                );
            }
            for (at, sigma) in [
                (2, 5.0),
                (5, 4.0),
                (4, 6.0),
                (2, 2.0),
                (4, 4.5),
                (4, 0.0),
                (5, 0.0),
                (2, 0.0),
                (3, 1.0),
            ] {
                sigmas[at] = sigma;
                list.reads_to_blur(at, rects[at], sigma);
                assert_eq!(
                    list.bounds(),
                    ListScene::blurring(&rects, &over, &sigmas).bounds(),
                    "{named}, {drawn}: row {at} is blurred by {sigma}"
                );
            }
        }
    }
}

/// Rows each moved by an effect of their own: a row that drew back from the
/// side it alone held leaves the list the side the others reach, and what a row
/// beside it draws is read where its own effect puts it.
#[test]
fn rows_under_effects_of_their_own_keep_the_lists_bound() {
    let moved = |at: usize| {
        let x = if at == 3 { 50.0 } else { 0.0 };
        EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(x, 0.0, 0.0)))
    };
    let mut rects = [ROW; 8];
    let mut list = ListScene::showing(&rects, &[]).each_under(moved);
    for (at, right) in [(3, 90.0), (3, 20.0), (4, 30.0), (3, 100.0)] {
        rects[at] = Rect::from_ltrb(0.0, 0.0, right, 20.0);
        list.show_row(at, rects[at]);
        assert_eq!(
            list.bounds(),
            ListScene::showing(&rects, &[]).each_under(moved).bounds(),
            "row {at} is {right} wide"
        );
    }
}

/// A row under a filter that draws nothing (a collapsed panel under a blur) holds the filter's kernel
/// alone. A clip over the rows spends it on what the others draw, so moving
/// the row leaves the list the bound it is published with there.
#[test]
fn a_row_that_draws_nothing_leaves_the_lists_clip_its_kernel() {
    let clip = Rect::from_ltrb(30.0, 5.0, 300.0, 75.0);
    let collapsed_at = |x: f64| {
        let mut list = ListScene::blurring(
            &[ROW; 4],
            &[EffectLayer::from(ClipRectLayer::hard_edge(clip))],
            &[3.0, 0.0, 0.0, 0.0],
        );
        let mut writer = list.owner.writer();
        let version = writer.next_content_version().expect("a version");
        let shadow = row_content(ROW, 3.0, version);
        let mut panel = BoundaryContent::builder();
        for (at, over) in (3..).zip([
            EffectLayer::from(ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(
                3.0,
            )))),
            EffectLayer::from(ClipRectLayer::hard_edge(Rect::ZERO)),
        ]) {
            panel.push_effect(over, RenderId::new(at), 0);
        }
        for entry in shadow.entries() {
            if let Entry::Chunk { chunk, .. } = entry {
                panel.chunk(Arc::clone(chunk));
            }
        }
        writer.push(publish(list.rows[0], panel.finish()));
        writer.push(place(list.rows[0], x, 0.0));
        list.owner.apply(SURFACE).expect("the first row collapses");
        list
    };
    let mut list = collapsed_at(0.0);
    let collapsed = bounds(list.owner.current(), list.rows[0]);
    assert_eq!(collapsed.bounds, ContentExtent::Finite(Rect::ZERO));
    assert!(collapsed.kernel > 0.0, "{collapsed:?}");
    list.owner.writer().push(place(list.rows[0], 5.0, 0.0));
    list.owner.apply(SURFACE).expect("the collapsed row moves");
    assert_eq!(list.bounds(), collapsed_at(5.0).bounds());
    assert_eq!(list.bounds().bounds, ContentExtent::Finite(clip));
}

/// Magnifiers whose product is past what `f64` holds leave a boundary under them unbounded, and
/// so does a scale that takes one row's blur past it, whether the row grew there or was published so.
#[test]
fn a_reach_past_f64_is_none() {
    let huge = ImageFilter::Transform {
        transform: ImageTransform::try_new(1e150, 0.0, 0.0, 1e150, 0.0, 0.0)
            .expect("a scale with a finite inverse"),
        sampling: ImageSampling::Linear,
    };
    let huge = ImageFilter::Compose(vec![huge; 3]);
    for sigma in [0.0, 3.0] {
        let over = [EffectLayer::from(ImageFilterLayer::new(huge.clone()))];
        let list = ListScene::blurring(&[ROW], &over, &[sigma]).bounds();
        assert_eq!(list.bounds, ContentExtent::Unbounded, "blurred by {sigma}");
    }

    let over = [EffectLayer::from(TransformLayer::at_rest(
        Matrix4::scaling(1e300, 1e300, 1.0),
    ))];
    let mut sigmas = [1e6, 1e7, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    let mut list = ListScene::blurring(&[ROW; 8], &over, &sigmas);
    assert_ne!(list.bounds().bounds, ContentExtent::Unbounded);
    sigmas[0] = 1e9;
    list.reads_to_blur(0, ROW, 1e9);
    let fresh = ListScene::blurring(&[ROW; 8], &over, &sigmas).bounds();
    assert_eq!(list.bounds(), fresh);
    assert_eq!(fresh.bounds, ContentExtent::Unbounded);
}

/// A mirror about the block axis.
fn mirror() -> EffectLayer {
    EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(-1.0, 1.0, 1.0)))
}

/// A long list keeps what runs of its rows draw between one fold and the next. Rows that repaint,
/// move and go back, one at a time and half the list at once, with patches refused and followers
/// moved between them, leave its bound that of a list published with its rows as they are.
#[test]
fn a_long_list_keeps_its_bound_as_its_rows_change() {
    let link = LayerLink::new();
    let clip = Rect::from_ltrb(-20.0, 40.0, 260.0, 5_000.0);
    // Rows under effects of their own stand between the others, so a run of slots under one
    // parent begins and ends anywhere among the blocks.
    type Between = fn(usize) -> bool;
    let everywhere: Between = |_| false;
    let some: Between = |at| (90..110).contains(&at) || at == 200;
    let goals = Goals::new();
    let drew_back = goals.must("a row alone reached as far, and drew back");
    let moved = goals.must("a row moved");
    let half = goals.must("half the rows changed at once");
    let refused = goals.must("a patch was refused");
    let painted = goals.must("the list was painted again");
    for (seed, (named, over, between)) in (1..).zip([
        ("no effect", vec![], everywhere),
        ("some rows under their own effect", vec![], some),
        (
            "a clip and a mirror",
            vec![EffectLayer::from(ClipRectLayer::hard_edge(clip)), mirror()],
            some,
        ),
        (
            "a follower",
            vec![EffectLayer::from(FollowerLayer::new(link))],
            some,
        ),
        ("a turn", vec![turned()], everywhere),
    ]) {
        let mut rng = Rng(seed);
        let mut rects = vec![ROW; 300];
        let mut left = vec![0.0; rects.len()];
        // Each stands out on a side of its own, so a run that took it for a row beside it
        // would lose that side.
        let own = |at| {
            let (x, y) = match at {
                90 => (0.0, -7_000.0),
                109 => (0.0, 9_000.0),
                200 => (-300.0, 0.0),
                _ => (0.0, 0.0),
            };
            between(at).then(|| {
                EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(x, y, 0.0)))
            })
        };
        let mut list = ListScene::showing(&rects, &over);
        list.patch([list.rows_under(&over, own)])
            .expect("a list of rows");
        for step in 0..120 {
            let any = rng.below(rects.len());
            // One of a few rows, so that the widest is often the one that changes.
            let few = any % 5 * 60 + 7;
            let wide = Rect::from_ltrb(0.0, 0.0, 100.0 + 10.0 * f64::from(step % 7), 20.0);
            let other = if rects[few] == ROW { wide } else { ROW };
            match rng.below(12) {
                0..=6 => {
                    let reach = rects[few].right();
                    let as_far = rects.iter().filter(|rect| rect.right() >= reach).count();
                    drew_back.reach_if(as_far == 1 && other.right() < reach);
                    rects[few] = other;
                    list.show_row(few, other);
                }
                7 | 8 => {
                    moved.reach();
                    left[any] = if left[any] == 0.0 { -35.0 } else { 0.0 };
                    list.patch([place(list.rows[any], left[any], row_top(any))])
                        .expect("the row moves");
                }
                9 => {
                    half.reach();
                    let narrow = Rect::from_ltrb(0.0, 0.0, 40.0 + f64::from(step % 40), 20.0);
                    let most: Vec<_> = (0..rects.len() * 2 / 3).map(|at| (at, narrow)).collect();
                    rects[..most.len()].fill(narrow);
                    list.reads_to_show(&most);
                }
                10 => {
                    refused.reach();
                    let gone = list.owner.writer().mint_node();
                    let shown = list.row_as(any, wide);
                    let far = place(list.rows[any], 900.0, 0.0);
                    let retire = SceneOp::Retire { node: gone };
                    list.patch([shown, far, retire])
                        .expect_err("there is no such node to retire");
                }
                _ => {
                    painted.reach();
                    rects[few] = other;
                    let shown = list.row_as(few, other);
                    list.patch([shown, list.rows_under(&over, own)])
                        .expect("the list and a row are painted");
                }
            }
            let mut fresh = ListScene::showing(&rects, &over);
            let moved = left.iter().enumerate().filter(|(_, left)| **left != 0.0);
            let moved: Vec<_> = moved
                .map(|(at, &left)| place(fresh.rows[at], left, row_top(at)))
                .chain([fresh.rows_under(&over, own)])
                .collect();
            fresh.patch(moved).expect("a list of rows");
            assert_eq!(list.bounds(), fresh.bounds(), "{named}, step {step}");
        }
    }
}

/// The rows of a long list under one effect and those after it share a block of its runs: each
/// draws where its own effects put it once a row alone at the top draws back.
#[test]
fn a_run_across_the_end_of_an_effect_keeps_both_sides() {
    let mut list = ListScene::showing(&vec![ROW; 600], &[]);
    let aside = EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(
        -300.0, 0.0, 0.0,
    )));
    let mut content = BoundaryContent::builder();
    for (at, &row) in list.rows.iter().enumerate() {
        if at == 100 {
            content.push_effect(aside.clone(), RenderId::new(1), 0);
        } else if at == 500 {
            content.pop_effect();
        }
        content.slot(row);
    }
    // The row that alone reaches so far stands after the effect, in the block it ends in.
    let far = place(list.rows[505], 900.0, row_top(505));
    list.patch([publish(list.list, content.finish()), far])
        .expect("some rows under an effect");
    let shown = |top| ContentExtent::Finite(Rect::from_ltrb(-300.0, top, 1_000.0, 12_000.0));
    for _ in 0..3 {
        list.show_row(10, Rect::from_ltrb(0.0, -800.0, 100.0, 20.0));
        assert_eq!(list.bounds().bounds, shown(-600.0));
        list.show_row(10, ROW);
        assert_eq!(list.bounds().bounds, shown(0.0));
    }
}

/// More long lists than have their runs kept, their widest rows drawing back in turn: each
/// list's bound is that of its own rows, whichever list was read last where its runs stand.
#[test]
fn long_lists_past_those_kept_keep_their_own_bounds() {
    const LISTS: usize = 11;
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut around = BoundaryContent::builder();
    let mut lists = Vec::new();
    // Lists of several lengths, each with a width of its own.
    for at in 0..LISTS {
        let list = writer.mint_node();
        around.slot(list);
        let across = 100.0 + row_top(at);
        let rows: Vec<_> = (0..64 + at * 9).map(|_| writer.mint_node()).collect();
        let mut content = BoundaryContent::builder();
        for (at, &row) in rows.iter().enumerate() {
            content.slot(row);
            let version = writer.next_content_version().expect("a version");
            let rect = Rect::from_ltrb(0.0, 0.0, across, 20.0);
            writer.push(publish(row, row_content(rect, 0.0, version)));
            writer.push(place(row, 0.0, row_top(at)));
        }
        writer.push(publish(list, content.finish()));
        lists.push((list, rows, across));
    }
    writer.push(publish(root, around.finish()));
    owner.apply(SURFACE).expect("the lists");
    for round in 0..6 {
        for (list, rows, across) in &lists {
            for wider in [500.0, 0.0] {
                let mut writer = owner.writer();
                let version = writer.next_content_version().expect("a version");
                let rect = Rect::from_ltrb(0.0, 0.0, across + wider, 20.0);
                let row = rows[(round * 13) % rows.len()];
                writer.push(publish(row, row_content(rect, 0.0, version)));
                owner.apply(SURFACE).expect("the row repaints");
                assert_eq!(
                    bounds(owner.current(), *list).bounds,
                    ContentExtent::Finite(Rect::from_ltrb(
                        0.0,
                        0.0,
                        across + wider,
                        row_top(rows.len())
                    )),
                    "round {round}, {} rows, {wider} wider",
                    rows.len()
                );
            }
        }
    }
}

/// What the first fold of a list of `rows` rows under `effects` effects reads: a long one's
/// rows once for its runs, then the effects and one run of all the rows.
fn folded(rows: usize, effects: usize) -> u64 {
    let runs = if rows < 64 { 0 } else { effects + 1 };
    u64::try_from(rows + effects + runs).expect("a short list")
}

/// What a patch reads of a list. A scroll reads one chain in either version,
/// however many rows it places. A row that repaints while a neighbour holds
/// what it gives up has that neighbour read and no content folded but its own,
/// under whatever takes a side to a side. Its list is folded when it alone
/// held a side, or when a clip cuts it away: a long one over runs of its rows, so all its rows
/// are read the first time and one run of them from then on. An effect update folds its content
/// and reads no slot to attach or detach a child; a content painted again reads
/// its slots before and after.
#[test]
fn a_patch_over_a_list_reads_only_what_it_has_to() {
    let inset = Rect::from_ltrb(0.0, 0.0, 90.0, 20.0);
    let wide = Rect::from_ltrb(0.0, 0.0, 200.0, 20.0);
    let faded = |alpha: f64| EffectLayer::from(OpacityLayer::new(alpha));
    let scrolled = |clip: Rect<f64>| {
        vec![
            EffectLayer::from(ClipRectLayer::hard_edge(clip)),
            EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(
                20.0, 10.0, 0.0,
            ))),
        ]
    };
    for rows in [40, 400] {
        let shown = vec![ROW; rows];
        for (named, over) in [
            ("an opacity", vec![faded(1.0)]),
            (
                "a quarter turn",
                vec![EffectLayer::from(TransformLayer::at_rest(quarter_turn()))],
            ),
            ("a mirror", vec![mirror()]),
            (
                "an offset",
                vec![EffectLayer::from(OffsetLayer::new(Offset::new(20.0, 10.0)))],
            ),
            (
                "a clip over a move",
                scrolled(Rect::from_ltrb(0.0, 0.0, 500.0, 9_000.0)),
            ),
        ] {
            let mut list = ListScene::showing(&shown, &over);
            let entries = u64::try_from(rows + over.len()).expect("a short list");
            assert_eq!(
                list.reads_to_show(&[(rows / 2, inset)]),
                1,
                "{rows} rows under {named}: the row beside holds the side"
            );
            assert_eq!(
                list.reads_to_show(&[(rows / 4, inset), (rows / 4 + 1, inset)]),
                1 + 2,
                "{rows} rows under {named}: a row beside that changed is stepped over"
            );
            assert_eq!(
                list.reads_to_show(&[(rows / 2, wide)]),
                1,
                "{named}: a row reaches out, and the root, of one slot, is folded"
            );
            assert_eq!(
                list.reads_to_show(&[(rows / 2, inset)]),
                8 + folded(rows, over.len()) + 1,
                "{rows} rows under {named}: no row near holds what it alone reached"
            );
            // Again and again: the runs of a long list are read by then.
            for _ in 0..2 {
                list.reads_to_show(&[(rows / 2, wide)]);
                // One neighbour on each side is asked first, four where no runs are kept.
                let (beside, read) = if rows < 64 {
                    (8, entries)
                } else {
                    (
                        2,
                        16 + u64::try_from(over.len() + 1).expect("a few effects"),
                    )
                };
                assert_eq!(
                    list.reads_to_show(&[(rows / 2, inset)]),
                    beside + read + 1,
                    "{rows} rows under {named}: the row draws back again"
                );
            }
        }

        let window = scrolled(Rect::from_ltrb(0.0, 0.0, 500.0, 90.0));
        let mut list = ListScene::showing(&shown, &window);
        assert_eq!(
            list.reads_to_show(&[(rows / 2, inset)]),
            folded(rows, window.len()),
            "{rows} rows, one of them outside its list's clip"
        );

        let mut list = ListScene::showing(&shown, &[]).each_under(|_| faded(1.0));
        assert_eq!(
            list.reads_to_show(&[(rows / 2, inset)]),
            2,
            "{rows} rows each under an opacity: its own, then the row beside"
        );

        let mut list = ListScene::showing(&shown, &[faded(1.0)]);
        let most: Vec<_> = (0..=rows / 2).map(|at| (at, inset)).collect();
        assert_eq!(
            list.reads_to_show(&most),
            u64::try_from(rows + 1).expect("a short list"),
            "half of {rows} rows repaint: their list is folded once"
        );

        // Half the entries of a content is where a change is left to the fold: a child
        // short of it is taken alone, whose own reach answers, and one more is not.
        for (over, changed, read) in [
            (vec![faded(1.0)], rows / 2, 0),
            (vec![], rows / 2, rows),
            (vec![], rows / 2 - 1, 0),
        ] {
            let mut list = ListScene::showing(&shown, &over);
            let changed: Vec<_> = (0..changed).map(|at| (at, wide)).collect();
            assert_eq!(
                list.reads_to_show(&changed),
                u64::try_from(read + 1).expect("a short list"),
                "{} of {rows} rows reach out, under {} effects",
                changed.len(),
                over.len()
            );
        }

        // A shadow that grows frame by frame reads the root alone, and one that draws in while a
        // row beside is blurred as wide reads that one: the widest alone leaves its list to be folded.
        let mut sigmas = vec![3.0; rows];
        sigmas[0] = 6.0;
        let mut list = ListScene::blurring(&shown, &[faded(1.0)], &sigmas);
        for (at, sigma, read, named) in [
            (rows / 2, 4.0, 0, "grows under a wider one"),
            (rows / 2, 8.0, 1, "grows to the widest"),
            (rows / 2, 9.0, 1, "grows as the widest"),
            (1, 1.0, 0, "draws in beside the widest"),
            (
                rows / 2,
                5.0,
                8 + folded(rows, 1) + 1,
                "alone was the widest",
            ),
            (1, 0.0, 0, "is blurred no more"),
            (rows / 2 - 1, 6.0, 0, "grows as wide as the widest"),
            (rows / 2, 6.0, 0, "grows as wide as the widest"),
            (rows / 2, 5.0, 1, "draws in beside one blurred as wide"),
        ] {
            assert_eq!(
                list.reads_to_blur(at, ROW, sigma),
                read,
                "one of {rows} rows {named}"
            );
        }

        // A dot that turns on in its row keeps how far a turned pixel stands beside it, so each
        // angle reads its own effect alone; upright again, it alone held that.
        let mut list = ListScene::showing(&shown, &[faded(1.0)]);
        for (degrees, read, named) in [
            (
                10.0,
                2,
                "begins to turn: the row beside is read, the root folded",
            ),
            (45.0, 0, "turns on"),
            (
                80.0,
                0,
                "turns past the angle that mixes its sides the most",
            ),
            (0.0, 8 + folded(rows, 1) + 1, "stands upright again"),
        ] {
            assert_eq!(
                list.reads_to_turn(rows / 2, degrees),
                1 + read,
                "one of {rows} rows {named}"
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
            1,
            "{rows} rows of one list: its chain, the same before and after"
        );

        let folded = list.owner.bounds_reads();
        list.owner.writer().push(SceneOp::Publish {
            node: list.list,
            content: Arc::clone(&list.content),
        });
        list.owner.apply(SURFACE).expect("the list stands");
        assert_eq!(
            list.owner.bounds_reads(),
            folded,
            "a content published again as it is is not folded"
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

/// A clip that cuts away whole what is under it keeps in a stored bound the strip of itself
/// nearest to that, however far the two are apart: a scale above the node, which the bound does
/// not know, may put both in one device pixel. The strip is a unit of the clip's space wide.
#[test]
fn a_stored_bound_keeps_the_strip_of_a_clip_nearest_to_what_it_cuts() {
    let scaled =
        |x: f64, y: f64| EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(x, y, 1.0)));
    let clip_from = |left: f64| {
        EffectLayer::from(ClipRectLayer::hard_edge(Rect::from_ltrb(
            left, 0.0, 300.0, 20.0,
        )))
    };
    for (named, over, kept) in [
        (
            "half a unit apart",
            vec![clip_from(100.5)],
            Rect::from_ltrb(100.5, 0.0, 101.5, 20.0),
        ),
        (
            "far apart",
            vec![clip_from(250.0)],
            Rect::from_ltrb(250.0, 0.0, 251.0, 20.0),
        ),
        (
            "under half the size",
            vec![scaled(0.5, 0.5), clip_from(102.5)],
            Rect::from_ltrb(51.25, 0.0, 51.75, 10.0),
        ),
        (
            "under twice the size",
            vec![scaled(2.0, 2.0), clip_from(100.75)],
            Rect::from_ltrb(201.5, 0.0, 203.5, 40.0),
        ),
        (
            "over what a scale under the clip moves",
            vec![clip_from(50.5), scaled(0.5, 0.5)],
            Rect::from_ltrb(50.5, 0.0, 51.5, 10.0),
        ),
        (
            "under a quarter turn and a mirror",
            vec![
                mirror(),
                EffectLayer::from(TransformLayer::at_rest(quarter_turn())),
                clip_from(100.5),
            ],
            Rect::from_ltrb(0.0, 100.5, 20.0, 101.5),
        ),
    ] {
        let list = ListScene::showing(&[ROW], &over);
        assert_eq!(list.bounds().bounds, ContentExtent::Finite(kept), "{named}");
    }
    // Of a blur the clip keeps what of its reach lies in it.
    let window = Rect::from_ltrb(50.5, -40.0, 300.0, 90.0);
    for (sigma, kept) in [
        (0.0, Rect::from_ltrb(50.5, 0.0, 100.0, 20.0)),
        (3.0, Rect::from_ltrb(50.5, -10.0, 110.0, 30.0)),
    ] {
        let clip = EffectLayer::from(ClipRectLayer::hard_edge(window));
        let list = ListScene::blurring(&[ROW], &[clip], &[sigma]);
        assert_eq!(list.bounds().bounds, ContentExtent::Finite(kept));
    }
    let turned_by_a_leader = EffectLayer::from(FollowerLayer::new(LayerLink::new()));
    let follows = ListScene::showing(&[ROW], &[turned_by_a_leader, clip_from(100.5)]).bounds();
    let turns = ListScene::showing(&[ROW], &[turned(), clip_from(100.5)]).bounds();
    let beside = (follows.turned, turns.turned);
    let (ContentExtent::Finite(follows), ContentExtent::Finite(turns)) =
        (follows.bounds, turns.bounds)
    else {
        panic!("{follows:?} and {turns:?} are bounded");
    };
    assert!(
        follows.expand(1e-9).contains_rect(&turns) && turns.expand(1e-9).contains_rect(&follows),
        "a follower's turn keeps of the clip what the same turn keeps: {follows:?}, {turns:?}"
    );
    // A turn over the clip changes nothing it keeps: how far a turned pixel stands beside that is
    // told in pixels.
    let strip = Rect::from_ltrb(100.5, 0.0, 101.5, 20.0);
    let strip = Matrix4::rotation_z(0.3).transform_rect(&strip);
    assert!(
        strip.expand(1e-9).contains_rect(&turns) && turns.expand(1e-9).contains_rect(&strip),
        "{turns:?} is not the turned strip {strip:?}"
    );
    assert_eq!(beside, (0.5, 0.5), "half a pixel under a turn at rest");
}

/// How far a turned pixel can stand beside what a clip left is kept beside the bound in device
/// pixels, so no scale above the node says anything of it: half a pixel for a turn that scales both
/// axes alike, more under a map that stretches one direction more than another, and as much under a
/// track that turns as at the worst of its angles.
#[test]
fn how_far_a_turned_pixel_stands_is_kept_in_pixels() {
    let scaled =
        |x: f64, y: f64| EffectLayer::from(TransformLayer::at_rest(Matrix4::scaling(x, y, 1.0)));
    let spinning = || {
        let spring = Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring");
        let start = TrackTime::from_nanos(5_000_000);
        let angle = SpringTrack::try_released(
            spring,
            start,
            TrackSample {
                value: 0.0,
                velocity: 0.0,
            },
            1.0,
            0.001,
        )
        .expect("a spring track");
        let track = TransformTrack::rotation(angle.into(), Point::ZERO);
        EffectLayer::from(TransformLayer::tracked(Matrix4::IDENTITY, track))
    };
    let clip = || {
        EffectLayer::from(ClipRectLayer::hard_edge(Rect::from_ltrb(
            50.5, 0.0, 300.0, 20.0,
        )))
    };
    let magnified = || {
        let filter = ImageFilter::try_magnify(Point::ZERO, 3.0).expect("a finite magnifier");
        EffectLayer::from(ImageFilterLayer::new(filter))
    };
    for (named, over, pixels) in [
        ("upright", vec![scaled(4.0, 1.0), clip()], 0.0),
        ("a turn", vec![turned(), clip()], 0.5),
        ("a turn of what a clip did not cut", vec![turned()], 0.5),
        (
            "a thumbnail of a turn",
            vec![scaled(0.1, 0.1), turned(), clip()],
            0.5,
        ),
        (
            "a turn stretched",
            vec![scaled(4.0, 1.0), turned(), clip()],
            2.0,
        ),
        ("a turn over a turn", vec![turned(), turned(), clip()], 1.5),
        ("a turn under a clip", vec![clip(), turned(), clip()], 0.5),
        ("a turn magnified", vec![magnified(), turned(), clip()], 1.5),
        ("a track that turns", vec![spinning(), clip()], 0.5),
        (
            "a track over a turn",
            vec![spinning(), turned(), clip()],
            1.5,
        ),
    ] {
        let list = ListScene::showing(&[ROW], &over);
        assert_eq!(list.bounds().turned, pixels, "{named}");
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
    over: Option<EffectLayer>,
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
    fn new(over: Option<EffectLayer>) -> Self {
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

/// A badge that slides on a motion track draws along its track and nowhere
/// else: moving the page two boundaries above it repaints that, not the
/// window, at whatever tick the badge is shown, and only the badge once the
/// track is gone.
///
/// Red-check: follow the track with `Link::Everywhere` in `layer_links`.
/// ```diff
/// src/scene/geometry/links.rs
/// -                out.push(Link::Swept(sweep));
/// +                let _ = sweep;
/// +                out.push(Link::Everywhere);
/// ```
#[test]
fn a_track_leaves_its_ancestors_bounded() {
    let mut scene = Scene::new(Some(sliding()));
    assert_eq!(
        rects(scene.move_page()),
        // The pixel a moving translation carries is on each side.
        [covering(59.0, 59.0, 281.0, 271.0)],
        "the badge's way at the page's old and its new place"
    );

    let mut scene = Scene::new(Some(sliding()));
    scene.show_badge(BADGE);
    assert_eq!(
        rects(scene.move_page()),
        [covering(60.0, 60.0, 80.0, 70.0)],
        "the badge at rest at its old and its new place"
    );
}

/// A badge that drew across the page once and then drew back leaves the
/// boundaries above it as small as itself.
#[test]
fn a_child_that_drew_back_shrinks_its_ancestors() {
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
#[test]
fn an_effect_update_still_holds_its_children() {
    let shifted =
        |dx: f64| EffectLayer::from(TransformLayer::moving(Matrix4::translation(dx, 0.0, 0.0)));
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
