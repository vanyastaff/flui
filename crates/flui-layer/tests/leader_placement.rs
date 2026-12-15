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

const SURFACE: SurfaceKey = SurfaceKey {
    size: (800, 600),
    generation: flui_foundation::SurfaceGeneration::ZERO,
};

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
