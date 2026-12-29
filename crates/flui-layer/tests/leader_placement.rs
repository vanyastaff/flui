//! `SceneVersion::leader_placement`: the map from a leader's local space onto
//! the surface and the part of the surface the clips on its chain leave it,
//! a follower's resolved placement included; no placement where the chain or
//! a clip on it has none.

use std::sync::Arc;

use flui_foundation::RenderId;
use flui_foundation::geometry::{Matrix4, Offset, Rect, Size};
use flui_layer::{
    BoundaryContent, Chunk, ClipRectLayer, ContentBuilder, Effect, FollowerLayer, LayerLink,
    LeaderLayer, LeaderPlacement, OffsetLayer, SceneOp, SceneOwner, SceneWriter, SurfaceKey,
    TransformLayer,
};
use flui_painting::paint::Clip;
use flui_painting::styling::Color;
use flui_painting::{Canvas, paint::Paint};

const SURFACE: SurfaceKey = SurfaceKey::new((800, 600), flui_foundation::SurfaceGeneration::ZERO);

/// A root content that `build` writes, applied, and the placement it gives
/// the leader publishing `link`.
fn placement(link: LayerLink, build: impl FnOnce(&mut Writes<'_, '_>)) -> Option<LeaderPlacement> {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut writes = Writes {
        content: BoundaryContent::builder(),
        ordinal: 0,
        writer: &mut writer,
    };
    build(&mut writes);
    let content = Arc::new(writes.content.finish());
    writer.push(SceneOp::Publish {
        node: root,
        content,
    });
    owner.apply(SURFACE).expect("the scene applies");
    owner.current().leader_placement(link)
}

/// The content of one boundary, written effect by effect.
struct Writes<'w, 'o> {
    content: ContentBuilder,
    ordinal: u32,
    writer: &'w mut SceneWriter<'o>,
}

impl Writes<'_, '_> {
    fn open(&mut self, effect: impl Into<Effect>) -> &mut Self {
        self.content
            .push_effect(effect, RenderId::new(1), self.ordinal);
        self.ordinal += 1;
        self
    }

    fn close(&mut self) -> &mut Self {
        self.content.pop_effect();
        self
    }

    /// A square drawn under the open effect.
    fn draw(&mut self) -> &mut Self {
        let mut canvas = Canvas::new();
        canvas.draw_rect(
            Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            &Paint::fill(Color::RED),
        );
        let version = self.writer.next_content_version().expect("a version");
        self.content.chunk(Arc::new(Chunk::new(
            RenderId::new(1),
            self.ordinal,
            version,
            canvas.finish(),
        )));
        self
    }
}

fn leader(link: LayerLink, dx: f64, dy: f64) -> LeaderLayer {
    LeaderLayer::with_offset(link, Size::new(20.0, 10.0), Offset::new(dx, dy))
}

fn clip(left: f64, top: f64, right: f64, bottom: f64) -> ClipRectLayer {
    ClipRectLayer::new(Rect::from_ltrb(left, top, right, bottom), Clip::HardEdge)
}

/// Where `placement`'s transform puts the leader's local `(x, y)`.
fn at(placement: &LeaderPlacement, x: f64, y: f64) -> (f64, f64) {
    placement.transform.transform_point(x, y)
}

/// With no clip on the chain the clip is `None` and the transform holds
/// every offset above the leader and its own.
pub(crate) fn no_clip_on_the_chain() {
    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(OffsetLayer::new(Offset::new(10.0, 20.0)))
            .open(leader(link, 5.0, 5.0))
            .draw();
    })
    .expect("an attached leader");
    assert_eq!(placed.clip, None);
    assert_eq!(at(&placed, 0.0, 0.0), (15.0, 25.0));
}

/// A leader inside a follower is placed through the follower's resolved
/// placement, and a clip inside the follower is mapped through it.
pub(crate) fn a_follower_on_the_chain_places_the_leader_and_its_clip() {
    let anchor = LayerLink::new();
    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(leader(anchor, 100.0, 0.0)).draw().close();
        w.open(FollowerLayer::new(anchor).with_size(Size::new(10.0, 10.0)))
            .open(clip(0.0, 0.0, 10.0, 10.0))
            .open(leader(link, 0.0, 0.0))
            .draw();
    })
    .expect("the follower resolves");
    assert_eq!(at(&placed, 0.0, 0.0), (100.0, 0.0));
    assert_eq!(placed.clip, Some(Rect::from_ltrb(100.0, 0.0, 110.0, 10.0)));
}

/// A follower that resolves to nothing (its link has no leader and it hides
/// unlinked) gives the leader inside it no placement.
pub(crate) fn a_hidden_follower_gives_no_placement() {
    let unlinked = LayerLink::new();
    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(
            FollowerLayer::new(unlinked)
                .with_show_when_unlinked(false)
                .with_size(Size::new(10.0, 10.0)),
        )
        .open(leader(link, 0.0, 0.0))
        .draw();
    });
    assert_eq!(placed, None);
}

/// Clips that leave nothing give `Rect::ZERO`, whether they miss each other,
/// only touch, or one of them has no area.
pub(crate) fn clips_that_leave_nothing_give_the_zero_rect() {
    type Clips = [(f64, f64, f64, f64); 2];
    let cases: [(&str, Clips); 3] = [
        ("apart", [(0.0, 0.0, 10.0, 10.0), (20.0, 20.0, 30.0, 30.0)]),
        (
            "touching",
            [(0.0, 0.0, 10.0, 10.0), (10.0, 0.0, 20.0, 10.0)],
        ),
        (
            "no area",
            [(0.0, 0.0, 100.0, 100.0), (30.0, 30.0, 30.0, 60.0)],
        ),
    ];
    for (case, [outer, inner]) in cases {
        let link = LayerLink::new();
        let placed = placement(link, |w| {
            w.open(clip(outer.0, outer.1, outer.2, outer.3))
                .open(clip(inner.0, inner.1, inner.2, inner.3))
                .open(leader(link, 0.0, 0.0))
                .draw();
        })
        .expect("an attached leader");
        assert_eq!(placed.clip, Some(Rect::ZERO), "{case}");
    }
}

/// A chain whose transform is not finite, a clip that is not finite and a
/// clip a perspective puts partly behind the eye give no placement, rather
/// than a leader read as unclipped; the same perspective with the clip in
/// front of the eye gives the rect over its projected corners.
pub(crate) fn a_chain_or_clip_with_no_place_on_the_surface_gives_no_placement() {
    let mut infinite = Matrix4::IDENTITY;
    infinite.m[12] = f64::INFINITY;
    // w = 1 + x / 100: at or behind the eye left of x = -100.
    let mut perspective = Matrix4::IDENTITY;
    perspective.m[3] = 0.01;

    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(TransformLayer::at_rest(infinite))
            .open(leader(link, 0.0, 0.0))
            .draw();
    });
    assert_eq!(placed, None, "a transform that is not finite");

    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(clip(0.0, 0.0, f64::INFINITY, 10.0))
            .open(leader(link, 0.0, 0.0))
            .draw();
    });
    assert_eq!(placed, None, "a clip that is not finite");

    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(TransformLayer::at_rest(perspective))
            .open(clip(-200.0, 0.0, 50.0, 50.0))
            .open(leader(link, 0.0, 0.0))
            .draw();
    });
    assert_eq!(placed, None, "a clip partly behind the eye");

    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(TransformLayer::at_rest(perspective))
            .open(clip(0.0, 0.0, 50.0, 50.0))
            .open(leader(link, 0.0, 0.0))
            .draw();
    })
    .expect("a clip in front of the eye");
    let left = placed.clip.expect("a clip on the chain");
    // Its right edge is at w = 1.5, so its corners project to x = 50 / 1.5
    // and to y = 50 at the left edge, 50 / 1.5 at the right.
    let expected = Rect::from_ltrb(0.0, 0.0, 50.0 / 1.5, 50.0);
    assert!(
        (left.left() - expected.left()).abs() < 1e-9
            && (left.top() - expected.top()).abs() < 1e-9
            && (left.right() - expected.right()).abs() < 1e-9
            && (left.bottom() - expected.bottom()).abs() < 1e-9,
        "the clip in front of the eye covers its projected corners: {left:?}"
    );
}

/// A link no leader publishes under has no placement.
pub(crate) fn a_link_with_no_leader_gives_no_placement() {
    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(leader(LayerLink::new(), 0.0, 0.0)).draw();
    });
    assert_eq!(placed, None);
}

/// A leader and a clip under two turns of 45° about Y are placed at half their
/// width, where each layer drops the depth its matrix gives (ADR-0437): the
/// product of the two turns would leave them none.
pub(crate) fn nested_turns_place_the_leader_and_its_clip_where_they_are_drawn() {
    let turned = || TransformLayer::at_rest(Matrix4::rotation_y(std::f64::consts::FRAC_PI_4));
    let link = LayerLink::new();
    let placed = placement(link, |w| {
        w.open(turned())
            .open(turned())
            .open(clip(0.0, 0.0, 120.0, 30.0))
            .open(leader(link, 100.0, 7.0))
            .draw();
    })
    .expect("an attached leader");

    let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
    let (x, y) = at(&placed, 0.0, 0.0);
    assert!(near(x, 50.0) && near(y, 7.0), "the leader at {x}, {y}");
    let (x, _) = at(&placed, 20.0, 0.0);
    assert!(near(x, 60.0), "its right edge at {x}");
    let left = placed.clip.expect("a clip on the chain");
    assert!(
        near(left.left(), 0.0) && near(left.right(), 60.0) && near(left.bottom(), 30.0),
        "the clip: {left:?}"
    );
}

/// Clips that only touch along either axis leave `Rect::ZERO`, and clips
/// that overlap by less than a pixel leave that sliver, along either axis.
pub(crate) fn clips_cut_along_each_axis_alike() {
    type Clips = [(f64, f64, f64, f64); 2];
    let cases: [(&str, Clips, Rect); 4] = [
        (
            "touching above and below",
            [(0.0, 0.0, 10.0, 10.0), (0.0, 10.0, 10.0, 20.0)],
            Rect::ZERO,
        ),
        (
            "half a pixel across",
            [(0.0, 0.0, 10.0, 10.0), (9.5, 0.0, 20.0, 10.0)],
            Rect::from_ltrb(9.5, 0.0, 10.0, 10.0),
        ),
        (
            "half a pixel down",
            [(0.0, 0.0, 10.0, 10.0), (0.0, 9.5, 10.0, 20.0)],
            Rect::from_ltrb(0.0, 9.5, 10.0, 10.0),
        ),
        (
            "touching beside",
            [(0.0, 0.0, 10.0, 10.0), (10.0, 0.0, 20.0, 10.0)],
            Rect::ZERO,
        ),
    ];
    for (case, [outer, inner], expected) in cases {
        let link = LayerLink::new();
        let placed = placement(link, |w| {
            w.open(clip(outer.0, outer.1, outer.2, outer.3))
                .open(clip(inner.0, inner.1, inner.2, inner.3))
                .open(leader(link, 0.0, 0.0))
                .draw();
        })
        .expect("an attached leader");
        assert_eq!(placed.clip, Some(expected), "{case}");
    }
}

/// The placement of the leader inside a chain of `depth` followers, each
/// following the leader inside the follower before it, and that leader's
/// origin.
fn nested(depth: usize) -> (Option<LeaderPlacement>, Option<(f64, f64)>) {
    let links: Vec<LayerLink> = (0..=depth).map(|_| LayerLink::new()).collect();
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut writes = Writes {
        content: BoundaryContent::builder(),
        ordinal: 0,
        writer: &mut writer,
    };
    writes.open(leader(links[0], 1.0, 0.0)).draw().close();
    for pair in links.windows(2) {
        writes
            .open(FollowerLayer::new(pair[0]).with_size(Size::new(10.0, 10.0)))
            .open(leader(pair[1], 1.0, 0.0))
            .draw()
            .close()
            .close();
    }
    let content = Arc::new(writes.content.finish());
    writer.push(SceneOp::Publish {
        node: root,
        content,
    });
    owner.apply(SURFACE).expect("the scene applies");
    let last = links[depth];
    let origin = owner
        .current()
        .leader_origin(last)
        .map(|point| (point.x, point.y));
    (owner.current().leader_placement(last), origin)
}

/// A leader inside nested followers is placed while each follower on its
/// chain resolves, to the depth `leader_origin` resolves to, and not past
/// it.
pub(crate) fn nested_followers_place_the_leader_to_the_depth_its_origin_resolves() {
    let mut placed_at = Vec::new();
    for depth in 1..=20 {
        let (placed, origin) = nested(depth);
        assert_eq!(
            placed.is_some(),
            origin.is_some(),
            "at depth {depth}: placed {placed:?}, origin {origin:?}"
        );
        if let (Some(placed), Some(origin)) = (placed, origin) {
            assert_eq!(at(&placed, 0.0, 0.0), origin, "at depth {depth}");
        }
        placed_at.push(placed.is_some());
    }
    assert!(
        placed_at.first() == Some(&true) && placed_at.last() == Some(&false),
        "the chain resolves at depth 1 and not at depth 20: {placed_at:?}"
    );
}

/// The rect over the corners of `rect` mapped by `matrix` with its
/// homogeneous division.
fn projected(matrix: &Matrix4, rect: Rect) -> Rect {
    let corners = [
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
        (rect.left(), rect.bottom()),
        (rect.right(), rect.bottom()),
    ]
    .map(|(x, y)| matrix.transform_point(x, y));
    let (mut left, mut top) = corners[0];
    let (mut right, mut bottom) = corners[0];
    for (x, y) in corners {
        left = left.min(x);
        top = top.min(y);
        right = right.max(x);
        bottom = bottom.max(y);
    }
    Rect::from_ltrb(left, top, right, bottom)
}

/// The placement of a leader under `matrix` and a clip of `rect` inside it.
fn under_perspective(matrix: Matrix4, rect: Rect) -> Option<LeaderPlacement> {
    let link = LayerLink::new();
    placement(link, |w| {
        w.open(TransformLayer::at_rest(matrix))
            .open(clip(rect.left(), rect.top(), rect.right(), rect.bottom()))
            .open(leader(link, 0.0, 0.0))
            .draw();
    })
}

/// A matrix whose every entry that places a point differs from the others,
/// so an entry read in another's place, or a sign flipped, moves a corner:
/// `w = 0.002 x + 0.004 y + 1.25`.
fn asymmetric_perspective() -> Matrix4 {
    let mut matrix = Matrix4::IDENTITY;
    matrix.m[0] = 1.5;
    matrix.m[1] = 0.2;
    matrix.m[3] = 0.002;
    matrix.m[4] = 0.3;
    matrix.m[5] = 0.8;
    matrix.m[7] = 0.004;
    matrix.m[12] = 7.0;
    matrix.m[13] = 11.0;
    matrix.m[15] = 1.25;
    matrix
}

/// A clip under a perspective with every corner in front of the eye is cut
/// to the rect over its projected corners, each corner divided by its own
/// `w`, for a matrix in which each entry counts.
pub(crate) fn a_clip_under_a_perspective_covers_its_projected_corners() {
    let matrix = asymmetric_perspective();
    let rect = Rect::from_ltrb(10.0, 20.0, 50.0, 60.0);
    let left = under_perspective(matrix, rect)
        .expect("every corner is in front of the eye")
        .clip
        .expect("a clip on the chain");
    let expected = projected(&matrix, rect);
    assert!(
        (left.left() - expected.left()).abs() < 1e-9
            && (left.top() - expected.top()).abs() < 1e-9
            && (left.right() - expected.right()).abs() < 1e-9
            && (left.bottom() - expected.bottom()).abs() < 1e-9,
        "the clip covers its projected corners {expected:?}: {left:?}"
    );
}

/// Under a perspective, a clip whose corner the surface has no finite place
/// for gives no placement: a corner whose `w` overflows, whose `x` overflows,
/// or whose `y` overflows, each while the matrix and the other corners stay
/// finite.
pub(crate) fn a_clip_with_a_corner_past_the_finite_gives_no_placement() {
    let rect = Rect::from_ltrb(0.0, 0.0, 40.0, 40.0);
    // `w` at (40, 40) is 0.9e308 twice over plus one; at every other
    // corner it is finite, and every numerator is.
    let mut w_overflows = Matrix4::IDENTITY;
    w_overflows.m[3] = 2.25e306;
    w_overflows.m[7] = 2.25e306;
    w_overflows.m[12] = 100.0;
    w_overflows.m[13] = 100.0;
    let mut x_overflows = Matrix4::IDENTITY;
    x_overflows.m[0] = 1e307;
    x_overflows.m[3] = 0.001;
    let mut y_overflows = Matrix4::IDENTITY;
    y_overflows.m[5] = 1e307;
    y_overflows.m[3] = 0.001;
    for (case, matrix) in [("w", w_overflows), ("x", x_overflows), ("y", y_overflows)] {
        assert_eq!(
            under_perspective(matrix, rect),
            None,
            "{case} overflows at a corner"
        );
    }
}

/// Under a perspective, a clip whose corners project onto one line covers
/// nothing, `Rect::ZERO`, along either axis; one whose corners project less
/// than a pixel apart covers that rect.
pub(crate) fn a_clip_projected_onto_a_line_covers_nothing() {
    let rect = Rect::from_ltrb(0.0, 0.0, 40.0, 40.0);
    // Each projects every corner to x = 0 (or y = 0), while w varies.
    let mut no_x = Matrix4::IDENTITY;
    no_x.m[0] = 0.0;
    no_x.m[3] = 0.01;
    let mut no_y = Matrix4::IDENTITY;
    no_y.m[5] = 0.0;
    no_y.m[3] = 0.01;
    for (case, matrix) in [("no width", no_x), ("no height", no_y)] {
        let placed = under_perspective(matrix, rect).expect("every corner in front");
        assert_eq!(placed.clip, Some(Rect::ZERO), "{case}");
    }
    // x = 0.01 x / w and y = 0.01 y / w: under half a pixel on each axis.
    let mut narrow = Matrix4::IDENTITY;
    narrow.m[0] = 0.01;
    narrow.m[5] = 0.01;
    narrow.m[3] = 0.01;
    let placed = under_perspective(narrow, rect).expect("every corner in front");
    let left = placed.clip.expect("a clip on the chain");
    let expected = projected(&narrow, rect);
    assert!(
        expected.width() > 0.0 && expected.width() < 1.0 && expected.height() < 1.0,
        "premise: a rect under a pixel on each side, {expected:?}"
    );
    assert!(
        (left.left() - expected.left()).abs() < 1e-12
            && (left.top() - expected.top()).abs() < 1e-12
            && (left.right() - expected.right()).abs() < 1e-12
            && (left.bottom() - expected.bottom()).abs() < 1e-12,
        "the clip covers {expected:?}: {left:?}"
    );
}

/// A leader on a popup's page has the place its chain gives it, and its page for a clip, cut by
/// the clips below the popup and by none above.
///
/// Red-check: give the popup's step of the chain no place.
/// ```diff
/// src/scene/geometry/followers.rs
/// -                    ctm = at_its_corner(&ctm).ok()?;
/// -                    clip = Some(clip_on_surface(&ctm, rect)?);
/// ```
///
/// Red-check: keep the clip above the popup.
/// ```diff
/// src/scene/geometry/followers.rs
/// -                Link::Clip(..) if page.is_some_and(|page| index < page) => {}
/// @@
/// -                    clip = Some(clip_on_surface(&ctm, rect)?);
/// +                    let on_page = clip_on_surface(&ctm, rect)?;
/// +                    clip = Some(clip.map_or(on_page, |outer| {
/// +                        outer.intersect(&on_page).unwrap_or(Rect::ZERO)
/// +                    }));
/// ```
pub(crate) fn a_popup_gives_its_page_past_the_clips_above() {
    let link = LayerLink::new();
    let popup = flui_foundation::IdMint::new().next().expect("an id");
    let page = Rect::from_xywh(0.0, 0.0, 120.0, 80.0);
    let placed = |inner: Rect| {
        placement(link, |scene| {
            scene
                .open(clip(0.0, 0.0, 100.0, 100.0))
                .open(OffsetLayer::new(Offset::new(90.0, 300.0)))
                .open(flui_layer::PopupLayer::new(popup, page))
                .open(ClipRectLayer::new(inner, Clip::HardEdge))
                .open(leader(link, 10.0, 20.0))
                .draw();
        })
        .expect("the leader has a place")
    };
    let whole = placed(page);
    assert_eq!(at(&whole, 0.0, 0.0), (100.0, 320.0));
    assert_eq!(whole.clip, Some(Rect::from_xywh(90.0, 300.0, 120.0, 80.0)));
    assert!(whole.on_popup);
    let cut = placed(Rect::from_xywh(0.0, 0.0, 50.0, 200.0));
    assert_eq!(cut.clip, Some(Rect::from_xywh(90.0, 300.0, 50.0, 80.0)));
}

/// A scale above a popup moves the corner of its page and neither shrinks the page nor what is on it,
/// which is drawn on a surface of its own.
pub(crate) fn a_scale_above_a_popup_moves_its_corner_alone() {
    let link = LayerLink::new();
    let popup = flui_foundation::IdMint::new().next().expect("an id");
    let placed = placement(link, |scene| {
        scene
            .open(TransformLayer::at_rest(Matrix4::scaling(0.5, 0.5, 1.0)))
            .open(OffsetLayer::new(Offset::new(90.0, 300.0)))
            .open(flui_layer::PopupLayer::new(
                popup,
                Rect::from_xywh(0.0, 0.0, 120.0, 80.0),
            ))
            .open(leader(link, 10.0, 20.0))
            .draw();
    })
    .expect("the leader has a place");
    assert_eq!(at(&placed, 0.0, 0.0), (55.0, 170.0));
    assert_eq!(at(&placed, 10.0, 0.0), (65.0, 170.0));
    assert_eq!(placed.clip, Some(Rect::from_xywh(45.0, 150.0, 120.0, 80.0)));
}
