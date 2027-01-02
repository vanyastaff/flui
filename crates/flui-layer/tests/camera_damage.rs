//! What a patch damages under a layer with a perspective: the box the camera shows the change in
//! (ADR-0437), whatever stands around the layer and in it.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_layer::{
    BackdropFilterLayer, BoundaryContent, Chunk, ClipPathLayer, ClipRectLayer, ColorFilterLayer,
    ContentBuilder, CrossingLayer, DamageRect, DamageRegion, EffectLayer, FollowerLayer,
    FullReason, ImageFilterLayer, LayerLink, LeaderLayer, OffsetLayer, OpacityLayer, PlanePart,
    SceneNodeId, SceneOwner, SceneWriter, TransformLayer,
};
use flui_painting::paint::{
    BlendMode, Clip, ColorFilter, FilterLength, ImageFilter, Path, TileMode,
};
use flui_painting::styling::Color;

use crate::scene_cull::address;
use crate::scene_damage::{SURFACE, chunk, covered, covering, place, publish, shown};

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

fn at_rest(map: Matrix4) -> EffectLayer {
    EffectLayer::from(TransformLayer::at_rest(map))
}

/// A scene of one boundary: effects one inside the other, and a box in the innermost.
struct Card {
    owner: SceneOwner,
    root: SceneNodeId,
    entries: usize,
}

impl Card {
    fn new(effects: &[EffectLayer], ink: Rect<f64>) -> Self {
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
    fn repaint(&mut self, effects: &[EffectLayer], ink: Rect<f64>) -> DamageRegion {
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
#[test]
fn a_change_under_a_camera_damages_where_it_is_shown() {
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
            vec![EffectLayer::from(TransformLayer::moving(moving))],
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
#[test]
fn a_card_that_turns_damages_both_its_places() {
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
#[test]
fn a_clip_and_a_blur_under_a_camera_are_read_flat() {
    let (place, card) = (Matrix4::translation(300.0, 200.0, 0.0), turned(0.9, 500.0));
    let clip = |rect| EffectLayer::from(ClipRectLayer::new(rect, Clip::AntiAlias));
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
                EffectLayer::from(ImageFilterLayer::new(blur)),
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
#[test]
fn a_card_behind_the_camera_damages_nothing() {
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
        EffectLayer::from(OffsetLayer::new(Offset::new(300.0, 200.0))),
        EffectLayer::from(ClipRectLayer::new(window, Clip::HardEdge)),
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
#[test]
fn ink_just_past_a_clip_under_a_camera_is_damaged() {
    let clip = Rect::from_ltrb(0.0, 0.0, 10.0, 120.0);
    let effects = [
        at_rest(Matrix4::translation(300.0, 200.0, 0.0)),
        at_rest(turned(0.9, 500.0)),
        EffectLayer::from(ClipRectLayer::new(clip, Clip::HardEdge)),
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
#[test]
fn a_card_flipped_by_half_a_turn_is_seen_through_a_camera() {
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
#[test]
fn a_follower_through_a_camera_damages_where_it_is_shown() {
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
            EffectLayer::from(LeaderLayer::new(link, Size::new(10.0, 10.0))),
            RenderId::new(3),
            0,
        );
        for _ in 0..3 {
            content.pop_effect();
        }
        content.push_effect(
            EffectLayer::from(FollowerLayer::new(link)),
            RenderId::new(4),
            0,
        );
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
#[test]
fn another_box_of_a_card_damages_all_of_it() {
    let map = Matrix4::translation(300.0, 200.0, 0.0) * turned(0.9, 500.0);
    let holding = |right: f64| {
        let own = Rect::from_ltrb(0.0, 0.0, right, 120.0);
        [EffectLayer::from(TransformLayer::at_rest(map).holding(own))]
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

/// A page in a boundary of its own, under one effect of the root: a box of it beside the card, and
/// the card, which holds a box and an icon in one more boundary.
struct CardPage {
    owner: SceneOwner,
    root: SceneNodeId,
    page: SceneNodeId,
}

/// Where the card stands on its page, and the box beside it.
const ON_PAGE: Offset = Offset::new(40.0, 30.0);
const BESIDE: Rect<f64> = Rect::from_ltrb(0.0, 0.0, 300.0, 20.0);

impl CardPage {
    /// The page under `over`, with `more` last in what it holds.
    fn new(
        over: &[EffectLayer],
        more: impl FnOnce(&mut SceneWriter<'_>, &mut ContentBuilder),
    ) -> Self {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let (page, icon) = (writer.mint_node(), writer.mint_node());
        let version = writer.next_content_version().expect("a version");
        let mut content = BoundaryContent::builder();
        content.chunk(chunk(1, version, Rect::from_ltrb(0.0, 0.0, 10.0, 10.0)));
        writer.push(publish(icon, content.finish()));
        let mut content = BoundaryContent::builder();
        content.chunk(chunk(2, version, BESIDE));
        content.push_effect(
            EffectLayer::from(OffsetLayer::new(ON_PAGE)),
            RenderId::new(3),
            0,
        );
        content.push_effect(at_rest(turned(0.9, 500.0)), RenderId::new(4), 0);
        content.chunk(chunk(5, version, CARD));
        content.slot(icon);
        content.pop_effect();
        content.pop_effect();
        more(&mut writer, &mut content);
        writer.push(publish(page, content.finish()));
        writer.push(place(icon, INK.left(), INK.top()));
        writer.push(publish(root, Self::holding(page, over)));
        owner.apply(SURFACE).expect("a finite scene");
        Self { owner, root, page }
    }

    fn plain(over: &[EffectLayer]) -> Self {
        Self::new(over, |_, _| {})
    }

    /// The content of the root: the page under `over`.
    fn holding(page: SceneNodeId, over: &[EffectLayer]) -> BoundaryContent {
        let mut content = BoundaryContent::builder();
        for (at, effect) in (10..).zip(over) {
            content.push_effect(effect.clone(), RenderId::new(at), 0);
        }
        content.slot(page);
        content.finish()
    }

    /// Publishes the root with the page under `over`, and answers the damage.
    fn show(&mut self, over: &[EffectLayer]) -> DamageRegion {
        let content = Self::holding(self.page, over);
        self.owner.writer().push(publish(self.root, content));
        self.damage()
    }

    fn damage(&mut self) -> DamageRegion {
        self.owner.apply(SURFACE).expect("a finite scene");
        self.owner.patch_damage()
    }

    /// The box over all the page shows where `around` maps its space.
    fn shown(around: Matrix4) -> Rect<f64> {
        let on_page = Matrix4::translation(ON_PAGE.dx, ON_PAGE.dy, 0.0);
        seen(&[around], BESIDE).union(&seen(&[around, on_page, turned(0.9, 500.0)], CARD))
    }
}

fn faded(alpha: f64) -> EffectLayer {
    EffectLayer::from(OpacityLayer::new(alpha))
}

/// A fade above a boundary that holds a card, a change of what maps it and the boundary's own move
/// damage where the page shows, whatever scale it has: no bound of it is stored.
#[test]
fn a_page_that_holds_a_card_damages_where_it_shows() {
    let at = Matrix4::translation(200.0, 150.0, 0.0);
    for (name, map) in [
        ("as it is", at),
        ("small", at * Matrix4::scaling(0.4, 0.4, 1.0)),
        (
            "coming out of a point",
            at * Matrix4::scaling(0.02, 0.02, 1.0),
        ),
        ("squeezed", at * Matrix4::scaling(1.2, 0.1, 1.0)),
        ("leaning", at * Matrix4::rotation_z(0.5)),
    ] {
        // The flat box of a turned one is wider than it.
        let loose = if name == "leaning" { 70.0 } else { LOOSE };
        let mut page = CardPage::plain(&[faded(1.0), at_rest(map)]);
        let damage = page.show(&[faded(0.5), at_rest(map)]);
        assert_fits(
            &format!("{name}, it fades"),
            damage,
            CardPage::shown(map),
            loose,
        );

        let node = page.page;
        page.owner.writer().push(place(node, 30.0, 0.0));
        let moved = map * Matrix4::translation(30.0, 0.0, 0.0);
        let both = CardPage::shown(map).union(&CardPage::shown(moved));
        assert_fits(&format!("{name}, it slides"), page.damage(), both, loose);

        let further = Matrix4::translation(0.0, 9.0, 0.0) * map;
        let damage = page.show(&[faded(0.5), at_rest(further)]);
        let both = CardPage::shown(moved).union(&CardPage::shown(
            further * Matrix4::translation(30.0, 0.0, 0.0),
        ));
        assert_fits(&format!("{name}, it is mapped"), damage, both, loose);
    }
}

/// The clips around the page cut what its parts land in, and a page a
/// clip around it holds is damaged where it shows, not all the clip.
#[test]
fn the_clips_around_a_card_page_cut_its_damage() {
    let at = Matrix4::translation(200.0, 150.0, 0.0);
    let all = CardPage::shown(at);
    for (name, window, exact) in [
        ("a wide clip", SCREEN.expand(-5.0), all),
        (
            "a clip through it",
            Rect::from_ltrb(0.0, 0.0, 800.0, 200.0),
            Rect::from_ltrb(all.left(), all.top(), all.right(), 200.0),
        ),
    ] {
        let clip = EffectLayer::from(ClipRectLayer::new(window, Clip::HardEdge));
        let over = |alpha| [clip.clone(), faded(alpha), at_rest(at)];
        let mut page = CardPage::plain(&over(1.0));
        assert_fits(name, page.show(&over(0.5)), exact, LOOSE);
    }
}

/// What has no bound of its own still damages all the clips around it allow, and so does a page
/// with more in it than one footprint reads.
#[test]
fn a_card_page_with_no_bound_damages_the_window() {
    let over = |alpha| {
        [
            faded(alpha),
            at_rest(Matrix4::translation(200.0, 150.0, 0.0)),
        ]
    };
    let mut everywhere = CardPage::new(&over(1.0), |_, content| {
        let filled = ColorFilter::Mode {
            color: Color::BLUE,
            blend_mode: BlendMode::Src,
        };
        content.push_effect(
            EffectLayer::from(ColorFilterLayer::new(filled)),
            RenderId::new(6),
            0,
        );
        content.pop_effect();
    });
    assert_eq!(
        everywhere.show(&over(0.5)),
        DamageRegion::Full(FullReason::Unbounded),
        "a filter that colours the whole window"
    );
    let clip = EffectLayer::from(ClipRectLayer::new(
        Rect::from_ltrb(150.0, 100.0, 400.0, 300.0),
        Clip::HardEdge,
    ));
    let within = |alpha| {
        let [fade, map] = over(alpha);
        [clip.clone(), fade, map]
    };
    everywhere.show(&within(0.5));
    assert_eq!(
        shown(everywhere.show(&within(0.8))),
        [covering(150.0, 100.0, 400.0, 300.0)],
        "and one under a clip"
    );
    // 1024 are read: the map around the page, the page, the two effects around the card and the
    // icon on it beside the rows.
    for (rows, whole) in [(1019, false), (1020, true)] {
        let mut long = CardPage::new(&over(1.0), |writer, content| {
            for row in 0..rows {
                let node = writer.mint_node();
                let version = writer.next_content_version().expect("a version");
                let mut line = BoundaryContent::builder();
                line.chunk(chunk(
                    100 + row,
                    version,
                    Rect::from_ltrb(0.0, 0.0, 9.0, 9.0),
                ));
                writer.push(publish(node, line.finish()));
                content.slot(node);
            }
        });
        let damage = long.show(&over(0.5));
        assert_eq!(
            matches!(damage, DamageRegion::Full(FullReason::Unbounded)),
            whole,
            "{rows} rows: {damage:?}"
        );
        if whole {
            long.show(&within(0.5));
            assert_eq!(
                shown(long.show(&within(0.8))),
                [covering(150.0, 100.0, 400.0, 300.0)],
                "{rows} rows under a clip"
            );
        }
    }
}

/// The parts of a page that holds a card are each read where they stand: an effect before the card
/// and a boundary after it count in the page's move, and in no fade of the card alone.
#[test]
fn what_stands_beside_a_card_counts_with_the_page_alone() {
    let place_at = Offset::new(300.0, 200.0);
    let card = turned(0.9, 500.0);
    let (left, right) = (
        Rect::from_xywh(5.0, 500.0, 20.0, 20.0),
        Offset::new(700.0, 40.0),
    );
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let (page, side) = (writer.mint_node(), writer.mint_node());
    let version = writer.next_content_version().expect("a version");
    let chunks = [left, CARD].map(|rect| chunk(100, version, rect));
    let content = |alpha| {
        let mut content = BoundaryContent::builder();
        content.push_effect(faded(0.7), RenderId::new(1), 0);
        content.chunk(Arc::clone(&chunks[0]));
        content.pop_effect();
        content.push_effect(faded(alpha), RenderId::new(2), 0);
        content.push_effect(
            EffectLayer::from(OffsetLayer::new(place_at)),
            RenderId::new(3),
            0,
        );
        content.push_effect(at_rest(card), RenderId::new(4), 0);
        content.chunk(Arc::clone(&chunks[1]));
        for _ in 0..3 {
            content.pop_effect();
        }
        content.slot(side);
        content.finish()
    };
    let mut last = BoundaryContent::builder();
    last.chunk(chunk(200, version, Rect::from_ltrb(0.0, 0.0, 30.0, 10.0)));
    writer.push(publish(side, last.finish()));
    writer.push(publish(page, content(1.0)));
    let mut all = BoundaryContent::builder();
    all.slot(page);
    writer.push(publish(root, all.finish()));
    writer.push(place(side, right.dx, right.dy));
    owner.apply(SURFACE).expect("a page");

    let on_page = seen(
        &[Matrix4::translation(place_at.dx, place_at.dy, 0.0), card],
        CARD,
    );
    owner.writer().push(publish(page, content(0.5)));
    owner.apply(SURFACE).expect("the card fades");
    assert_fits("the card fades", owner.patch_damage(), on_page, LOOSE);

    owner.writer().push(place(page, 3.0, 0.0));
    owner.apply(SURFACE).expect("the page slides");
    let all = (on_page.union(&left)).union(&Rect::from_xywh(right.dx, right.dy, 33.0, 10.0));
    assert_fits("the page slides", owner.patch_damage(), all, LOOSE);
}

/// Glass on a card reads what lies under it on the card: a change it does not reach damages its own
/// box alone, on the page and on the card, and one it reads takes all the glass, where the camera
/// shows it. A blurred part of the card is read the same way.
#[test]
fn a_filter_on_a_card_takes_the_damage_it_reads() {
    let at = Matrix4::translation(300.0, 200.0, 0.0);
    let card = turned(0.9, 500.0);
    let sigma = FilterLength::new(2.0);
    let blur = ImageFilter::blur_with_tile_mode(sigma, sigma, TileMode::Decal);
    let glass = Rect::from_ltrb(100.0, 20.0, 180.0, 100.0);
    for (name, filter) in [
        (
            "glass",
            EffectLayer::from(BackdropFilterLayer::new(
                blur.clone(),
                BlendMode::SrcOver,
                glass,
            )),
        ),
        ("a blur", EffectLayer::from(ImageFilterLayer::new(blur))),
    ] {
        let mut owner = SceneOwner::new();
        let mut writer = owner.writer();
        let root = writer.current().root();
        let version = writer.next_content_version().expect("a version");
        let held = chunk(300, version, glass);
        let content = |writer: &mut SceneWriter<'_>, on_page: Rect<f64>, on_card: Rect<f64>| {
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            content.chunk(chunk(100, version, on_page));
            content.push_effect(at_rest(at), RenderId::new(1), 0);
            content.push_effect(at_rest(card), RenderId::new(2), 0);
            content.chunk(chunk(200, version, on_card));
            content.push_effect(filter.clone(), RenderId::new(3), 0);
            content.chunk(Arc::clone(&held));
            content.finish()
        };
        let (page, far) = (
            Rect::from_ltrb(20.0, 20.0, 40.0, 40.0),
            Rect::from_ltrb(10.0, 40.0, 40.0, 60.0),
        );
        let first = content(&mut writer, page, far);
        writer.push(publish(root, first));
        owner.apply(SURFACE).expect("a card");
        // Both chunks are painted again in place.
        let mut writer = owner.writer();
        let again = content(&mut writer, page, far);
        writer.push(publish(root, again));
        owner.apply(SURFACE).expect("painted again");
        let damage = shown(owner.patch_damage());
        let shows = |rect: Rect<f64>| seen(&[at, card], rect);
        let on_surface =
            |rect: Rect<f64>| covering(rect.left(), rect.top(), rect.right(), rect.bottom());
        assert!(covered(&damage, on_surface(page)), "{name}: {damage:?}");
        assert!(
            covered(&damage, on_surface(shows(far))),
            "{name}: {damage:?}"
        );
        let middle = shows(Rect::from_ltrb(139.0, 59.0, 141.0, 61.0));
        assert!(
            !damage.iter().any(|rect| rect.overlaps(on_surface(middle))),
            "{name}, a change beside it: {damage:?}"
        );
        let under = Rect::from_ltrb(80.0, 40.0, 98.0, 60.0);
        let mut writer = owner.writer();
        let nearer = content(&mut writer, page, under);
        writer.push(publish(root, nearer));
        owner.apply(SURFACE).expect("under the glass");
        let damage = shown(owner.patch_damage());
        assert!(
            covered(&damage, on_surface(shows(glass))),
            "{name}, a change under it: {damage:?}"
        );
    }
}

/// A plane that goes through another is drawn a part at a time, each from a picture of its own that
/// is cut by the part: glass on the plane is drawn anew with all the parts, by any change that meets
/// them, and a change apart from them takes its own box.
#[test]
fn glass_on_a_plane_drawn_in_parts_takes_them_all() {
    let at = Matrix4::translation(300.0, 200.0, 0.0);
    let card = turned(0.9, 500.0);
    let blur = ImageFilter::blur(FilterLength::new(2.0));
    let glass = Rect::from_ltrb(100.0, 20.0, 180.0, 100.0);
    let part = |place, left, right| {
        let half = Path::rectangle(Rect::from_ltrb(left, 100.0, right, 400.0));
        PlanePart::new(place, vec![ClipPathLayer::hard_edge(half)])
    };
    let plane = CrossingLayer::plane(vec![part(0, 200.0, 400.0), part(1, 400.0, 600.0)]);
    let around = [
        EffectLayer::from(CrossingLayer::space()),
        EffectLayer::from(plane),
        at_rest(at),
        at_rest(card),
    ];
    let glass = EffectLayer::from(BackdropFilterLayer::new(blur, BlendMode::SrcOver, glass));
    let under = Rect::from_ltrb(80.0, 40.0, 98.0, 60.0);
    let mut owner = SceneOwner::new();
    let root = owner.current().root();
    let publish_with =
        |owner: &mut SceneOwner, on_page: Rect<f64>, on_card: &mut Option<Arc<Chunk>>| {
            let mut writer = owner.writer();
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            content.chunk(chunk(100, version, on_page));
            for (index, effect) in around.iter().enumerate() {
                content.push_effect(effect.clone(), RenderId::new(index + 1), 0);
            }
            let on_card = on_card.get_or_insert_with(|| chunk(200, version, under));
            content.chunk(Arc::clone(on_card));
            content.push_effect(glass.clone(), RenderId::new(5), 0);
            writer.push(publish(root, content.finish()));
            owner.apply(SURFACE).expect("a plane");
        };
    let all = covering(200.0, 100.0, 600.0, 400.0);
    let page = Rect::from_ltrb(20.0, 20.0, 40.0, 40.0);
    let mut held = None;
    publish_with(&mut owner, page, &mut held);
    let elsewhere = Rect::from_ltrb(20.0, 420.0, 40.0, 440.0);
    publish_with(&mut owner, elsewhere, &mut held);
    let damage = shown(owner.patch_damage());
    assert!(!covered(&damage, all), "beside the glass: {damage:?}");
    publish_with(&mut owner, elsewhere, &mut None);
    let damage = shown(owner.patch_damage());
    assert!(covered(&damage, all), "under the glass: {damage:?}");
}

/// One part of a plane is cut to a box, and another shows all of it: a change past the box shows.
#[test]
fn a_plane_with_a_whole_part_is_drawn_anew_as_a_whole() {
    let half = Path::rectangle(Rect::from_ltrb(200.0, 100.0, 300.0, 400.0));
    let cut = PlanePart::new(0, vec![ClipPathLayer::hard_edge(half.clone())]);
    let no_clip = ClipPathLayer::new(half, Clip::None);
    for clips in [vec![], vec![no_clip]] {
        let plane = CrossingLayer::plane(vec![cut.clone(), PlanePart::new(1, clips)]);
        let around = [
            EffectLayer::from(CrossingLayer::space()),
            EffectLayer::from(plane),
            at_rest(Matrix4::translation(300.0, 200.0, 0.0)),
            at_rest(turned(0.3, 500.0)),
        ];
        let mut owner = SceneOwner::new();
        let root = owner.current().root();
        for _ in 0..2 {
            let mut writer = owner.writer();
            let version = writer.next_content_version().expect("a version");
            let mut content = BoundaryContent::builder();
            for (index, effect) in around.iter().enumerate() {
                content.push_effect(effect.clone(), RenderId::new(index + 1), 0);
            }
            content.chunk(chunk(200, version, Rect::from_ltrb(40.0, 0.0, 80.0, 40.0)));
            writer.push(publish(root, content.finish()));
            owner.apply(SURFACE).expect("a plane");
        }
        let damage = shown(owner.patch_damage());
        let past_the_cut = covering(345.0, 210.0, 365.0, 230.0);
        assert!(covered(&damage, past_the_cut), "{damage:?}");
    }
}
