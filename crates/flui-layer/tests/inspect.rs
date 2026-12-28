//! A layer snapshot reads each layer's own fields, from the retained version that holds it, and
//! the `testing::inspect` walkers read a layer tree in pre-order.

use std::sync::Arc;

use flui_foundation::geometry::{Offset, Point, RRect, RSuperellipse, Rect, Size};
use flui_foundation::inspect::{
    DiffOptions, Level, Plain, SnapshotNode, SnapshotQuery, Variant, diff, render, snapshot,
};
use flui_foundation::{RenderId, TextDirection};
use flui_layer::{
    AnnotatedRegionLayer, BackdropFilterLayer, BackdropGroupKey, BoundaryContent, Chunk,
    ClipPathLayer, ClipRRectLayer, ClipRectLayer, ClipSuperellipseLayer, ColorFilterLayer, Effect,
    FollowerLayer, GroupComposite, ImageFilterLayer, Layer, LayerLink, LeaderLayer, LeaderPart,
    LeaderParts, OffsetLayer, OpacityLayer, PictureLayer, SceneOp, SceneOwner, SurfaceKey,
};
use flui_painting::paint::{BlendMode, Clip, ColorFilter, FilterLength, ImageFilter, Path};
use flui_painting::styling::Color;
use flui_painting::typography::TextBox;
use flui_painting::{Canvas, paint::Paint};

/// Builds a clip layer of one kind around `rect`.
type MakeClip = fn(Rect, Clip) -> Layer;

/// Every clip layer reports how it rasterises its edge, so two clips of one shape that differ
/// only in quality read apart.
///
/// Fails when a clip variant reports its shape alone.
#[test]
fn clip_layers_report_their_clip_behavior() {
    let rect = Rect::from_xywh(0.0, 0.0, 40.0, 20.0);
    let clips: [(&str, MakeClip); 4] = [
        ("ClipRect", |rect, clip| {
            ClipRectLayer::new(rect, clip).into()
        }),
        ("ClipRRect", |rect, clip| {
            ClipRRectLayer::new(RRect::from_rect_circular(rect, 4.0), clip).into()
        }),
        ("ClipPath", |rect, clip| {
            ClipPathLayer::new(Path::rectangle(rect), clip).into()
        }),
        ("ClipSuperellipse", |rect, clip| {
            ClipSuperellipseLayer::new(RSuperellipse::from_rect_circular(rect, 4.0), clip).into()
        }),
    ];
    for (kind, layer) in clips {
        for (clip, name) in [
            (Clip::HardEdge, "HardEdge"),
            (Clip::AntiAliasWithSaveLayer, "AntiAliasWithSaveLayer"),
        ] {
            let root = one(layer(rect, clip));
            assert_eq!(
                root.get::<Variant<'_>>("clip_behavior"),
                Ok(Variant { ty: "Clip", name }),
                "{kind}"
            );
        }
    }
}

/// A non-rectangular clip reports its exact shape: two clips with one bounding rectangle and one
/// edge quality but different shapes snapshot apart.
///
/// Fails when a rounded-rectangle, path or superellipse clip reports only its bounds.
#[test]
fn clip_layers_of_one_bounds_and_different_shapes_read_apart() {
    let rect = Rect::from_xywh(0.0, 0.0, 40.0, 20.0);
    let pairs: [(&str, Layer, Layer); 3] = [
        (
            "ClipRRect",
            ClipRRectLayer::new(RRect::from_rect_circular(rect, 4.0), Clip::AntiAlias).into(),
            ClipRRectLayer::new(RRect::from_rect_circular(rect, 8.0), Clip::AntiAlias).into(),
        ),
        (
            "ClipPath",
            ClipPathLayer::new(Path::rectangle(rect), Clip::AntiAlias).into(),
            ClipPathLayer::new(diamond(), Clip::AntiAlias).into(),
        ),
        (
            "ClipSuperellipse",
            ClipSuperellipseLayer::new(
                RSuperellipse::from_rect_circular(rect, 4.0),
                Clip::AntiAlias,
            )
            .into(),
            ClipSuperellipseLayer::new(
                RSuperellipse::from_rect_circular(rect, 8.0),
                Clip::AntiAlias,
            )
            .into(),
        ),
    ];
    for (kind, first, second) in pairs {
        let first = one(first);
        let second = one(second);
        assert_eq!(first.rect, second.rect, "{kind}: one bounding rectangle");
        assert!(
            !diff(&first, &second, DiffOptions::default()).is_empty(),
            "{kind}: {first} and {second} read alike"
        );
    }
}

/// A diamond touching every edge of the 40×20 rectangle, so its bounds are that rectangle.
fn diamond() -> Path {
    let mut path = Path::new();
    path.move_to(Point::new(20.0, 0.0));
    path.line_to(Point::new(40.0, 10.0));
    path.line_to(Point::new(20.0, 20.0));
    path.line_to(Point::new(0.0, 10.0));
    path.close();
    path
}

/// A layer whose effect or drawing changes snapshots apart from the one before, so `diff` reports it.
///
/// Fails when a variant reports nothing about its effect, or a picture only its command count,
/// and two such layers read alike.
#[test]
fn layers_that_differ_only_in_their_effect_diff_apart() {
    let link = LayerLink::new();
    let bounds = Rect::from_xywh(0.0, 0.0, 40.0, 20.0);
    let pairs: [(&str, Layer, Layer); 7] = [
        (
            "Opacity",
            OpacityLayer::group(GroupComposite::new(0.5, BlendMode::SrcOver), Offset::ZERO).into(),
            OpacityLayer::group(GroupComposite::new(0.5, BlendMode::Src), Offset::ZERO).into(),
        ),
        ("Picture", filled(Color::RED), filled(Color::BLUE)),
        (
            "AnnotatedRegion",
            AnnotatedRegionLayer::new(bounds, Arc::new("old")).into(),
            AnnotatedRegionLayer::new(bounds, Arc::new("new")).into(),
        ),
        (
            "AnnotatedRegion type",
            AnnotatedRegionLayer::new(bounds, Arc::new(Vec::<u8>::new())).into(),
            AnnotatedRegionLayer::new(bounds, Arc::new(Vec::<u16>::new())).into(),
        ),
        (
            "ColorFilter",
            ColorFilterLayer::new(ColorFilter::grayscale()).into(),
            ColorFilterLayer::new(ColorFilter::mode(Color::BLUE, BlendMode::SrcOver)).into(),
        ),
        (
            "ImageFilter",
            ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(2.0))).into(),
            ImageFilterLayer::new(ImageFilter::blur(FilterLength::new(8.0))).into(),
        ),
        (
            "Follower",
            FollowerLayer::new(link).into(),
            FollowerLayer::new(link)
                .with_show_when_unlinked(false)
                .into(),
        ),
    ];
    for (kind, before, after) in pairs {
        let before = one(before);
        let after = one(after);
        assert!(
            !diff(&before, &after, DiffOptions::default()).is_empty(),
            "{kind}: {before} and {after} read alike"
        );
    }
}

/// A chain far deeper than the thread's stack would hold a frame per level snapshots, renders,
/// diffs, clones, compares, debug-prints and drops.
///
/// Fails, by overflowing the stack, when any of those walks recurses per level.
#[test]
fn a_deep_layer_chain_snapshots_without_recursion() {
    const DEPTH: usize = 30_000;
    // The boundary's node, and each effect nested in the one before.
    let chain = (1..DEPTH).map(|_| Layer::from(OffsetLayer::zero()));
    let root = scene(chain, Nesting::Chain);
    assert_eq!(root.iter().count(), DEPTH);
    let mut lines = Lines(0);
    render(&root, Level::Summary, &Plain, &mut lines).expect("counting never fails");
    assert_eq!(lines.0, DEPTH);
    assert_eq!(format!("{root:?}").matches("SnapshotNode {").count(), DEPTH);
    let copy = root.clone();
    assert_eq!(copy, root);
    assert_eq!(diff(&root, &copy, DiffOptions::default()), Vec::new());
}

/// Counts the lines written to it and keeps nothing.
struct Lines(usize);

impl core::fmt::Write for Lines {
    fn write_str(&mut self, text: &str) -> core::fmt::Result {
        self.0 += text.matches('\n').count();
        Ok(())
    }
}

/// A picture of one rectangle filled with `color`.
fn filled(color: Color) -> Layer {
    let mut canvas = Canvas::new();
    canvas.draw_rect(Rect::from_xywh(0.0, 0.0, 40.0, 20.0), &Paint::fill(color));
    PictureLayer::new(canvas.finish()).into()
}

/// Two backdrop filters that share a group snapshot apart from two in groups of their own,
/// since a group samples one backdrop for all of its filters.
///
/// Fails when the group reports a label that every key shares.
#[test]
fn backdrop_filters_that_stop_sharing_a_group_diff_apart() {
    let pane = |key| {
        let bounds = Rect::from_xywh(0.0, 0.0, 40.0, 20.0);
        Layer::from(
            BackdropFilterLayer::new(
                ImageFilter::blur(FilterLength::new(4.0)),
                BlendMode::SrcOver,
                bounds,
            )
            .with_group(Some(key)),
        )
    };
    let panes = |first: BackdropGroupKey, second: BackdropGroupKey| {
        scene([pane(first), pane(second)], Nesting::Siblings)
    };
    let shared = BackdropGroupKey::new();
    let grouped = panes(shared.clone(), shared.clone());
    let apart = panes(shared, BackdropGroupKey::new());
    assert_ne!(diff(&grouped, &apart, DiffOptions::default()), Vec::new());
}

/// A snapshot names backdrop groups and annotation payloads by the order it meets them, so
/// two scenes that share the same way snapshot alike whichever objects they were built from,
/// and the text shows which layers share.
///
/// Fails when a group or payload reads by its address, which differs between the two scenes
/// and can repeat once an object is freed.
#[test]
fn shared_groups_and_payloads_read_by_their_order_in_the_scene() {
    let bounds = Rect::from_xywh(0.0, 0.0, 40.0, 20.0);
    let scene = |groups: [&BackdropGroupKey; 3], payload: &Arc<&'static str>| {
        let panes = groups.into_iter().map(|group| {
            Layer::from(
                BackdropFilterLayer::new(
                    ImageFilter::blur(FilterLength::new(4.0)),
                    BlendMode::SrcOver,
                    bounds,
                )
                .with_group(Some(group.clone())),
            )
        });
        let regions =
            (0..2).map(|_| Layer::from(AnnotatedRegionLayer::new(bounds, Arc::clone(payload))));
        scene(panes.chain(regions), Nesting::Siblings)
    };
    let (first, second) = (BackdropGroupKey::new(), BackdropGroupKey::new());
    let before = scene([&first, &first, &second], &Arc::new("toolbar"));
    let (third, fourth) = (BackdropGroupKey::new(), BackdropGroupKey::new());
    let after = scene([&third, &third, &fourth], &Arc::new("toolbar"));

    assert_eq!(
        diff(&before, &after, DiffOptions::default()),
        Vec::new(),
        "{before} and {after}"
    );
    let text = before.to_string();
    let groups: Vec<_> = before
        .children
        .iter()
        .filter_map(|node| node.field("group"))
        .map(|field| field.value.to_string())
        .collect();
    assert_eq!(
        groups,
        ["BackdropGroup#1", "BackdropGroup#1", "BackdropGroup#2"],
        "{text}"
    );
    let payloads: Vec<_> = before
        .children
        .iter()
        .filter_map(|node| node.field("instance"))
        .map(|field| field.value.to_string())
        .collect();
    assert_eq!(payloads, ["&str#1", "&str#1"], "{text}");
}

/// A snapshot names layer links by the order it meets them, so a leader and its followers read
/// as one link, two scenes linked the same way snapshot alike whichever links they were built
/// from, and a follower moved off the leader's link reads apart.
///
/// Fails when a link reads by the identity the process minted, which differs between the two
/// scenes.
#[test]
fn links_read_by_their_order_in_the_scene() {
    let size = flui_foundation::geometry::Size::new(40.0, 20.0);
    let linked = |leader: LayerLink, followed: [LayerLink; 2]| {
        let followers = followed
            .into_iter()
            .map(|link| Layer::from(FollowerLayer::new(link)));
        scene(
            std::iter::once(Layer::from(LeaderLayer::new(leader, size))).chain(followers),
            Nesting::Siblings,
        )
    };
    let links = |snapshot: &SnapshotNode| -> Vec<String> {
        snapshot
            .children
            .iter()
            .filter_map(|node| node.field("link"))
            .map(|field| field.value.to_string())
            .collect()
    };
    let (first, second) = (LayerLink::new(), LayerLink::new());
    let before = linked(first, [first, second]);
    let (third, fourth) = (LayerLink::new(), LayerLink::new());
    let after = linked(third, [third, fourth]);

    assert_eq!(
        diff(&before, &after, DiffOptions::default()),
        Vec::new(),
        "{before} and {after}"
    );
    assert_eq!(
        links(&before),
        ["LayerLink#1", "LayerLink#1", "LayerLink#2"],
        "{before}"
    );
    let moved = linked(first, [second, second]);
    assert_eq!(
        links(&moved),
        ["LayerLink#1", "LayerLink#2", "LayerLink#2"],
        "{moved}"
    );
    assert_ne!(
        diff(&before, &moved, DiffOptions::default()),
        Vec::new(),
        "the first follower left the leader's link"
    );
}

/// How [`scene`] places its effects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Nesting {
    /// Each closed before the next, so all sit under the boundary.
    Siblings,
    /// Each left open, so each sits under the one before.
    Chain,
}

/// The snapshot of a scene whose one boundary paints `layers` in order: a picture as a chunk of
/// its commands, any other layer as an effect.
fn scene(layers: impl IntoIterator<Item = Layer>, nesting: Nesting) -> SnapshotNode {
    let mut owner = SceneOwner::new();
    let mut writer = owner.writer();
    let root = writer.current().root();
    let mut content = BoundaryContent::builder();
    let owner_id = RenderId::new(1);
    for (ordinal, layer) in (0..).zip(layers) {
        match Effect::try_from(layer) {
            Err(picture) => {
                let version = writer
                    .next_content_version()
                    .expect("a fresh owner has content versions");
                content.chunk(Arc::new(Chunk::new(
                    owner_id,
                    ordinal,
                    version,
                    picture.picture().clone(),
                )));
            }
            Ok(effect) => {
                content.push_effect(effect, owner_id, ordinal);
                if nesting == Nesting::Siblings {
                    content.pop_effect();
                }
            }
        }
    }
    writer.push(SceneOp::Publish {
        node: root,
        content: Arc::new(content.finish()),
    });
    owner.apply(SURFACE).expect("one boundary applies");
    snapshot(owner.current(), SnapshotQuery::default()).expect("a version has a root")
}

/// The snapshot of `layer`, painted alone in a scene's boundary.
fn one(layer: Layer) -> SnapshotNode {
    let boundary = scene([layer], Nesting::Siblings);
    let [entry] = boundary.children.as_slice() else {
        panic!("the boundary paints the one layer: {boundary}");
    };
    entry.clone()
}

const SURFACE: SurfaceKey = SurfaceKey {
    size: (800, 600),
    generation: flui_foundation::SurfaceGeneration::ZERO,
};

/// The test walkers read every layer of their kind in pre-order: each opacity's alpha, nested
/// and sibling, and how many pictures the tree holds.
///
/// Fails when `opacity_alphas` stops at the first layer or reads out of pre-order, or when
/// `picture_count` answers whether a picture exists.
#[test]
fn the_walkers_read_every_opacity_in_pre_order_and_count_every_picture() {
    use flui_layer::LayerTree;
    use flui_layer::testing::inspect::{opacity_alphas, picture_count};

    let mut tree = LayerTree::new(Layer::from(OffsetLayer::new(Offset::ZERO)));
    let root = tree.root();
    let outer = tree.push_child(root, Layer::from(OpacityLayer::new(0.5)));
    let inner = tree.push_child(outer, Layer::from(OpacityLayer::new(0.25)));
    tree.push_child(inner, filled(Color::RED));
    tree.push_child(outer, filled(Color::GREEN));
    let sibling = tree.push_child(root, Layer::from(OpacityLayer::new(0.75)));
    tree.push_child(sibling, filled(Color::BLUE));

    assert_eq!(opacity_alphas(&tree), vec![0.5, 0.25, 0.75]);
    assert_eq!(picture_count(&tree), 3);
}

/// A group in a target of its own and one that may be drawn in place read apart.
///
/// Fails when an opacity layer reports its alpha and mode alone.
#[test]
fn an_opacity_layers_inspection_prints_its_isolation() {
    let multiply = GroupComposite::new(0.5, BlendMode::Multiply);
    for (composite, isolated) in [(multiply, false), (multiply.isolated(), true)] {
        let root = one(OpacityLayer::group(composite, Offset::ZERO).into());
        assert_eq!(root.get::<bool>("isolated"), Ok(isolated));
    }
}

/// A leader reports what a follower of it is placed by, so two leaders over
/// one rectangle whose ranges end apart, or run apart, read apart.
#[test]
fn a_leader_reports_its_size_and_the_ends_of_its_range() {
    let link = LayerLink::new();
    let leader = |end: f64, direction| {
        let at = |x| TextBox::new(Rect::from_xywh(x, 0.0, 0.0, 10.0), direction);
        one(LeaderLayer::new(link, Size::new(200.0, 10.0))
            .with_parts(Arc::new(LeaderParts::new(at(0.0), at(end), Box::new([]))))
            .into())
    };
    let ltr = TextDirection::Ltr;
    let shown = leader(50.0, ltr);
    assert_eq!(shown.get::<Size>("size"), Ok(Size::new(200.0, 10.0)));
    assert_eq!(
        shown.get::<Rect>("start"),
        Ok(Rect::from_xywh(0.0, 0.0, 0.0, 10.0))
    );
    assert_eq!(
        shown.get::<Rect>("end"),
        Ok(Rect::from_xywh(50.0, 0.0, 0.0, 10.0))
    );
    let direction = |name| {
        Ok(Variant {
            ty: "TextDirection",
            name,
        })
    };
    assert_eq!(shown.get("end_direction"), direction("Ltr"));
    let mirrored = leader(50.0, TextDirection::Rtl);
    assert_eq!(mirrored.get("end_direction"), direction("Rtl"));
    assert_eq!(mirrored.get("start_direction"), direction("Rtl"));
}

/// A follower reports the end it aligns within, and says nothing of the whole
/// leader, the default.
#[test]
fn a_follower_reports_the_part_of_its_leader() {
    let follower = |part| {
        one(FollowerLayer::new(LayerLink::new())
            .with_leader_part(part)
            .into())
    };
    assert_eq!(
        follower(LeaderPart::End).get("leader_part"),
        Ok(Variant {
            ty: "LeaderPart",
            name: "End",
        })
    );
    let whole = follower(LeaderPart::Whole);
    let part = whole.field("leader_part").expect("reported");
    assert!(part.is_default(), "{part:?}");
}
