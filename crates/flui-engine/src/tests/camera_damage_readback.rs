//! Partial frames of a scene with a card seen through a camera (ADR-0437), drawn from the damage
//! the scene owner publishes and compared with the same version drawn in full.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect};
use flui_layer::{
    BackdropFilterLayer, BoundaryContent, Chunk, ClipPathLayer, ClipRectLayer, CrossingLayer,
    DamageRegion, EffectLayer, FullReason, ImageFilterLayer, OpacityLayer, Placement, PlanePart,
    Scene, SceneNodeId, SceneOp, SceneOwner, SceneWriter, SurfaceKey, TransformLayer,
};
use flui_painting::paint::{BlendMode, Clip, FilterLength, ImageFilter, Paint, Path, TileMode};
use flui_painting::{Canvas, styling::Color};

use super::support::renderer_or_skip;
use crate::frame::damage::FramePlan;
use crate::{headless::HeadlessRenderer, tests::retained_capture::RetainedCapture};

const SIDE: u32 = 192;
const SURFACE: SurfaceKey = SurfaceKey::new((SIDE, SIDE), flui_foundation::SurfaceGeneration::ZERO);
/// The card, in the space of its layer.
const CARD: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 90.0, 70.0);
/// The oval that moves on it, in its own node.
const ICON: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 14.0, 10.0);

/// The clip some cards have.
const CUT: Rect<f64> = Rect::from_ltrb(8.3, 6.7, 71.2, 55.4);

/// Numbers that look drawn at random and are the same in every run.
struct Rng(u64);

impl Rng {
    /// The next number between `low` and `high`.
    fn between(&mut self, low: f64, high: f64) -> f64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut bits = self.0;
        bits = (bits ^ (bits >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        bits = (bits ^ (bits >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        low + (high - low) * ((bits ^ (bits >> 31)) >> 11) as f64 / (1_u64 << 53) as f64
    }
}

/// A turn about a line through the card's middle, seen from `distance`.
fn turned(about_x: f64, about_y: f64, distance: f64) -> Matrix4 {
    let mut camera = Matrix4::IDENTITY;
    camera.m[11] = -1.0 / distance;
    let (x, y) = (CARD.center().x, CARD.center().y);
    Matrix4::translation(x, y, 0.0)
        * camera
        * Matrix4::rotation_x(about_x)
        * Matrix4::rotation_y(about_y)
        * Matrix4::translation(-x, -y, 0.0)
}

/// What stands between the page and the box, outermost first.
fn effects(rng: &mut Rng, case: u64, turn: f64) -> Vec<EffectLayer> {
    let mut effects = vec![EffectLayer::from(TransformLayer::at_rest(
        Matrix4::translation(rng.between(20.0, 80.0), rng.between(20.0, 80.0), 0.0)
            * Matrix4::rotation_z(rng.between(-0.6, 0.6))
            * Matrix4::scaling(rng.between(0.6, 1.5), rng.between(0.6, 1.5), 1.0),
    ))];
    if case % 4 == 1 {
        effects.push(EffectLayer::from(ClipRectLayer::new(
            Rect::from_ltrb(10.0, 5.0, 80.0, 60.0),
            Clip::AntiAlias,
        )));
    }
    if case % 4 == 2 {
        effects.push(EffectLayer::from(TransformLayer::moving(turned(
            0.3,
            0.0,
            rng.between(200.0, 500.0),
        ))));
    }
    effects.push(EffectLayer::from(TransformLayer::at_rest(turned(
        rng.between(-0.9, 0.9),
        turn,
        rng.between(120.0, 500.0),
    ))));
    if case % 3 == 1 {
        effects.push(EffectLayer::from(ClipRectLayer::new(CUT, Clip::AntiAlias)));
    }
    if case % 3 == 2 {
        let sigma = FilterLength::new(rng.between(1.0, 4.0));
        effects.push(EffectLayer::from(ImageFilterLayer::new(
            ImageFilter::blur_with_tile_mode(sigma, sigma, TileMode::Decal),
        )));
    }
    effects
}

/// Stripes over the window with a page on them, in a node of its own, that holds the card.
struct Page {
    owner: SceneOwner,
    parts: Parts,
}

/// What a patch of a [`Page`] names.
struct Parts {
    page: SceneNodeId,
    icon: SceneNodeId,
    stripes: Arc<Chunk>,
    card: Arc<Chunk>,
    /// Glass over the card and the icon, on the card.
    glass: Option<EffectLayer>,
}

impl Page {
    fn new(effects: &[EffectLayer], at: Offset) -> Self {
        Self::under(&[], effects, at)
    }

    /// The page with `glass` on its card.
    fn glazed(glass: EffectLayer, effects: &[EffectLayer], at: Offset) -> Self {
        Self::holding(Some(glass), &[], effects, at)
    }

    /// The page under `over`.
    fn under(over: &[EffectLayer], effects: &[EffectLayer], at: Offset) -> Self {
        Self::holding(None, over, effects, at)
    }

    fn holding(
        glass: Option<EffectLayer>,
        over: &[EffectLayer],
        effects: &[EffectLayer],
        at: Offset,
    ) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let (page, icon) = (writer.mint_node(), writer.mint_node());
        let stripes = drawn(&mut writer, 1, |canvas| {
            for y in (0..SIDE).step_by(8) {
                let color = if y % 16 == 0 {
                    Color::GREEN
                } else {
                    Color::WHITE
                };
                canvas.draw_rect(
                    Rect::from_xywh(0.0, f64::from(y), f64::from(SIDE), 8.0),
                    &Paint::fill(color),
                );
            }
        });
        let card = drawn(&mut writer, 2, |canvas| {
            canvas.draw_rect(CARD, &Paint::fill(Color::BLUE));
        });
        let boxed = drawn(&mut writer, 3, |canvas| {
            canvas.draw_oval(ICON, &Paint::fill(Color::RED));
        });
        let mut content = BoundaryContent::builder();
        content.chunk(boxed);
        writer.push(SceneOp::Publish {
            node: icon,
            content: Arc::new(content.finish()),
        });
        let parts = Parts {
            page,
            icon,
            stripes,
            card,
            glass,
        };
        parts.publish(&mut writer, effects);
        parts.publish_root(&mut writer, over);
        parts.place(&mut writer, at);
        owner.apply(SURFACE).expect("the page applies");
        Self { owner, parts }
    }
}

impl Parts {
    /// Queues the root with the page under `over`.
    fn publish_root(&self, writer: &mut SceneWriter<'_>, over: &[EffectLayer]) {
        self.publish_root_with(writer, over, None);
    }

    /// [`Self::publish_root`], with `mark` on the stripes under the page.
    fn publish_root_with(
        &self,
        writer: &mut SceneWriter<'_>,
        over: &[EffectLayer],
        mark: Option<Arc<Chunk>>,
    ) {
        let mut content = BoundaryContent::builder();
        content.chunk(Arc::clone(&self.stripes));
        if let Some(mark) = mark {
            content.chunk(mark);
        }
        for (at, effect) in (40..).zip(over) {
            content.push_effect(effect.clone(), RenderId::new(at), 0);
        }
        content.slot(self.page);
        let node = writer.current().root();
        writer.push(SceneOp::Publish {
            node,
            content: Arc::new(content.finish()),
        });
    }

    /// Queues the page with the card under `effects`.
    fn publish(&self, writer: &mut SceneWriter<'_>, effects: &[EffectLayer]) {
        let mut content = BoundaryContent::builder();
        for (at, effect) in (10..).zip(effects) {
            content.push_effect(effect.clone(), RenderId::new(at), 0);
        }
        content.chunk(Arc::clone(&self.card));
        content.slot(self.icon);
        if let Some(glass) = &self.glass {
            content.push_effect(glass.clone(), RenderId::new(30), 0);
        }
        writer.push(SceneOp::Publish {
            node: self.page,
            content: Arc::new(content.finish()),
        });
    }

    fn place(&self, writer: &mut SceneWriter<'_>, at: Offset) {
        Self::put(writer, self.icon, at);
    }

    fn put(writer: &mut SceneWriter<'_>, node: SceneNodeId, at: Offset) {
        let placement = Placement::try_new(at).expect("a finite offset");
        writer.push(SceneOp::Place { node, placement });
    }
}

impl Page {
    /// Applies what `change` queues, draws it as the frame its damage asks for over the frame
    /// before, and answers whether that frame was a partial one and whether it shows what a full
    /// one does.
    fn drawn_alike(
        &mut self,
        renderer: &HeadlessRenderer,
        change: impl FnOnce(&Parts, &mut SceneWriter<'_>),
    ) -> (bool, Vec<(u32, u32)>) {
        let capture = || renderer.retained_capture((SIDE, SIDE)).expect("capture");
        let mut kept = capture();
        self.draw(&mut kept, DamageRegion::Full(FullReason::FirstFrame));
        // The second frame warms the caches a partial one reads.
        kept.mark_dirty(Rect::from_ltrb(191.0, 0.0, 192.0, 1.0));
        kept.render_scene(&Scene::from_version(self.owner.current().clone()))
            .expect("the warm-up renders");
        change(&self.parts, &mut self.owner.writer());
        self.owner.apply(SURFACE).expect("the change applies");
        let damage = self.owner.patch_damage();
        self.draw(&mut kept, damage);
        let partial = matches!(kept.last_plan(), Some(FramePlan::RetainedPartial(_)));
        let mut whole = capture();
        self.draw(&mut whole, DamageRegion::Full(FullReason::FirstFrame));
        let [one, other] =
            [&mut kept, &mut whole].map(|capture| capture.read_rgba().expect("readback"));
        // The scissor of a partial frame cuts the triangles of the card, and WARP places what is on them anew: 2
        // levels in one pixel of 1.8 million. Real cards are within 1.
        let differ = (0..SIDE * SIDE)
            .filter(|&at| {
                let at = (at * 4) as usize;
                (at..at + 4).any(|channel| one[channel].abs_diff(other[channel]) > 2)
            })
            .map(|at| (at % SIDE, at / SIDE))
            .collect();
        (partial, differ)
    }

    fn draw(&self, capture: &mut RetainedCapture, damage: DamageRegion) {
        capture.apply_damage(damage);
        capture
            .render_scene(&Scene::from_version(self.owner.current().clone()))
            .expect("the frame renders");
    }
}

fn drawn(writer: &mut SceneWriter<'_>, owner: usize, draw: impl FnOnce(&mut Canvas)) -> Arc<Chunk> {
    let version = writer.next_content_version().expect("a content version");
    let mut canvas = Canvas::new();
    draw(&mut canvas);
    Arc::new(Chunk::new(
        RenderId::new(owner),
        0,
        version,
        canvas.finish(),
    ))
}

/// An oval that moves on a card under a camera, and a card that turns, are drawn by a partial frame
/// as a full one draws them, under turns, scales, clips and blurs around the camera and on the card.
#[test]
fn a_partial_frame_of_a_card_under_a_camera_draws_what_a_full_one_does() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut partial = 0;
    for case in 0..24 {
        let mut rng = Rng(case);
        let turn = rng.between(-0.9, 0.9);
        let mut at = || Offset::new(rng.between(0.0, 76.0), rng.between(0.0, 60.0));
        let (from, to) = (at(), at());
        let around = effects(&mut Rng(100 + case), case, turn);
        let mut page = Page::new(&around, from);
        let (part, differ) = page.drawn_alike(&renderer, |parts, writer| parts.place(writer, to));
        assert!(
            differ.is_empty(),
            "case {case}, the oval moves: {} pixels differ, {:?} first",
            differ.len(),
            differ[0]
        );
        partial += usize::from(part);
        let turned = effects(&mut Rng(100 + case), case, turn + 0.5);
        let (part, differ) = page.drawn_alike(&renderer, |parts, writer| {
            parts.publish(writer, &turned);
        });
        assert!(
            differ.is_empty(),
            "case {case}, the card turns: {} pixels differ, {:?} first",
            differ.len(),
            differ[0]
        );
        partial += usize::from(part);
    }
    assert!(partial >= 24, "only {partial} of 48 frames were partial");
}

/// The flat picture of a card is drawn on a grid of its own, so a pixel of it can show ink that
/// stands past the edge of a clip on the card, by less than its width. An oval put there shows, and
/// partial frames draw it come and gone as full ones do.
#[test]
fn a_card_shows_ink_just_past_its_clip() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    // The clip ends where a pixel around the card does, and inside one of the picture.
    let clip = Rect::from_ltrb(8.0, 6.0, 71.5, 55.0);
    let effects = [
        EffectLayer::from(TransformLayer::at_rest(Matrix4::translation(
            40.5, 50.0, 0.0,
        ))),
        EffectLayer::from(TransformLayer::at_rest(turned(0.0, -0.9, 150.0))),
        EffectLayer::from(ClipRectLayer::new(clip, Clip::HardEdge)),
    ];
    let away = Offset::new(clip.right() + 20.0, 30.0);
    let past = Offset::new(clip.right() + 0.05, 30.0);
    let shows = |page: &Page| {
        let mut whole = renderer
            .retained_capture((SIDE, SIDE))
            .expect("a capture of the page");
        page.draw(&mut whole, DamageRegion::Full(FullReason::FirstFrame));
        whole.read_rgba().expect("readback")
    };
    let mut page = Page::new(&effects, away);
    let without = shows(&page);
    let (partial, differ) = page.drawn_alike(&renderer, |parts, writer| parts.place(writer, past));
    assert!(partial, "the oval comes: a whole frame");
    assert!(differ.is_empty(), "the oval comes: {differ:?} differ");
    let with = shows(&page);
    let most = (without.iter().zip(&with))
        .map(|(one, other)| one.abs_diff(*other))
        .max();
    // 27 on lavapipe.
    assert!(most >= Some(10), "the oval shows by {most:?}");
    let (partial, differ) = page.drawn_alike(&renderer, |parts, writer| parts.place(writer, away));
    assert!(partial, "the oval leaves: a whole frame");
    assert!(differ.is_empty(), "the oval leaves: {differ:?} differ");
}

/// What a frame changes of a page.
type Change<'a> = &'a dyn Fn(&Parts, &mut SceneWriter<'_>);

/// A page that holds a card fades, slides and is mapped otherwise as a whole. No bound of it is
/// stored, and the partial frame of where its parts show draws what a full one does, at every scale
/// of the page, under a clip around it and under a blur above it.
#[test]
fn a_partial_frame_of_a_page_that_holds_a_card_draws_what_a_full_one_does() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut partial = 0;
    for case in 0..24 {
        let mut rng = Rng(200 + case);
        let turn = rng.between(-0.9, 0.9);
        let around = effects(&mut rng, case, turn);
        let scale = [0.05, 0.3, 0.6][case as usize % 3];
        let map = Matrix4::translation(rng.between(10.0, 60.0), rng.between(10.0, 60.0), 0.0)
            * Matrix4::rotation_z(rng.between(-0.5, 0.5))
            * Matrix4::scaling(scale, scale * rng.between(0.7, 1.3), 1.0);
        let window = Rect::from_ltrb(4.0, 4.0, rng.between(90.0, 188.0), 188.0);
        let over = |alpha: f64, by: f64| {
            let mut over = vec![EffectLayer::from(OpacityLayer::new(alpha))];
            if case % 2 == 1 {
                let clip = ClipRectLayer::new(window, Clip::AntiAlias);
                over.insert(0, EffectLayer::from(clip));
            }
            let map = Matrix4::translation(by, 0.0, 0.0) * map;
            if case % 5 == 2 {
                let sigma = FilterLength::new(3.0);
                let blur = ImageFilter::blur_with_tile_mode(sigma, sigma, TileMode::Decal);
                over.push(EffectLayer::from(ImageFilterLayer::new(blur)));
            }
            over.push(EffectLayer::from(TransformLayer::at_rest(map)));
            over
        };
        let at = Offset::new(rng.between(0.0, 76.0), rng.between(0.0, 60.0));
        let slid = Offset::new(rng.between(5.0, 30.0), rng.between(-20.0, 20.0));
        let mut page = Page::under(&over(1.0, 0.0), &around, at);
        let changes: [(&str, Change<'_>); 3] = [
            ("fades", &|parts, writer| {
                parts.publish_root(writer, &over(0.4, 0.0));
            }),
            ("slides", &|parts, writer| {
                Parts::put(writer, parts.page, slid);
            }),
            ("is mapped", &|parts, writer| {
                parts.publish_root(writer, &over(0.4, 11.3));
            }),
        ];
        for (named, change) in changes {
            let (part, differ) = page.drawn_alike(&renderer, change);
            assert!(
                differ.is_empty(),
                "case {case}, the page {named}: {} pixels differ, {:?} first",
                differ.len(),
                differ[0]
            );
            partial += usize::from(part);
        }
    }
    assert!(partial >= 48, "only {partial} of 72 frames were partial");
}

/// Glass on a card shows the part of the card under it blurred. An oval that moves under it, beside
/// it and out of it, and a mark that appears on the page behind the card, are drawn by a partial
/// frame as by a full one: the glass reads what is on the card, and all of it is drawn anew where
/// what it reads changed.
#[test]
fn a_partial_frame_of_glass_on_a_card_draws_what_a_full_one_does() {
    let Some(renderer) = renderer_or_skip() else {
        return;
    };
    let mut partial = 0;
    for case in 0..96 {
        let mut rng = Rng(300 + case);
        let turn = rng.between(-0.9, 0.9);
        // From the 24th case on the card stands over an edge of the window, on every other of them over
        // an edge of a clip too, which itself may go past the window, and from the 72nd on it is drawn
        // in two parts, as a plane that goes through another is.
        let mut around = effects(&mut rng, case, turn);
        if case >= 24 {
            let past = [(-90.0, 0.0), (0.0, -90.0), (90.0, 0.0), (0.0, 90.0)][(case % 4) as usize];
            let aside = Matrix4::translation(past.0, past.1, 0.0);
            around.insert(0, EffectLayer::from(TransformLayer::at_rest(aside)));
        }
        if case >= 24 && case % 2 == 1 {
            let right = if case % 4 == 1 { 150.0 } else { 250.5 };
            let clip = Rect::from_ltrb(40.0, 40.0, right, 150.0);
            around.insert(
                0,
                EffectLayer::from(ClipRectLayer::new(clip, Clip::AntiAlias)),
            );
        }
        if case >= 72 {
            let middle = rng.between(70.0, 120.0);
            let part = |place, left: f64, right: f64| {
                let half = Path::rectangle(Rect::from_ltrb(left, -50.0, right, 250.0));
                PlanePart::new(place, vec![ClipPathLayer::hard_edge(half)])
            };
            let parts = vec![part(1, -50.0, middle), part(0, middle, 250.0)];
            around.insert(0, EffectLayer::from(CrossingLayer::plane(parts)));
            around.insert(0, EffectLayer::from(CrossingLayer::space()));
        }
        let sigma = FilterLength::new(rng.between(1.0, 9.0));
        let glass = EffectLayer::from(BackdropFilterLayer::new(
            ImageFilter::blur(sigma),
            BlendMode::SrcOver,
            Rect::from_ltrb(20.0, 14.0, rng.between(40.0, 80.0), 52.0),
        ));
        let mut at = || Offset::new(rng.between(0.0, 76.0), rng.between(0.0, 60.0));
        let (from, to, under) = (at(), at(), Offset::new(24.0, 20.0));
        let mark = Rect::from_xywh(at().dx + 40.0, at().dy + 40.0, 12.0, 12.0);
        let mut page = Page::glazed(glass, &around, from);
        let changes: [(&str, Change<'_>); 3] = [
            ("the oval moves", &|parts, writer| parts.place(writer, to)),
            ("the oval goes under it", &|parts, writer| {
                parts.place(writer, under);
            }),
            ("a mark appears behind", &|parts, writer| {
                let mark = drawn(writer, 9, |canvas| {
                    canvas.draw_rect(mark, &Paint::fill(Color::RED));
                });
                parts.publish_root_with(writer, &[], Some(mark));
            }),
        ];
        for (named, change) in changes {
            let (part, differ) = page.drawn_alike(&renderer, change);
            assert!(
                differ.is_empty(),
                "case {case}, {named}: {} pixels differ, {:?} first",
                differ.len(),
                differ[0]
            );
            partial += usize::from(part);
        }
    }
    assert!(partial >= 130, "only {partial} of 288 frames were partial");
}
