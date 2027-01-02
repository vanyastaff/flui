//! A sliver's layout places a child under a transform (ADR-0544 §1), and every reader of the
//! placement answers from it: paint, a hit, semantics, input regions, presented nodes,
//! `transform_to` and the inspector.
//!
//! The fixture is a 200 x 100 viewport, which clips, over one sliver that fills it and places its
//! children as the test states; each child is a [`Tile`].

use std::cell::Cell;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Offset, Point, Rect, Size};
use flui_foundation::{Leaf, RenderId, Variable};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::HitTestResult;
use flui_layer::{
    BoundaryContent, ContentVersion, Entry, Layer, MotionTrack, Spring, SpringTrack, TrackTime,
    TransformMotion, TransformTrack,
};
use flui_objects::{
    RenderPaintAnchor, RenderRepaintBoundary, RenderSliverToBoxAdapter, RenderViewport,
};
use flui_painting::DrawOp;
use flui_painting::paint::{Clip, Paint};
use flui_painting::styling::Color;
use flui_rendering::{
    NonFinitePlacement, RenderError, RenderResult, TextContextHandle,
    constraints::{
        AxisDirection, BoxConstraints, GrowthDirection, SliverConstraints, SliverGeometry,
    },
    context::{
        BoxLayoutContext, PaintAnchor, PaintContext, SliverHitTestContext, SliverLayoutContext,
    },
    input_regions::{InputRegion, InputRegionKind, InputRegionSink},
    layout::Mounted,
    parent_data::{BoxParentData, SliverParentData},
    pipeline::PipelineOwner,
    testing::{
        DrawList, RenderLabelRegistry, SceneHost, TreeNode, box_node, edit_render_object,
        sliver_node, tree,
    },
    traits::{PaintEffects, RenderBox, RenderSliver},
    view::{ScrollDirection, ScrollPosition},
};
use flui_semantics::SemanticsConfiguration;

const WINDOW: Size = Size::new(200.0, 100.0);
/// The size every tile takes.
const TILE: Size = Size::new(40.0, 20.0);
const NAMES: [&str; 4] = ["tile0", "tile1", "tile2", "tile3"];

type Context<'a, 'ctx> = &'a mut SliverLayoutContext<'ctx, Variable, SliverParentData>;
type Placement = Rc<dyn Fn(Context<'_, '_>) -> RenderResult<()>>;

/// What a [`Placer`] does with one child.
#[derive(Clone, Copy, Debug)]
enum Place {
    /// Laid out and positioned.
    At(Offset),
    /// Laid out and placed under a transform.
    Under(Offset, Matrix4),
    /// Laid out, and its position not named.
    Kept,
    /// Not laid out.
    Skipped,
}

/// Lays out box child `index` and answers its size, or a sliver child in the whole of the sliver.
fn lay_out(ctx: Context<'_, '_>, index: usize, slivers: bool) -> RenderResult<()> {
    if slivers {
        let constraints = *ctx.constraints();
        ctx.layout_child(index, constraints).map(drop)
    } else {
        ctx.layout_box_child(index, BoxConstraints::loose(WINDOW))
            .map(drop)
    }
}

/// Places the box children, or the sliver ones, as `places` says, one after another.
fn placing(places: impl Into<Vec<Place>>, slivers: bool) -> Placement {
    let places = places.into();
    Rc::new(move |ctx| {
        for (index, place) in places.iter().enumerate() {
            if !matches!(place, Place::Skipped) {
                lay_out(ctx, index, slivers)?;
            }
            match *place {
                Place::At(offset) => ctx.position_child(index, offset),
                Place::Under(offset, transform) => ctx
                    .place_child_under(index, offset, transform)
                    .expect("the test states a finite placement"),
                Place::Kept | Place::Skipped => {}
            }
        }
        Ok(())
    })
}

/// A sliver that fills what the viewport gives it and places its children by a function.
struct Placer {
    place: Placement,
    effects: PaintEffects,
    /// The part of its paint extent, from its leading edge, that takes hits.
    hit_extent: Option<f64>,
    /// What it clips its children to.
    clip: Option<Rect>,
    /// Whether it hands a press on at its own position, and not at each child's offset.
    passes_press: bool,
}

impl Placer {
    fn new(place: Placement) -> Self {
        Self {
            place,
            effects: PaintEffects::NONE,
            hit_extent: None,
            clip: None,
            passes_press: false,
        }
    }
}

impl fmt::Debug for Placer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Placer").finish_non_exhaustive()
    }
}

impl flui_foundation::inspect::Inspect for Placer {
    fn kind(&self) -> &'static str {
        "Placer"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderSliver for Placer {
    type Arity = Variable;
    type ParentData = SliverParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut SliverLayoutContext<'_, Variable, SliverParentData>,
    ) -> RenderResult<SliverGeometry> {
        (self.place)(ctx)?;
        let extent = ctx.constraints().remaining_paint_extent;
        Ok(SliverGeometry::new(extent, extent, 0.0)
            .with_max_paint_extent(extent)
            .with_hit_test_extent(self.hit_extent.unwrap_or(extent))
            // So that the viewport clips.
            .with_visual_overflow(true))
    }

    fn hit_test_children(
        &self,
        ctx: &mut SliverHitTestContext<'_, Variable, SliverParentData>,
    ) -> bool {
        (0..ctx.child_count()).rev().any(|child| {
            if self.passes_press {
                let position = *ctx.position();
                ctx.hit_test_child(child, position)
            } else {
                ctx.hit_test_child_at_layout_offset(child)
            }
        })
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Variable>) {
        if let Some(clip) = self.clip {
            ctx.with_clip_rect(clip, Clip::HardEdge, PaintContext::paint_children);
        } else {
            ctx.paint_children();
        }
    }

    fn paint_effects(&self, _size: Size) -> Option<PaintEffects> {
        Some(self.effects.clone())
    }
}

/// A 40 x 20 box that takes hits, fills itself, reports itself as an input region and has a
/// semantics node.
#[derive(Clone, Debug)]
struct Tile {
    color: Color,
    paints: Rc<Cell<usize>>,
    /// The paint anchor it saw last, where it reads one.
    anchor: Option<Rc<Cell<Option<PaintAnchor>>>>,
}

impl Tile {
    fn new(index: u8) -> Self {
        Self {
            color: Color::rgb(200, index, 0),
            paints: Rc::default(),
            anchor: None,
        }
    }
}

impl flui_foundation::inspect::Inspect for Tile {
    fn kind(&self) -> &'static str {
        "Tile"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for Tile {
    type Arity = Leaf;
    type ParentData = BoxParentData;
    const REPORTS_INPUT_REGIONS: bool = true;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Leaf, BoxParentData>,
    ) -> RenderResult<Size> {
        Ok(ctx.constrain(TILE))
    }

    fn paint(&self, ctx: &mut PaintContext<'_, Leaf>) {
        self.paints.set(self.paints.get() + 1);
        if let Some(anchor) = &self.anchor {
            anchor.set(ctx.paint_anchor());
        }
        let own = Rect::from_origin_size(Point::ZERO, ctx.size());
        ctx.canvas().draw_rect(own, &Paint::fill(self.color));
    }

    fn describe_input_regions(&self, size: Size, regions: &mut InputRegionSink) {
        regions.add(
            InputRegionKind::SystemGestureExclusion,
            Rect::from_origin_size(Point::ZERO, size),
        );
    }

    fn describe_semantics_configuration(&self, config: &mut SemanticsConfiguration) {
        config.set_semantics_boundary(true);
        config.set_label("tile");
    }
}

/// A mounted tree and the scene it paints into.
struct Rig {
    owner: PipelineOwner,
    scene: SceneHost,
    labels: RenderLabelRegistry,
}

impl Rig {
    fn mount(root: TreeNode) -> Self {
        let mut owner = PipelineOwner::new(TextContextHandle::standalone());
        let (root, labels) = tree::mount(&mut owner, root);
        owner.set_root_id(Some(root));
        owner.set_root_constraints(Some(BoxConstraints::tight(WINDOW)));
        owner.set_semantics_enabled(true);
        let mut rig = Self {
            owner,
            scene: SceneHost::new(),
            labels,
        };
        rig.frame();
        rig
    }

    /// A viewport along `axis` over a [`Placer`] of tiles, one for each place.
    fn over(axis: AxisDirection, places: &[Place]) -> Self {
        let tiles = tiles(places.len());
        Self::mount(viewport(axis, placer(places).children(tiles)))
    }

    fn frame(&mut self) {
        let _ = self
            .scene
            .run_frame(&mut self.owner)
            .expect("the frame succeeds");
    }

    fn id(&self, label: &str) -> RenderId {
        self.labels.get(label).expect("the node is labelled")
    }

    fn root(&self) -> RenderId {
        self.owner.root_id().expect("a root is mounted")
    }

    /// Lays the sliver labelled `sliver` out again with `place` and runs a frame.
    fn place_by(&mut self, sliver: &str, place: Placement) {
        let id = self.id(sliver);
        edit_render_object::<Placer, _>(&mut self.owner, id, |placer| placer.place = place);
        self.owner.mark_needs_layout(id);
        self.frame();
    }

    fn place(&mut self, places: &[Place]) {
        self.place_by("placer", placing(places, false));
    }

    /// The rects of tile `index` in the scene, as drawn in the window.
    fn drawn(&self, index: u8) -> Vec<Rect> {
        DrawList::of_scene(Some(self.scene.version()), |_| true)
            .iter()
            .filter_map(|command| match &command.op {
                DrawOp::Rect { rect, paint } if paint.color == Color::rgb(200, index, 0) => {
                    Some(bounds(&command.transform, *rect))
                }
                _ => None,
            })
            .collect()
    }

    fn regions(&self) -> Vec<Rect> {
        self.owner
            .input_regions()
            .iter()
            .map(InputRegion::rect)
            .collect()
    }

    fn presented(&self, label: &str, at: TrackTime) -> Option<Rect> {
        let id = self.id(label);
        let nodes = self.owner.presented_nodes(at);
        nodes
            .iter()
            .find(|node| node.id == id)
            .map(|node| node.rect)
    }

    fn published(&self, label: &str) -> Option<Rect> {
        let owner = self.owner.semantics_owner().expect("semantics is enabled");
        let node = owner
            .tree()
            .find_by_accessibility_id(self.id(label).into())?;
        owner.tree().window_rect(node)
    }

    /// The path at `(x, y)` in the window, each node with the point in its own coordinates.
    fn hit(&self, x: f64, y: f64) -> Vec<(RenderId, Offset)> {
        let mut result = HitTestResult::new();
        self.owner
            .hit_test(Offset::new(x, y), PointerKind::Touch, &mut result);
        result
            .path()
            .iter()
            .map(|entry| {
                let to_local = entry.transform().expect("an entry carries its transform");
                let (x, y) = to_local
                    .unproject_to_plane(x, y)
                    .expect("the point meets the node's plane");
                (entry.target, Offset::new(x, y))
            })
            .collect()
    }

    fn hits(&self, label: &str, x: f64, y: f64) -> bool {
        let id = self.id(label);
        self.hit(x, y).iter().any(|(target, _)| *target == id)
    }

    /// The content of the frame and of each repaint boundary in it.
    fn contents(&self) -> Vec<Arc<BoundaryContent>> {
        let version = self.scene.version();
        version
            .nodes()
            .map(|node| Arc::clone(node.content()))
            .collect()
    }

    /// The version the one chunk of `label` was recorded as.
    fn recording(&self, label: &str) -> ContentVersion {
        let id = self.id(label);
        let versions: Vec<_> = self
            .contents()
            .iter()
            .flat_map(|content| content.entries())
            .filter_map(|entry| match entry {
                Entry::Chunk { chunk, .. } if chunk.owner() == id => Some(chunk.version()),
                _ => None,
            })
            .collect();
        assert_eq!(versions.len(), 1, "the node painted one chunk");
        versions[0]
    }

    /// The transform layers of the scene, each with whether it is at rest.
    fn transform_layers(&self) -> Vec<(Matrix4, bool)> {
        self.contents()
            .iter()
            .flat_map(|content| content.effect_layers())
            .filter_map(|(_, layer)| match layer {
                Layer::Transform(layer) => {
                    Some((layer.transform(), layer.motion() == TransformMotion::AtRest))
                }
                _ => None,
            })
            .collect()
    }
}

fn tiles(count: usize) -> Vec<TreeNode> {
    (0u8..)
        .zip(NAMES)
        .take(count)
        .map(|(index, name)| box_node(Tile::new(index)).label(name))
        .collect()
}

fn viewport(axis: AxisDirection, sliver: TreeNode) -> TreeNode {
    let cross = match axis {
        AxisDirection::TopToBottom | AxisDirection::BottomToTop => AxisDirection::LeftToRight,
        AxisDirection::LeftToRight | AxisDirection::RightToLeft => AxisDirection::TopToBottom,
    };
    box_node(RenderViewport::with_offset(
        axis,
        cross,
        ScrollPosition::fixed(0.0),
    ))
    .label("viewport")
    .child(sliver)
}

fn placer(places: &[Place]) -> TreeNode {
    sliver_node(Placer::new(placing(places, false))).label("placer")
}

/// Where `transform` puts `(x, y)` of the plane, by its rows.
fn mapped(transform: &Matrix4, x: f64, y: f64) -> (f64, f64) {
    let m = &transform.m;
    let w = m[3] * x + m[7] * y + m[15];
    (
        (m[0] * x + m[4] * y + m[12]) / w,
        (m[1] * x + m[5] * y + m[13]) / w,
    )
}

/// The box around the corners of `rect` under `transform`.
fn bounds(transform: &Matrix4, rect: Rect) -> Rect {
    let corners = [
        mapped(transform, rect.left(), rect.top()),
        mapped(transform, rect.right(), rect.top()),
        mapped(transform, rect.right(), rect.bottom()),
        mapped(transform, rect.left(), rect.bottom()),
    ];
    let (xs, ys) = (corners.map(|(x, _)| x), corners.map(|(_, y)| y));
    Rect::from_ltrb(
        xs.into_iter().fold(f64::INFINITY, f64::min),
        ys.into_iter().fold(f64::INFINITY, f64::min),
        xs.into_iter().fold(f64::NEG_INFINITY, f64::max),
        ys.into_iter().fold(f64::NEG_INFINITY, f64::max),
    )
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[track_caller]
fn assert_close(read: Rect, expected: Rect, what: &str) {
    let same = close(read.left(), expected.left())
        && close(read.top(), expected.top())
        && close(read.right(), expected.right())
        && close(read.bottom(), expected.bottom());
    assert!(same, "{what}: {read:?}, not {expected:?}");
}

const AXES: [AxisDirection; 4] = [
    AxisDirection::TopToBottom,
    AxisDirection::BottomToTop,
    AxisDirection::LeftToRight,
    AxisDirection::RightToLeft,
];

/// A scale that differs by axis with a shift.
fn squeezed() -> Matrix4 {
    Matrix4::translation(6.0, 3.0, 0.0) * Matrix4::scaling(1.5, 0.5, 1.0)
}

/// A scale under a perspective row, with a depth the plane drops.
fn receding() -> Matrix4 {
    let mut transform = Matrix4::scaling(1.5, 1.2, 1.0);
    transform.m[3] = 0.004;
    transform.m[7] = -0.002;
    transform.m[14] = 7.0;
    transform
}

/// Every reader of the placement puts tile 0, whose space `step` maps into the window, where
/// `step` does.
#[track_caller]
fn assert_readers_agree(rig: &Rig, step: &Matrix4, case: &str) {
    let own = Rect::from_origin_size(Point::ZERO, TILE);
    let expected = bounds(step, own);
    let tile = rig.id("tile0");

    let mapping = rig
        .owner
        .transform_to(tile, rig.root())
        .expect("the tile is laid out");
    assert_close(
        bounds(&mapping, own),
        expected,
        &format!("{case}: transform_to"),
    );
    let placement = rig
        .owner
        .presented_placement(tile)
        .expect("the tile is presented");
    assert_close(
        bounds(&placement.transform, own),
        expected,
        &format!("{case}: the presented placement"),
    );
    assert_close(
        rig.presented("tile0", TrackTime::REST)
            .expect("the tile is presented"),
        expected,
        &format!("{case}: the presented node"),
    );
    let regions = rig.regions();
    assert_eq!(regions.len(), 1, "{case}: one input region");
    assert_close(regions[0], expected, &format!("{case}: the input region"));
    assert_close(
        rig.published("tile0").expect("the tile is announced"),
        expected,
        &format!("{case}: the semantics node"),
    );
    let drawn = rig.drawn(0);
    assert_eq!(drawn.len(), 1, "{case}: drawn once");
    assert_close(drawn[0], expected, &format!("{case}: the drawing"));

    // Near each corner of the tile, inside it and outside.
    for (x, y) in [(1.0, 1.0), (39.0, 1.0), (39.0, 19.0), (1.0, 19.0)] {
        let (seen_x, seen_y) = mapped(step, x, y);
        let path = rig.hit(seen_x, seen_y);
        let (hit, local) = *path.first().unwrap_or_else(|| {
            panic!("{case}: the tile's point ({x}, {y}) at ({seen_x}, {seen_y}) is hit")
        });
        assert_eq!(hit, tile, "{case}");
        assert!(
            close(local.dx, x) && close(local.dy, y),
            "{case}: the entry of ({x}, {y}) reads {local:?}"
        );
        let past = |at: f64, end: f64| if at < end / 2.0 { -1.0 } else { end + 1.0 };
        let (seen_x, seen_y) = mapped(step, past(x, TILE.width), past(y, TILE.height));
        assert!(
            !rig.hits("tile0", seen_x, seen_y),
            "{case}: past the corner ({x}, {y}) the tile is missed"
        );
    }
}

fn at(offset: Offset) -> Matrix4 {
    Matrix4::translation(offset.dx, offset.dy, 0.0)
}

const PLACE: Offset = Offset::new(70.0, 40.0);

/// Every reader takes the transform from the one record: over the four axis directions, under a
/// scale and under a perspective row.
///
/// Red-check: leave the child's transform out of `RenderTree::child_step`, of the sliver's hit
/// walk or of the paint walk.
/// ```diff
/// src/storage/tree.rs
/// -            Some(placed_under) => step * placed_under,
/// +            Some(_) => step,
/// ```
/// ```diff
/// src/pipeline/owner/hit_test.rs
///  .with_paint_offset(child_offset, |result| {
/// -                        let transform = self.render_tree.child_transform(child_id, child_node);
/// +                        let transform = self.render_tree.child_transform(child_id, child_node).filter(|_| false);
/// ```
/// ```diff
/// src/pipeline/owner/paint.rs
/// -                        let matrix = Matrix4::translation(place.dx, place.dy, 0.0) * transform;
/// +                        let matrix = Matrix4::translation(place.dx, place.dy, 0.0) * transform * transform.try_inverse().unwrap_or(transform);
/// ```
#[test]
fn every_reader_of_a_placed_transform_answers_the_same_corner() {
    for axis in AXES {
        for (name, transform) in [("a scale", squeezed()), ("a perspective", receding())] {
            let rig = Rig::over(axis, &[Place::Under(PLACE, transform)]);
            let step = at(PLACE) * transform;
            assert_readers_agree(&rig, &step, &format!("{axis:?}, {name}"));
        }
    }
}

/// Below a sliver whose content a motion track moves, the presented walk reads the track at the
/// time it asks about, and the child's transform after it.
#[test]
fn a_placed_transform_is_presented_under_a_parent_a_track_moves() {
    let start = TrackTime::from_nanos(2_000_000_000);
    let spring = Spring::try_with_damping_ratio(1.0, 900.0, 1.0).expect("a spring");
    let axis = |to: f64| {
        MotionTrack::from(SpringTrack::try_new(spring, start, 0.0, to, 0.25).expect("an axis"))
    };
    let track = Arc::new(TransformTrack::translation(axis(30.0), axis(0.0)));
    let mut sliver = Placer::new(placing([Place::Under(PLACE, squeezed())], false));
    sliver.effects.track = Some(Arc::clone(&track));
    let rig = Rig::mount(viewport(
        AxisDirection::TopToBottom,
        sliver_node(sliver).label("placer").children(tiles(1)),
    ));

    let own = Rect::from_origin_size(Point::ZERO, TILE);
    let on_its_way = TrackTime::from_nanos(2_050_000_000);
    for time in [start, on_its_way, TrackTime::REST] {
        let step = track.matrix_at(time) * at(PLACE) * squeezed();
        assert_close(
            rig.presented("tile0", time).expect("the tile is presented"),
            bounds(&step, own),
            &format!("{time:?}"),
        );
    }
    let moved = track.matrix_at(on_its_way).m[12];
    assert!(
        moved > 0.0 && moved < 30.0,
        "premise: the track is moving, at {moved}"
    );
}

/// A child placed by its offset alone is mapped by it alone, whether or not a sibling is placed
/// under a transform, and opens no layer.
#[test]
fn a_sliver_that_places_no_child_under_a_transform_maps_its_children_as_before() {
    for axis in AXES {
        let rig = Rig::over(axis, &[Place::At(PLACE)]);
        assert_readers_agree(&rig, &at(PLACE), &format!("{axis:?}"));
        assert_eq!(rig.transform_layers(), [], "{axis:?}: no layer is opened");
    }
}

/// The step holds the plane alone, and the layer says it is at rest: the transform follows a
/// scroll offset, which is layout (ADR-0425 §2).
#[test]
fn a_child_placed_under_a_transform_is_drawn_in_a_layer_at_rest() {
    let rig = Rig::over(
        AxisDirection::TopToBottom,
        &[Place::Under(PLACE, receding())],
    );
    assert_eq!(
        rig.transform_layers(),
        [(at(PLACE) * receding().flattened(), true)]
    );
}

/// A press on a transformed child reaches it in its own coordinates, and a sliver placed under a
/// transform passes the press on in the axes it was laid out along.
#[test]
fn a_hit_under_a_transformed_sliver_child_carries_its_transform() {
    let outer = Matrix4::translation(10.0, 5.0, 0.0) * Matrix4::scaling(0.5, 0.8, 1.0);
    for axis in AXES {
        for (inner, inner_step) in [
            (Place::At(PLACE), at(PLACE)),
            (Place::Under(PLACE, squeezed()), at(PLACE) * squeezed()),
        ] {
            for (shift, passes_press) in [(Offset::new(4.0, 2.0), false), (Offset::ZERO, true)] {
                let mut placer_of_sliver = Placer::new(placing([Place::Under(shift, outer)], true));
                placer_of_sliver.passes_press = passes_press;
                let within = sliver_node(placer_of_sliver)
                    .label("outer")
                    .child(placer(&[inner]).children(tiles(1)));
                let rig = Rig::mount(viewport(axis, within));
                assert_readers_agree(
                    &rig,
                    &(at(shift) * outer * inner_step),
                    &format!("{axis:?}, {inner:?} in a sliver under a transform, {passes_press}"),
                );
            }
        }
    }
}

/// The upper of two slivers placed under a transform takes the press where it draws, and lets it
/// through to the lower one where it does not.
#[test]
fn a_sliver_under_a_transform_hides_the_one_below_only_where_it_draws() {
    // The lower tile is twice as wide, and the upper one covers its right half.
    let wide = Place::Under(Offset::ZERO, Matrix4::scaling(2.0, 1.0, 1.0));
    let right = Place::At(Offset::new(TILE.width, 0.0));
    let slivers = [wide, right]
        .into_iter()
        .zip(tiles(2))
        .map(|(place, tile)| sliver_node(Placer::new(placing([place], false))).child(tile));
    let step = Matrix4::translation(10.0, 5.0, 0.0);
    let both = Placer::new(placing([Place::Under(Offset::ZERO, step); 2], true));
    let rig = Rig::mount(viewport(
        AxisDirection::TopToBottom,
        sliver_node(both).label("both").children(slivers),
    ));

    for (x, taken, missed) in [(20.0, "tile0", "tile1"), (60.0, "tile1", "tile0")] {
        assert!(rig.hits(taken, x, 10.0), "{taken} is on top at {x}");
        assert!(rig.hits("both", x, 10.0), "their parent is on the path");
        assert!(!rig.hits(missed, x, 10.0), "{missed} is not reached at {x}");
    }
    assert!(!rig.hits("both", 150.0, 10.0), "past both tiles");
}

/// A matrix with no inverse on the plane draws nothing and is never hit, and the sliver's own
/// extent is asked before any child, in the sliver's space.
#[test]
fn a_child_without_an_inverse_is_missed_and_the_slivers_extent_is_asked_first() {
    let flat = Matrix4::scaling(0.0, 1.0, 1.0);
    let rig = Rig::over(
        AxisDirection::TopToBottom,
        &[
            Place::At(PLACE),
            Place::Under(PLACE, flat),
            Place::Under(PLACE, Matrix4::scaling(1.0, 0.0, 1.0)),
        ],
    );
    let path = rig.hit(PLACE.dx + 1.0, PLACE.dy + 1.0);
    assert_eq!(
        path.first().map(|(id, _)| *id),
        Some(rig.id("tile0")),
        "the press falls through the two flat ones"
    );

    let mut short = Placer::new(placing([Place::Under(Offset::ZERO, at(PLACE))], false));
    short.hit_extent = Some(PLACE.dy + 10.0);
    let rig = Rig::mount(viewport(
        AxisDirection::TopToBottom,
        sliver_node(short).label("placer").children(tiles(1)),
    ));
    assert!(rig.hits("tile0", PLACE.dx + 1.0, PLACE.dy + 9.0));
    assert!(
        !rig.hits("tile0", PLACE.dx + 1.0, PLACE.dy + 11.0),
        "the tile is drawn there, past what the sliver takes"
    );
}

/// A later layout that positions the child drops its transform; one that lays it out and names no
/// position keeps it, as it keeps the offset.
#[test]
fn a_child_placed_plainly_drops_its_transform() {
    let mut rig = Rig::over(
        AxisDirection::TopToBottom,
        &[Place::Under(PLACE, squeezed())],
    );
    rig.place(&[Place::Kept]);
    assert_readers_agree(&rig, &(at(PLACE) * squeezed()), "laid out and not placed");
    rig.place(&[Place::At(PLACE)]);
    assert_readers_agree(&rig, &at(PLACE), "placed plainly");
    assert_eq!(rig.transform_layers(), [], "the layer is gone");
    rig.place(&[Place::Under(PLACE, receding())]);
    assert_readers_agree(&rig, &(at(PLACE) * receding()), "placed under another");

    // Of several calls in one pass the last one stands.
    rig.place_by(
        "placer",
        Rc::new(|ctx| {
            lay_out(ctx, 0, false)?;
            ctx.place_child_under(0, Offset::ZERO, squeezed())
                .expect("finite");
            ctx.position_child(0, PLACE);
            Ok(())
        }),
    );
    assert_readers_agree(&rig, &at(PLACE), "positioned after a transform");
    rig.place_by(
        "placer",
        Rc::new(|ctx| {
            lay_out(ctx, 0, false)?;
            ctx.position_child(0, Offset::ZERO);
            ctx.place_child_under(0, Offset::ZERO, receding())
                .expect("finite");
            ctx.place_child_under(0, PLACE, squeezed()).expect("finite");
            Ok(())
        }),
    );
    assert_readers_agree(&rig, &(at(PLACE) * squeezed()), "placed under two in turn");
}

/// A child that another parent takes over leaves its place and its transform behind, with a sliver
/// that lays it out and names no position, with one that is refused the first place it names, and
/// with a box.
///
/// Red-check: keep the old placement of a refused child; let a box keep the transform.
/// ```diff
/// src/pipeline/owner/subtree_arena.rs
/// -                    if node.is_placed_by_another(frame.id()) {
/// +                    if false {
/// ```
/// ```diff
/// src/pipeline/owner/subtree_arena.rs
///  fn transform(&self) -> StagedTransform {
/// -        StagedTransform::Cleared
/// +        StagedTransform::Kept
/// ```
#[test]
fn a_child_another_parent_took_over_drops_its_transform() {
    let taken_over = |other: TreeNode| {
        let placer = placer(&[Place::Under(PLACE, squeezed())]).children(tiles(1));
        let mut rig = Rig::mount(viewport(AxisDirection::TopToBottom, placer).child(other));
        let (tile, to) = (rig.id("tile0"), rig.id("other"));
        tree::append_child(&mut rig.owner, to, tile);
        let id = rig.id("placer");
        edit_render_object::<Placer, _>(&mut rig.owner, id, |placer| {
            placer.place = placing([], false);
        });
        rig.owner.mark_needs_layout(id);
        rig.owner.mark_needs_layout(to);
        rig
    };
    let step = |rig: &Rig| {
        rig.owner
            .transform_to(rig.id("tile0"), rig.id("other"))
            .expect("the tile is laid out")
    };

    for refused_first in [false, true] {
        let other = sliver_node(Placer::new(placing([], false))).label("other");
        let mut rig = taken_over(other);
        if refused_first {
            rig.place_by(
                "other",
                Rc::new(|ctx| {
                    lay_out(ctx, 0, false)?;
                    let nowhere = Offset::new(f64::NAN, 0.0);
                    assert!(ctx.place_child_under(0, nowhere, squeezed()).is_err());
                    Ok(())
                }),
            );
        }
        rig.place_by("other", placing([Place::Kept], false));
        assert_eq!(step(&rig), Matrix4::IDENTITY, "refused: {refused_first}");
    }

    let other = box_node(Mounted::new(RenderRepaintBoundary)).label("other");
    let mut rig = taken_over(sliver_node(RenderSliverToBoxAdapter::new()).child(other));
    rig.frame();
    assert_eq!(step(&rig), Matrix4::IDENTITY, "a box");
}

/// A layout that fails after it placed a child commits neither its offset nor its transform: what
/// the last good one committed stands.
///
/// Red-check: write the transform where the layout states it.
/// ```diff
/// src/pipeline/owner/subtree_arena.rs
///  reason = "ADR-0287: a sliver's perform_layout runs contained; a panic poisons the node"
///  )]
///  let unwind_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
///  render_object.perform_layout_raw(&mut ctx)
///  }));
///  drop(work);
/// let geometry = match unwind_result {
/// -            Ok(inner) => inner?,
/// +            Ok(Ok(inner)) => inner,
/// +            Ok(Err(error)) => {
/// +                child_states.commit_placement(&frame, &staged_transforms);
/// +                return Err(error);
/// +            }
/// ```
#[test]
fn a_failed_layout_commits_no_transform() {
    for panics in [false, true] {
        let mut rig = Rig::over(
            AxisDirection::TopToBottom,
            &[Place::Under(PLACE, squeezed())],
        );
        let (tile, sliver) = (rig.id("tile0"), rig.id("placer"));
        let good = at(PLACE) * squeezed();
        assert_eq!(rig.owner.transform_to(tile, sliver), Some(good));

        let id = rig.id("placer");
        edit_render_object::<Placer, _>(&mut rig.owner, id, |placer| {
            placer.place = Rc::new(move |ctx| {
                lay_out(ctx, 0, false)?;
                ctx.place_child_under(0, Offset::ZERO, receding())
                    .expect("finite");
                assert!(!panics, "the layout of this sliver panics");
                Err(RenderError::InvalidConstraints {
                    render_object: "Placer",
                    reason: "the test fails it",
                })
            });
        });
        rig.owner.mark_needs_layout(id);
        let _ = rig.scene.run_frame(&mut rig.owner);
        assert_eq!(
            rig.owner.transform_to(tile, sliver),
            Some(good),
            "panics: {panics}"
        );
    }
}

/// A placement with a value that is not finite is refused, and the child is not placed: not
/// painted, not hit, not published, in its first layout, where nobody stamped it yet, and after a
/// good one. Its siblings stand, and it is back once it is placed.
///
/// Red-check: leave the refused child's stamp alone, and it shows at its last place.
/// ```diff
/// src/context/layout.rs
/// -            self.walk.unplace_child(index);
/// ```
#[test]
fn a_non_finite_transform_places_no_child() {
    let with = |index: usize, value: f64| {
        let mut transform = squeezed();
        transform.m[index] = value;
        transform
    };
    // Finite against the offset as it is given, and not as the map of the plane a reader composes.
    let mut halved = at(Offset::new(f64::MAX * 0.4, 0.0));
    halved.m[15] = 0.5;
    let refused: [(&str, Offset, Matrix4); 7] = [
        ("a NaN in the linear part", PLACE, with(0, f64::NAN)),
        ("an infinity in the shift", PLACE, with(13, f64::INFINITY)),
        ("a NaN in the depth row", PLACE, with(10, f64::NAN)),
        (
            "a NaN in the offset",
            Offset::new(f64::NAN, 0.0),
            squeezed(),
        ),
        (
            "an infinite offset",
            Offset::new(0.0, f64::NEG_INFINITY),
            squeezed(),
        ),
        (
            "a shift past the largest number",
            Offset::new(f64::MAX, 0.0),
            at(Offset::new(f64::MAX, 0.0)),
        ),
        (
            "a shift past it once the common divisor is taken out",
            Offset::new(f64::MAX * 0.9, 0.0),
            halved,
        ),
    ];
    for (case, offset, transform) in refused {
        let refusing = |positioned_first: bool| -> Placement {
            Rc::new(move |ctx| {
                lay_out(ctx, 0, false)?;
                if positioned_first {
                    ctx.position_child(0, PLACE);
                }
                let answer: Result<(), NonFinitePlacement> =
                    ctx.place_child_under(0, offset, transform);
                let error = answer.expect_err("the placement is not finite");
                assert_eq!(error.index, 0);
                lay_out(ctx, 1, false)?;
                ctx.position_child(1, Offset::ZERO);
                Ok(())
            })
        };
        let absent = |rig: &Rig, when: &str| {
            assert_eq!(rig.drawn(0), [], "{case}, {when}: not painted");
            assert_eq!(rig.drawn(1).len(), 1, "{case}, {when}: its sibling is");
            assert_eq!(rig.regions().len(), 1, "{case}, {when}: no region");
            assert_eq!(
                rig.presented("tile0", TrackTime::REST),
                None,
                "{case}, {when}"
            );
            assert_eq!(
                rig.published("tile0"),
                None,
                "{case}, {when}: not announced"
            );
            assert!(rig.published("tile1").is_some(), "{case}, {when}");
            for (x, y) in [(0.5, 0.5), (PLACE.dx + 7.0, PLACE.dy + 4.0)] {
                assert!(!rig.hits("tile0", x, y), "{case}, {when}: not hit");
            }
        };
        let sliver = sliver_node(Placer::new(refusing(false))).label("placer");
        let mut rig = Rig::mount(viewport(
            AxisDirection::TopToBottom,
            sliver.children(tiles(2)),
        ));
        absent(&rig, "in its first layout");
        rig.place(&[Place::Under(PLACE, squeezed()), Place::Skipped]);
        assert_readers_agree(&rig, &(at(PLACE) * squeezed()), case);
        for positioned_first in [false, true] {
            rig.place_by("placer", refusing(positioned_first));
            absent(&rig, "after a good layout");
        }
        rig.place(&[Place::Kept, Place::Skipped]);
        assert_readers_agree(&rig, &(at(PLACE) * squeezed()), "where it was placed last");
        // Refused, then placed by the same pass.
        rig.place_by(
            "placer",
            Rc::new(move |ctx| {
                lay_out(ctx, 0, false)?;
                assert!(ctx.place_child_under(0, offset, transform).is_err());
                ctx.position_child(0, PLACE);
                Ok(())
            }),
        );
        assert_readers_agree(&rig, &at(PLACE), case);
    }
}

/// A child whose transform or offset alone changed is drawn from the recording it had: an inline
/// one keeps its chunk, one that is a repaint boundary is not painted again.
#[test]
fn a_child_whose_transform_changed_keeps_its_recording() {
    let apart = Tile::new(1);
    let paints = Rc::clone(&apart.paints);
    let places = |offset, transform| [Place::Under(offset, transform); 2];
    let sliver = placer(&places(PLACE, squeezed()))
        .child(box_node(Tile::new(0)).label("tile0"))
        .child(
            box_node(Mounted::new(RenderRepaintBoundary))
                .label("boundary")
                .child(box_node(apart).label("tile1")),
        );
    let mut rig = Rig::mount(viewport(AxisDirection::TopToBottom, sliver));
    let recording = rig.recording("tile0");
    let own = Rect::from_origin_size(Point::ZERO, TILE);
    for (offset, transform) in [
        (PLACE, receding()),
        (Offset::new(20.0, 30.0), receding()),
        (Offset::new(20.0, 30.0), squeezed()),
    ] {
        rig.place(&places(offset, transform));
        let expected = bounds(&(at(offset) * transform), own);
        for tile in [0, 1] {
            let drawn = rig.drawn(tile);
            assert_eq!(drawn.len(), 1);
            assert_close(drawn[0], expected, "the tile moved");
        }
        assert_eq!(rig.recording("tile0"), recording, "the chunk is kept");
        assert_eq!(paints.get(), 1, "the boundary is not painted again");
    }
}

/// What a clip hides is asked where the child is drawn: one laid out past the clip and brought in
/// by its transform is in the scene, first painted or painted again, though the reach kept of it
/// from the frames before says it is outside.
///
/// Red-check: leave out a child under a transform by the clip of its parent.
/// ```diff
/// src/pipeline/owner/paint.rs
/// +                        if painted_box(child_node).is_some_and(|own| {
/// +                            !Reach::Within(own.translate_offset(place)).shows_through(reach.cull())
/// +                        }) {
/// +                            continue;
/// +                        }
///  let matrix = Matrix4::translation(place.dx, place.dy, 0.0) * transform;
/// ```
#[test]
fn a_child_a_clip_hides_only_at_its_untransformed_place_is_painted() {
    let past = Offset::new(10.0, 150.0);
    let lifted = Matrix4::translation(0.0, -120.0, 0.0);
    let places = |last: Place| {
        [
            Place::At(Offset::ZERO),
            Place::At(Offset::new(0.0, 30.0)),
            last,
        ]
    };
    let shown = [Rect::from_ltrb(10.0, 30.0, 50.0, 50.0)];
    let mut rig = Rig::over(
        AxisDirection::TopToBottom,
        &places(Place::Under(past, lifted)),
    );
    assert_eq!(rig.drawn(2), shown, "in the first frame");
    let sliver = rig.id("placer");
    rig.owner.mark_needs_paint(sliver);
    rig.frame();
    assert_eq!(rig.drawn(2), shown, "painted again");

    rig.place(&places(Place::At(past)));
    assert_eq!(rig.drawn(2), [], "placed plainly it is past the clip");
    rig.owner.mark_needs_paint(sliver);
    rig.frame();
    assert_eq!(rig.drawn(2), [], "and its reach is kept");
    rig.place(&places(Place::Under(past, lifted)));
    assert_eq!(rig.drawn(2), shown, "and is brought in again");

    // A clip still hides what is drawn past it: the child is painted, the viewport cuts it.
    let mut rig = Rig::over(
        AxisDirection::TopToBottom,
        &places(Place::Under(Offset::ZERO, at(past))),
    );
    assert_eq!(rig.regions().len(), 2, "no input region is left of it");
    let tile = rig.id("tile2");
    let placement = rig.owner.presented_placement(tile).expect("it is painted");
    assert_eq!(placement.transform, at(past));
    rig.frame();
    assert!(!rig.hits("tile2", 11.0, 1.0));
}

/// A sliver whose own box lies past the clip is measured before it is painted: one that placed a
/// child under a transform is painted, since a measure bounds nothing under a transform.
///
/// Red-check: let the measure walk through a child under a transform.
/// ```diff
/// src/pipeline/owner/paint/measure.rs
/// -                    if child.is_repaint_boundary() || child.is_placed_under_transform() {
/// +                    if child.is_repaint_boundary() {
/// ```
#[test]
fn a_sliver_past_the_clip_is_painted_when_a_transform_brings_its_child_in() {
    let own = Offset::new(10.0, 0.0);
    let lifted = Matrix4::translation(0.0, -120.0, 0.0);
    let slivers = [Place::At(Offset::ZERO), Place::At(Offset::new(0.0, 150.0))];
    let near = sliver_node(Placer::new(placing([Place::At(Offset::ZERO)], false)));
    let outer = sliver_node(Placer::new(placing(slivers, true)))
        .child(near.child(box_node(Tile::new(0))))
        .child(placer(&[Place::At(own)]).child(box_node(Tile::new(1))));
    let mut rig = Rig::mount(viewport(AxisDirection::TopToBottom, outer));
    assert_eq!(rig.drawn(1), [], "placed plainly it is past the clip");

    let shown = [Rect::from_ltrb(10.0, 30.0, 50.0, 50.0)];
    rig.place(&[Place::Under(own, lifted)]);
    assert_eq!(rig.drawn(1), shown, "the transform brings it in");
    let sliver = rig.id("placer");
    rig.owner.mark_needs_paint(sliver);
    rig.frame();
    assert_eq!(rig.drawn(1), shown, "painted again");
}

/// The places of a run of 80 children, 20 apart, of which the 51st is brought to the start of the
/// run by its transform where `brought_in` says so.
fn long_run(brought_in: bool) -> Vec<Place> {
    (0..80u8)
        .map(|index| {
            let offset = Offset::new(0.0, f64::from(index) * 20.0);
            if brought_in && index == 50 {
                Place::Under(offset, Matrix4::translation(100.0, -offset.dy, 0.0))
            } else {
                Place::At(offset)
            }
        })
        .collect()
}

/// A sliver that places [`long_run`] under `clip`.
fn long_sliver(brought_in: bool, clip: Option<Rect>) -> TreeNode {
    let mut run = Placer::new(placing(long_run(brought_in), false));
    run.clip = clip;
    sliver_node(run)
        .label("placer")
        .children((0..80).map(|index| box_node(Tile::new(index))))
}

/// The tiles of a [`long_sliver`] the scene draws, each with where.
fn drawn_of_long_run(rig: &Rig) -> Vec<(u8, Vec<Rect>)> {
    (0..80)
        .map(|index| (index, rig.drawn(index)))
        .filter(|(_, rects)| !rects.is_empty())
        .collect()
}

/// Of a long run of children past the clip, which a repaint steps over a block at a time, the one
/// a transform brings in is painted, and the scene is a first paint's.
#[test]
fn a_block_of_hidden_children_is_not_stepped_over_when_a_transform_brings_one_in() {
    let mount = |brought_in| {
        let sliver = long_sliver(brought_in, None);
        Rig::mount(viewport(AxisDirection::TopToBottom, sliver))
    };
    let [plain, brought_in] = [false, true].map(|brought_in| drawn_of_long_run(&mount(brought_in)));
    assert_eq!(
        brought_in.len(),
        plain.len() + 1,
        "premise: the transform brings one in"
    );

    let mut rig = mount(false);
    let sliver = rig.id("placer");
    for (brought, expected) in [(true, &brought_in), (false, &plain), (true, &brought_in)] {
        rig.place(&long_run(brought));
        assert_eq!(&drawn_of_long_run(&rig), expected, "brought in: {brought}");
        // Without a layout between them, so that the blocks kept are read.
        for _ in 0..2 {
            rig.owner.mark_needs_paint(sliver);
            rig.frame();
            assert_eq!(
                &drawn_of_long_run(&rig),
                expected,
                "painted again: {brought}"
            );
        }
    }
}

/// A run painted where nothing shows learns the reach of every child, one under a transform
/// included. Painted again under a clip that shows that child, it does not step over it by a reach
/// the transform is not in.
///
/// Red-check: let a block learn the reach of a child under a transform.
/// ```diff
/// src/pipeline/owner/paint.rs
///  && offset_override.is_none()
/// -                    && transform.is_none()
/// ```
#[test]
fn a_block_learned_where_nothing_shows_holds_no_child_under_a_transform() {
    let mount = |clip| {
        Rig::mount(viewport(
            AxisDirection::TopToBottom,
            long_sliver(true, clip),
        ))
    };
    // It hides every place of the run and shows where the transform draws.
    let beside = Some(Rect::from_ltrb(60.0, 0.0, 200.0, 100.0));
    // The viewport shows none of it.
    let outside = Some(Rect::from_ltrb(0.0, 300.0, 200.0, 400.0));
    let expected = drawn_of_long_run(&mount(beside));
    assert_eq!(
        expected,
        [(50, vec![Rect::from_ltrb(100.0, 0.0, 140.0, 20.0)])],
        "premise: only the child the transform moves shows"
    );

    let mut rig = mount(outside);
    assert_eq!(drawn_of_long_run(&rig), [], "premise: nothing shows");
    let sliver = rig.id("placer");
    edit_render_object::<Placer, _>(&mut rig.owner, sliver, |placer| placer.clip = beside);
    rig.owner.mark_needs_paint(sliver);
    rig.frame();
    assert_eq!(drawn_of_long_run(&rig), expected);
}

/// A node under a transformed child measures its paint anchor from where the child is placed, its
/// repaint boundary served by its parent's paint or alone.
///
/// Red-check: leave the place of the transform's layer out of the anchor's frame, or out of the
/// record a boundary served alone derives it from.
/// ```diff
/// src/pipeline/owner/paint.rs
/// -                            anchor: anchor.map(|frame| frame.moved(place)),
/// +                            anchor,
/// ```
/// ```diff
/// src/pipeline/owner/paint.rs
/// -                .or_else(|| frame.map(|anchor| anchor.moved(slot_placement.space)));
/// +                .or(frame);
/// ```
#[test]
fn a_paint_anchor_is_measured_through_the_place_of_a_transformed_child() {
    for apart in [false, true] {
        let mut tile = Tile::new(0);
        let seen: Rc<Cell<Option<PaintAnchor>>> = Rc::default();
        tile.anchor = Some(Rc::clone(&seen));
        let window = viewport(
            AxisDirection::TopToBottom,
            placer(&[Place::Under(PLACE, squeezed())]).child(
                box_node(Mounted::new(RenderRepaintBoundary))
                    .label("boundary")
                    .child(box_node(tile).label("tile0")),
            ),
        );
        let anchored = box_node(Mounted::new(RenderPaintAnchor));
        // With a boundary between, the anchor is outside of the region the slot is in.
        let root = if apart {
            anchored.child(box_node(Mounted::new(RenderRepaintBoundary)).child(window))
        } else {
            anchored.child(window)
        };
        let mut rig = Rig::mount(root);
        let first = seen.take().expect("the tile reads its anchor");
        assert_eq!(first.offset, PLACE, "apart: {apart}");
        let tile = rig.id("tile0");
        rig.owner.mark_needs_paint(tile);
        rig.frame();
        let alone = seen.take().expect("the tile is painted again");
        assert_eq!(alone, first, "apart: {apart}: served alone");
    }
}

/// What a viewport of the window's size, scrolled nowhere, hands its first sliver.
fn over_the_window() -> SliverConstraints {
    SliverConstraints::new(
        AxisDirection::TopToBottom,
        GrowthDirection::Forward,
        ScrollDirection::Idle,
        0.0,
        0.0,
        0.0,
        WINDOW.height,
        WINDOW.width,
        AxisDirection::LeftToRight,
        WINDOW.height,
        WINDOW.height,
        0.0,
    )
}

/// A box that lays one sliver out over the window and reads no ratio, which a viewport does.
#[derive(Debug)]
struct RatioBlind;

impl flui_foundation::inspect::Inspect for RatioBlind {
    fn kind(&self) -> &'static str {
        "RatioBlind"
    }

    fn inspect(&self, _: &mut flui_foundation::inspect::Fields<'_>) {}
}

impl RenderBox for RatioBlind {
    type Arity = Variable;
    type ParentData = BoxParentData;

    fn perform_layout(
        &mut self,
        ctx: &mut BoxLayoutContext<'_, Variable, BoxParentData>,
    ) -> RenderResult<Size> {
        ctx.layout_sliver_child(0, over_the_window())?;
        ctx.position_child(0, Offset::ZERO);
        Ok(ctx.constrain(WINDOW))
    }
}

/// A sliver's layout reads the device pixel ratio, and a change of it lays the sliver out again
/// with nothing else marked.
///
/// Red-check: answer the ratio without recording the node.
/// ```diff
/// src/pipeline/text_context.rs
/// -        readers.note(node);
/// +        let _ = (readers, node);
/// ```
#[test]
fn a_sliver_that_read_the_ratio_is_laid_out_again_when_it_changes() {
    let ratio = |value| DevicePixelRatio::try_new(value).expect("a ratio in range");
    for reads in [true, false] {
        for tiles_in in [0, 1] {
            let read: Rc<Cell<(usize, f64)>> = Rc::default();
            let seen = Rc::clone(&read);
            let place: Placement = Rc::new(move |ctx| {
                let (layouts, _) = seen.get();
                let answered = if reads {
                    ctx.device_pixel_ratio().get()
                } else {
                    0.0
                };
                seen.set((layouts + 1, answered));
                for index in 0..ctx.child_count() {
                    lay_out(ctx, index, false)?;
                }
                Ok(())
            });
            let sliver = sliver_node(Placer::new(place)).label("placer");
            let mut rig = Rig::mount(box_node(RatioBlind).child(sliver.children(tiles(tiles_in))));
            let (first, answered) = read.get();
            assert_eq!(answered, if reads { 1.0 } else { 0.0 });
            rig.owner.set_device_pixel_ratio(ratio(2.5));
            rig.frame();
            let expected = if reads {
                (first + 1, 2.5)
            } else {
                (first, 0.0)
            };
            assert_eq!(read.get(), expected, "reads: {reads}, tiles: {tiles_in}");
        }
    }
}

/// The inspector reports a box where its parent's coordinates have it.
#[test]
fn the_inspected_rect_of_a_transformed_child_is_where_it_is_drawn() {
    let rig = Rig::over(
        AxisDirection::TopToBottom,
        &[Place::Under(PLACE, receding()), Place::At(PLACE)],
    );
    let own = Rect::from_origin_size(Point::ZERO, TILE);
    let snapshot = flui_rendering::testing::inspect::render_snapshot(&rig.owner);
    let tiles: Vec<Rect> = snapshot
        .children
        .iter()
        .flat_map(|sliver| &sliver.children)
        .map(|tile| tile.rect.expect("a box is laid out"))
        .collect();
    assert_eq!(tiles.len(), 2);
    assert_close(tiles[0], bounds(&(at(PLACE) * receding()), own), "under");
    assert_close(tiles[1], bounds(&at(PLACE), own), "plain");
}
