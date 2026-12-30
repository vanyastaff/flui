//! What a patch damages under a layer with a perspective: the box the camera shows the change in
//! (ADR-0437), whatever stands around the layer and in it.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_layer::{
    BoundaryContent, ClipRectLayer, DamageRect, DamageRegion, Effect, FollowerLayer, FullReason,
    ImageFilterLayer, LayerLink, LeaderLayer, OffsetLayer, SceneNodeId, SceneOwner, SceneWriter,
    TransformLayer,
};
use flui_painting::paint::{Clip, FilterLength, ImageFilter, TileMode};

use crate::scene_cull::address;
use crate::scene_damage::{SURFACE, chunk, covered, covering, publish, shown};

/// The card every scene here turns, in the space of its layer.
const CARD: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 200.0, 120.0);
/// The part of it that changes.
const INK: Rect<f64> = Rect::from_ltrb(20.0, 30.0, 60.0, 50.0);
/// The whole surface.
const SCREEN: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 800.0, 600.0);
/// The most device pixels damage may stand past the exact box on a side here: the two of the flat
/// picture as this camera shows them, the one of the surface, and the rounding out.
const LOOSE: f64 = 6.0;

/// A turn of the card by `angle` about the vertical line through its middle, seen from `distance`.
fn turned(angle: f64, distance: f64) -> Matrix4 {
    let mut camera = Matrix4::IDENTITY;
    camera.m[11] = -1.0 / distance;
    let (x, y) = (CARD.center().x, CARD.center().y);
    Matrix4::translation(x, y, 0.0)
        * camera
        * Matrix4::rotation_y(angle)
        * Matrix4::translation(-x, -y, 0.0)
}

/// The box over the corners of `rect` as `maps`, outermost first and each flattened, show it.
fn seen(maps: &[Matrix4], rect: Rect<f64>) -> Rect<f64> {
    let whole = maps
        .iter()
        .fold(Matrix4::IDENTITY, |whole, map| whole * map.flattened());
    let corner = |x, y| {
        let (x, y) = whole
            .project_plane_point(x, y)
            .expect("a corner in front of the camera");
        Rect::from_ltrb(x, y, x, y)
    };
    corner(rect.left(), rect.top())
        .union(&corner(rect.right(), rect.top()))
        .union(&corner(rect.left(), rect.bottom()))
        .union(&corner(rect.right(), rect.bottom()))
}

fn at_rest(map: Matrix4) -> Effect {
    Effect::from(TransformLayer::at_rest(map))
}

/// A scene of one boundary: effects one inside the other, and a box in the innermost.
struct Card {
    owner: SceneOwner,
    root: SceneNodeId,
    entries: usize,
}

impl Card {
    fn new(effects: &[Effect], ink: Rect<f64>) -> Self {
        let mut owner = SceneOwner::new();
        let root = owner.writer().current().root();
        let mut card = Self {
            owner,
            root,
            entries: 0,
        };
        card.repaint(effects, ink);
        card
    }

    /// Publishes the scene with `effects` and the box at `ink`, painted anew, and answers the damage.
    fn repaint(&mut self, effects: &[Effect], ink: Rect<f64>) -> DamageRegion {
        let root = self.root;
        self.entries = effects.len();
        self.patch(|writer| {
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            for (at, effect) in (1..).zip(effects) {
                content.push_effect(effect.clone(), RenderId::new(at), 0);
            }
            content.chunk(chunk(100, version, ink));
            writer.push(publish(root, content.finish()));
        })
    }

    fn patch(&mut self, write: impl FnOnce(&mut SceneWriter<'_>)) -> DamageRegion {
        write(&mut self.owner.writer());
        self.owner.apply(SURFACE).expect("a finite scene");
        self.owner.patch_damage()
    }

    /// Whether a cull by `rect` keeps the box.
    fn draws_in(&self, rect: Rect<f64>) -> bool {
        let at = address(self.root, self.entries);
        self.owner.current().subtree_cull(rect).missed(at) == 0
    }
}

/// `damage` holds `exact` and stands no more than `loose` past it.
fn assert_fits(name: &str, damage: DamageRegion, exact: Rect<f64>, loose: f64) {
    let on_surface =
        |rect: Rect<f64>| covering(rect.left(), rect.top(), rect.right(), rect.bottom());
    let damage: Vec<DamageRect> = match damage {
        DamageRegion::Full(reason) => panic!("{name}: the whole window, {reason:?}"),
        other => shown(other),
    };
    assert!(
        covered(&damage, on_surface(exact)),
        "{name}: {damage:?} leaves some of {exact:?}"
    );
    let most = [on_surface(exact.expand(loose))];
    assert!(
        damage.iter().all(|&rect| covered(&most, rect)),
        "{name}: {damage:?} is far past {exact:?}"
    );
}

/// A box painted again under a camera damages the box the camera shows it in, and a cull reads it
/// there alone, whatever maps, moves or clips the layer from outside.
pub(crate) fn a_change_under_a_camera_damages_where_it_is_shown() {
    let card = turned(0.9, 500.0);
    let place = Matrix4::translation(300.0, 200.0, 0.0);
    let small = place * Matrix4::scaling(0.4, 0.4, 1.0);
    let leaning = place * Matrix4::rotation_z(0.5) * Matrix4::scaling(1.5, 0.8, 1.0);
    let wide = place * Matrix4::rotation_x(0.6);
    let moving = place * Matrix4::translation(0.3, 0.6, 0.0);
    for (name, around, maps) in [
        ("placed", vec![at_rest(place)], vec![place, card]),
        ("shrunk", vec![at_rest(small)], vec![small, card]),
        ("leaning", vec![at_rest(leaning)], vec![leaning, card]),
        ("out of the plane", vec![at_rest(wide)], vec![wide, card]),
        (
            "moving",
            vec![Effect::from(TransformLayer::moving(moving))],
            vec![moving, card],
        ),
        (
            "through two cameras",
            vec![at_rest(place), at_rest(turned(-0.4, 700.0))],
            vec![place, turned(-0.4, 700.0), card],
        ),
    ] {
        let mut effects = around;
        effects.push(at_rest(card));
        let mut scene = Card::new(&effects, INK);
        let exact = seen(&maps, INK);
        // The flat box of a turned one is wider than it, and each camera adds its own pixels.
        let loose = match name {
            "leaning" | "through two cameras" => 2.0 * LOOSE,
            _ => LOOSE,
        };
        assert_fits(name, scene.repaint(&effects, INK), exact, loose);
        assert!(scene.draws_in(exact), "{name}: a cull of its place");
        let beside = Rect::from_xywh(exact.right() + 3.0 * LOOSE, exact.top(), 40.0, 40.0);
        assert!(!scene.draws_in(beside), "{name}: a cull beside it");
        // The box moves on the card: both places, each where the camera shows it.
        let moved = INK.translate_offset(Offset::new(90.0, 40.0));
        let damage = shown(scene.repaint(&effects, moved));
        for place in [exact, seen(&maps, moved)] {
            let place = covering(place.left(), place.top(), place.right(), place.bottom());
            assert!(
                covered(&damage, place),
                "{name}: {damage:?} leaves {place:?}"
            );
        }
    }
}

/// A card that turns on damages where it stood and where it stands.
pub(crate) fn a_card_that_turns_damages_both_its_places() {
    let place = Matrix4::translation(300.0, 200.0, 0.0);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let boxed = chunk(100, version, CARD);
    let content = |angle| {
        let mut content = BoundaryContent::builder();
        content.push_effect(at_rest(place), RenderId::new(1), 0);
        content.push_effect(at_rest(turned(angle, 500.0)), RenderId::new(2), 0);
        content.chunk(Arc::clone(&boxed));
        content.finish()
    };
    writer.push(publish(root, content(0.2)));
    owner.apply(SURFACE).expect("a card");
    owner.writer().push(publish(root, content(1.2)));
    owner.apply(SURFACE).expect("the card turned");
    let both =
        seen(&[place, turned(0.2, 500.0)], CARD).union(&seen(&[place, turned(1.2, 500.0)], CARD));
    assert_fits("turned on", owner.patch_damage(), both, LOOSE);
}

/// What stands inside the layer is read in the flat picture: a clip cuts there, and a blur spreads
/// there and is shown as large as the camera shows the card. A clip around the layer cuts what is
/// shown.
pub(crate) fn a_clip_and_a_blur_under_a_camera_are_read_flat() {
    let (place, card) = (Matrix4::translation(300.0, 200.0, 0.0), turned(0.9, 500.0));
    let clip = |rect| Effect::from(ClipRectLayer::new(rect, Clip::AntiAlias));
    let sigma = 5.0;
    let blur = ImageFilter::Blur {
        sigma_x: FilterLength::new(sigma),
        sigma_y: FilterLength::new(sigma),
        tile_mode: TileMode::Decal,
    };
    let window = Rect::from_ltrb(20.0, 30.0, 35.0, 50.0);
    let blurred = Rect::from_ltrb(20.0, 30.0, 60.0, 50.0).expand(3.0 * sigma);
    for (name, effects, exact, loose) in [
        (
            "a clip inside",
            vec![at_rest(place), at_rest(card), clip(window)],
            seen(&[place, card], window),
            LOOSE,
        ),
        (
            "a blur inside",
            vec![
                at_rest(place),
                at_rest(card),
                Effect::from(ImageFilterLayer::new(blur)),
            ],
            seen(&[place, card], blurred),
            4.0 * LOOSE,
        ),
        (
            "a clip outside",
            vec![
                at_rest(place),
                clip(Rect::from_ltrb(0.0, 0.0, 70.0, 40.0)),
                at_rest(card),
            ],
            seen(&[place, card], INK)
                .intersect(&Rect::from_ltrb(300.0, 200.0, 370.0, 240.0))
                .expect("the clip shows some of it"),
            LOOSE,
        ),
    ] {
        let mut scene = Card::new(&effects, INK);
        assert_fits(name, scene.repaint(&effects, INK), exact, loose);
    }
}

/// What lies behind the camera shows nowhere and damages nothing. What crosses its plane has no
/// bound but the clips around the layer.
pub(crate) fn a_card_behind_the_camera_damages_nothing() {
    // The card's right edge comes at the eye, 50 px from it: past x = 150 it is behind.
    let near = turned(-std::f64::consts::FRAC_PI_2 + 0.1, 50.0);
    let place = Matrix4::translation(300.0, 200.0, 0.0);
    let effects = [at_rest(place), at_rest(near)];
    let behind = Rect::from_ltrb(170.0, 30.0, 190.0, 50.0);
    let mut scene = Card::new(&effects, behind);
    assert_eq!(
        scene.repaint(&effects, behind),
        DamageRegion::Unchanged,
        "behind the camera"
    );
    let crossing = Rect::from_ltrb(20.0, 30.0, 190.0, 50.0);
    scene.repaint(&effects, crossing);
    assert_eq!(
        scene.repaint(&effects, crossing),
        DamageRegion::Full(FullReason::Unbounded),
        "across its plane"
    );
    let window = Rect::from_ltrb(10.0, 20.0, 90.0, 80.0);
    let clipped = [
        Effect::from(OffsetLayer::new(Offset::new(300.0, 200.0))),
        Effect::from(ClipRectLayer::new(window, Clip::HardEdge)),
        at_rest(near),
    ];
    scene.repaint(&clipped, crossing);
    assert_eq!(
        shown(scene.repaint(&clipped, crossing)),
        [covering(310.0, 220.0, 390.0, 280.0)],
        "across its plane, under a clip"
    );
}

/// The picture a camera shows is drawn on a grid of its own, finer than the surface's and begun
/// elsewhere, so a clip in it shows some of what stands less than a pixel past its edge.
pub(crate) fn ink_just_past_a_clip_under_a_camera_is_damaged() {
    let clip = Rect::from_ltrb(0.0, 0.0, 10.0, 120.0);
    let effects = [
        at_rest(Matrix4::translation(300.0, 200.0, 0.0)),
        at_rest(turned(0.9, 500.0)),
        Effect::from(ClipRectLayer::new(clip, Clip::HardEdge)),
    ];
    // (the ink's left edge, whether a pixel of the picture can touch it and the clip)
    for (left, met) in [(10.1, true), (14.0, false)] {
        let ink = Rect::from_ltrb(left, 30.0, 40.0, 50.0);
        let mut scene = Card::new(&effects, ink);
        let damage = scene.repaint(&effects, ink);
        assert_eq!(damage != DamageRegion::Unchanged, met, "{left}: {damage:?}");
        assert_eq!(scene.draws_in(SCREEN), met, "{left}: a cull");
    }
}

/// A card flipped by exactly half a turn keeps a residue of a perspective, which the renderer
/// shows through a camera, with the pixels of one around the box.
pub(crate) fn a_card_flipped_by_half_a_turn_is_seen_through_a_camera() {
    let flipped = Matrix4::translation(300.0, 200.0, 0.0) * turned(std::f64::consts::PI, 500.0);
    assert!(flipped.flattened().has_perspective_row());
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let mut content = BoundaryContent::builder();
    content.push_effect(at_rest(flipped), RenderId::new(2), 0);
    content.chunk(chunk(100, version, CARD));
    writer.push(publish(root, content.finish()));
    owner.apply(SURFACE).expect("a card");
    // The whole content is another one: the card leaves.
    let mut writer = owner.writer();
    writer.push(publish(root, BoundaryContent::builder().finish()));
    owner.apply(SURFACE).expect("no card");
    let damage = shown(owner.patch_damage());
    assert!(
        covered(&damage, covering(298.0, 198.0, 502.0, 322.0)),
        "{damage:?}"
    );
}

/// A follower of a leader on the card stands there through the camera, and a card that turns moves
/// it: both places are damaged, not the window.
pub(crate) fn a_follower_through_a_camera_damages_where_it_is_shown() {
    let link = LayerLink::new();
    let place = Matrix4::translation(300.0, 200.0, 0.0);
    let ink = Rect::from_ltrb(0.0, 0.0, 30.0, 20.0);
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let version = writer.next_content_version().expect("a version");
    let tip = chunk(100, version, ink);
    let content = |angle| {
        let mut content = BoundaryContent::builder();
        content.push_effect(at_rest(place), RenderId::new(1), 0);
        content.push_effect(at_rest(turned(angle, 500.0)), RenderId::new(2), 0);
        content.push_effect(
            Effect::from(LeaderLayer::new(link, Size::new(10.0, 10.0))),
            RenderId::new(3),
            0,
        );
        for _ in 0..3 {
            content.pop_effect();
        }
        content.push_effect(Effect::from(FollowerLayer::new(link)), RenderId::new(4), 0);
        content.chunk(Arc::clone(&tip));
        content.finish()
    };
    writer.push(publish(root, content(0.2)));
    owner.apply(SURFACE).expect("a card");
    owner.writer().push(publish(root, content(1.2)));
    owner.apply(SURFACE).expect("the card turned");
    let damage = match owner.patch_damage() {
        DamageRegion::Full(reason) => panic!("the whole window, {reason:?}"),
        other => shown(other),
    };
    for angle in [0.2, 1.2] {
        let at = seen(&[place, turned(angle, 500.0)], ink);
        let at = covering(at.left(), at.top(), at.right(), at.bottom());
        assert!(covered(&damage, at), "{damage:?} leaves {at:?}");
    }
}

/// A turned card is drawn at the scale its box asks for, so another box is another picture of all of
/// it: the damage is where the camera shows the card, not where it shows what changed in it. The
/// same box damages what changed alone.
pub(crate) fn another_box_of_a_card_damages_all_of_it() {
    let map = Matrix4::translation(300.0, 200.0, 0.0) * turned(0.9, 500.0);
    let holding = |right: f64| {
        let own = Rect::from_ltrb(0.0, 0.0, right, 120.0);
        [Effect::from(TransformLayer::at_rest(map).holding(own))]
    };
    let small = Card::new(&holding(200.0), INK).repaint(&holding(200.0), INK);
    assert_fits("the same box, a part", small, seen(&[map], INK), LOOSE);

    let mut owner = SceneOwner::new();
    let root = owner.writer().current().root();
    let mut writer = owner.writer();
    let version = writer.next_content_version().expect("a version");
    let boxed = chunk(100, version, CARD);
    let content = |right: f64| {
        let mut content = BoundaryContent::builder();
        let [effect] = holding(right);
        content.push_effect(effect, RenderId::new(1), 0);
        content.chunk(Arc::clone(&boxed));
        content.finish()
    };
    writer.push(publish(root, content(200.0)));
    owner.apply(SURFACE).expect("a card");
    owner.writer().push(publish(root, content(260.0)));
    owner.apply(SURFACE).expect("a wider card");
    assert_fits(
        "another box",
        owner.patch_damage(),
        seen(&[map], CARD),
        LOOSE,
    );
}
