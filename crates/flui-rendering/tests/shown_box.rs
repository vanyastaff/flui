//! A box that is shown whole through a matrix (`Hooks::transform`), one whose child is hit in a part
//! of it (`Hooks::hit_child`), one whose body reads the device pixel ratio
//! (`LayoutContext::device_pixel_ratio`), and one whose view states a track (`Stated`): ADR-0521
//! §3 and §6.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{DevicePixelRatio, Matrix4, Offset, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_interaction::events::PointerKind;
use flui_interaction::pointer::{HitTestBehavior, HitTestResult};
use flui_layer::{
    ColorTrack, CubicBezier, CubicBezierTrack, MotionTrack, TrackTime, TransformTrack,
};
use flui_objects::{RenderColoredBox, RenderFlex, RenderPadding, RenderTransform};
use flui_painting::paint::Paint;
use flui_painting::styling::Color;
use flui_painting::typography::TextSpan;
use flui_rendering::RenderUpdateImpact as Impact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::layout::{
    BoxLayout, Hit, Hooks, Kept, KidsOf, LayoutContext, Mounted, One, Pose, Render, RenderConfig,
    Room, Stated,
};
use flui_rendering::pipeline::HitQuery;
use flui_rendering::protocol::BoxProtocol;
use flui_rendering::storage::IntrinsicDimension;
use flui_rendering::testing::{
    FrameRun, Probe, RenderTester, TreeNode, box_node, update_render_object,
};
use flui_rendering::traits::{PaintTransform, RenderObject, TextBaseline, TransformMotion};
use flui_rendering::{RenderError, RenderResult};

/// 40 by 20 and filled, with its child at (5, 5), shown through `through`. It is hit in its left
/// half alone, and its child in the area it is aligned in, 10 by 10.
#[derive(Debug, RenderConfig)]
#[keeps(Rect)]
struct Shows {
    #[affects(paint)]
    through: Option<Matrix4>,
    #[affects(paint)]
    motion: TransformMotion,
    /// Drawn in place of the matrix.
    #[affects(paint)]
    track: Option<TransformTrack>,
    #[affects(none)]
    laid_out_hits: bool,
}

impl Inspect for Shows {
    fn kind(&self) -> &'static str {
        "Shows"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for Shows {
    type Children = One<BoxProtocol, Kept>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|shown, ctx| {
            let own = Rect::from_ltwh(0.0, 0.0, shown.size.width, shown.size.height);
            ctx.canvas().draw_rect(own, &Paint::fill(Color::RED));
            ctx.paint_child();
        })
        .transform(|shown| {
            let resting = PaintTransform::new(shown.node.through?, shown.node.motion);
            Some(
                Pose::from(resting)
                    .drawn_by(shown.node.track.clone().map(Arc::new))
                    .hits_follow(!shown.node.laid_out_hits),
            )
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .hit_self(|_, at| at.dx < 20.0)
        .hit_child(|shown, at| {
            shown
                .kept()
                .is_some_and(|area| at.dx < area.right() && at.dy < area.bottom())
        });
}

impl BoxLayout for Shows {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        if let Some(child) = child {
            cx.keep(Rect::from_ltwh(5.0, 5.0, 10.0, 10.0));
            child.layout(room.loosen())?.place(Offset::new(5.0, 5.0));
        }
        Ok(Size::new(40.0, 20.0))
    }
}

/// `Shows` at (100, 50) over a child of 20 by 10.
fn shown(through: Option<Matrix4>, motion: TransformMotion) -> FrameRun {
    let shows = box_node(Mounted::new(Shows {
        through,
        motion,
        track: None,
        laid_out_hits: false,
    }))
    .label("box")
    .child(box_node(RenderColoredBox::blue(20.0, 10.0)).label("child"));
    placed(shows)
}

fn placed(shows: TreeNode) -> FrameRun {
    let at = flui_foundation::geometry::EdgeInsets::new(50.0, 50.0, 50.0, 100.0);
    RenderTester::mount(box_node(Mounted::new(RenderPadding::new(at))).child(shows))
        .with_constraints(BoxConstraints::loose(Size::new(400.0, 300.0)))
        .run_frame()
}

fn transforms(run: &FrameRun) -> usize {
    let layers = run.structure();
    layers
        .iter()
        .filter(|layer| layer.contains("Transform"))
        .count()
}

/// Whether the box and its child are hit.
fn hit(run: &FrameRun, x: f64, y: f64) -> (bool, bool) {
    let path = run.hit(x, y);
    (
        path.contains(&run.id("box")),
        path.contains(&run.id("child")),
    )
}

/// Where the corner of the child is, as the coordinates of the window say.
fn corner(run: &FrameRun) -> (f64, f64) {
    run.owner()
        .transform_to(run.id("child"), run.root())
        .expect("the child stands below the root")
        .transform_point(0.0, 0.0)
}

/// One matrix moves the picture, the hits and the coordinates of the whole box, and the hooks of
/// the hit test are asked where the box lies: the area of the child is its 10 by 10, doubled.
#[test]
fn a_matrix_shows_the_whole_box() {
    let run = shown(
        Some(Matrix4::scaling(2.0, 2.0, 1.0)),
        TransformMotion::AtRest,
    );
    assert_eq!(transforms(&run), 1);
    let rects = run.draw_list().rects();
    assert_eq!(
        rects,
        [
            (Rect::from_ltwh(100.0, 50.0, 80.0, 40.0), Color::RED),
            (Rect::from_ltwh(110.0, 60.0, 40.0, 20.0), Color::BLUE),
        ]
    );
    assert_eq!(corner(&run), (110.0, 60.0));
    assert_eq!(hit(&run, 129.0, 79.0), (true, true), "the end of the area");
    assert_eq!(hit(&run, 131.0, 79.0), (true, false), "the child past it");
    assert_eq!(hit(&run, 139.0, 88.0), (true, false), "the left half");
    assert_eq!(hit(&run, 141.0, 88.0), (false, false), "the right half");
    assert_eq!(hit(&run, 99.0, 60.0), (false, false), "before the box");
}

/// A box is shown as `RenderTransform` shows one without the hook: the same boxes on the screen,
/// for a turn, a scale, a move and a matrix that leaves no area.
#[test]
fn a_box_is_shown_as_one_under_a_transform_is() {
    let of = |run: &FrameRun| {
        let boxes: Vec<_> = (run.owner().presented_nodes(TrackTime::REST).into_iter())
            .filter(|node| [run.id("box"), run.id("child")].contains(&node.id))
            .map(|node| (node.rect, node.visible))
            .collect();
        (boxes, run.draw_list().rects(), transforms(run))
    };
    for matrix in [
        Matrix4::rotation_z(0.3),
        Matrix4::scaling(2.0, 0.5, 1.0),
        Matrix4::translation(7.0, 9.0, 0.0),
        Matrix4::scaling(0.0, 1.0, 1.0),
    ] {
        let hooked = shown(Some(matrix), TransformMotion::AtRest);
        let below = box_node(Mounted::new(Shows {
            through: None,
            motion: TransformMotion::AtRest,
            track: None,
            laid_out_hits: false,
        }))
        .label("box")
        .child(box_node(RenderColoredBox::blue(20.0, 10.0)).label("child"));
        let stacked = placed(box_node(Mounted::new(RenderTransform::new(matrix))).child(below));
        assert_eq!(of(&hooked), of(&stacked), "{matrix:?}");
    }
}

/// A plain move is a layer only while it is under way, and moves the hits and the coordinates
/// either way.
#[test]
fn a_move_has_a_layer_while_it_is_under_way() {
    let by = Matrix4::translation(30.0, 0.0, 0.0);
    for (motion, layers) in [(TransformMotion::AtRest, 0), (TransformMotion::Moving, 1)] {
        let run = shown(Some(by), motion);
        assert_eq!(transforms(&run), layers, "{motion:?}");
        assert_eq!(
            run.draw_list().rects()[0].0,
            Rect::from_ltwh(130.0, 50.0, 40.0, 20.0)
        );
        assert_eq!(corner(&run), (135.0, 55.0));
        assert_eq!(hit(&run, 136.0, 56.0), (true, true));
        assert_eq!(hit(&run, 106.0, 56.0), (false, false));
    }
}

/// Of a matrix that leaves no area, to a line or to less than a number holds, nothing is painted and
/// nothing is hit.
#[test]
fn a_collapsed_box_is_neither_painted_nor_hit() {
    for matrix in [
        Matrix4::scaling(0.0, 1.0, 1.0),
        Matrix4::scaling(1e-200, 1e-200, 1.0),
    ] {
        assert!(PaintTransform::at_rest(matrix).is_collapsed());
        let run = shown(Some(matrix), TransformMotion::AtRest);
        assert_eq!(run.draw_list().rects(), [], "{matrix:?}");
        assert_eq!(hit(&run, 100.0, 50.0), (false, false), "{matrix:?}");
    }
}

/// How often a body ran.
#[derive(Clone, Debug, Default, PartialEq)]
struct Runs(Rc<Cell<u32>>);

/// Its child, inset at the left and the top by a device pixel where it is bordered.
#[derive(Debug, RenderConfig)]
struct Hairline {
    #[affects(layout)]
    bordered: bool,
    #[affects(none)]
    runs: Runs,
}

impl Inspect for Hairline {
    fn kind(&self) -> &'static str {
        "Hairline"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for Hairline {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE;
}

impl BoxLayout for Hairline {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        cx: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        self.runs.0.set(self.runs.0.get() + 1);
        let width = if self.bordered {
            1.0 / cx.device_pixel_ratio().get()
        } else {
            0.0
        };
        let Some(child) = child else {
            return Ok(Size::new(width, width));
        };
        let child = child.layout(room.loosen())?;
        let size = child.size();
        child.place(Offset::new(width, width));
        Ok(Size::new(size.width + width, size.height + width))
    }
}

/// Everything a box can be asked, in a room of 100 by 100.
fn answers(run: &mut FrameRun) -> Result<Vec<f64>, RenderError> {
    let (node, room) = (run.root(), BoxConstraints::loose(Size::new(100.0, 100.0)));
    let owner = run.owner_mut();
    let mut told = vec![owner.box_dry_layout(node, room)?.width];
    told.extend(owner.box_dry_baseline(node, room, TextBaseline::Alphabetic)?);
    for dimension in [
        IntrinsicDimension::MinWidth,
        IntrinsicDimension::MaxWidth,
        IntrinsicDimension::MinHeight,
        IntrinsicDimension::MaxHeight,
    ] {
        told.push(owner.box_intrinsic_dimension(node, dimension, 100.0)?);
    }
    Ok(told)
}

/// A body that asks the ratio is run again for another, its layout and each kept answer; one that
/// does not ask keeps them all.
#[test]
fn a_ratio_runs_again_the_bodies_that_read_it() {
    for bordered in [true, false] {
        let runs = Runs::default();
        let hairline = Hairline {
            bordered,
            runs: runs.clone(),
        };
        let words = flui_objects::RenderParagraph::new(TextSpan::new("x"), TextDirection::Ltr);
        let mut run = RenderTester::mount(
            box_node(Mounted::new(hairline)).child(box_node(words).label("child")),
        )
        .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
        .run_frame();
        let laid_out = |run: &FrameRun| run.box_geometry(run.root()).width;
        let (width, told) = (laid_out(&run), answers(&mut run).expect("answers"));
        assert_eq!(told.len(), 6, "with a baseline");
        runs.0.set(0);

        let two = DevicePixelRatio::try_new(2.0).expect("a ratio");
        run.owner_mut().set_device_pixel_ratio(two);
        assert_eq!(run.owner().has_dirty_nodes(), bordered);
        let told_at_two = answers(&mut run).expect("answers");
        let _ = run.pump();

        let less = if bordered { 0.5 } else { 0.0 };
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(laid_out(&run), width - less));
        for (question, (now, before)) in told_at_two.iter().zip(&told).enumerate() {
            assert!(
                near(*now, before - less),
                "question {question} of a box with a border: {bordered}, {before} and then {now}"
            );
        }
        assert_eq!(runs.0.get() > 0, bordered);
    }
}

/// A colour with the track of its way.
#[derive(Debug, RenderConfig)]
struct Ground {
    #[affects(paint)]
    color: Stated<Color, ColorTrack>,
}

impl Inspect for Ground {
    fn kind(&self) -> &'static str {
        "Ground"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for Ground {
    type Children = flui_rendering::layout::Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE;
}

/// A way of 100 ms from `from` to black.
fn way(from: f64) -> ColorTrack {
    let linear = |from: f64, to: f64| -> MotionTrack {
        let start = TrackTime::from_nanos(0);
        let took = Duration::from_millis(100);
        CubicBezierTrack::try_new(CubicBezier::LINEAR, start, took, from, to)
            .expect("a track")
            .into()
    };
    ColorTrack::new([
        linear(from, 0.0),
        linear(0.0, 0.0),
        linear(0.0, 0.0),
        linear(1.0, 1.0),
    ])
}

/// A stated track is drawn until the raster side says it settled, and the same one stated again
/// is not drawn after that, under another colour neither. Another one is.
#[test]
fn a_stated_track_is_drawn_until_it_settles() {
    let of = |color, track| Ground {
        color: Stated::new(color).with_track(track),
    };
    let settle = |node: &mut Mounted<Ground>, at| {
        RenderObject::<BoxProtocol>::track_settled(node, TrackTime::from_nanos(at))
    };
    let drawn = |node: &Mounted<Ground>| node.configuration().color.track().is_some();
    let (mid, end) = (50_000_000, 100_000_000);
    let black = Color::BLACK;

    let mut node = Mounted::new(of(black, None));
    assert_eq!(settle(&mut node, end), Impact::NONE, "no track");
    assert_eq!(node.update(&mut of(black, Some(way(1.0)))), Impact::PAINT);
    assert!(drawn(&node));
    assert_eq!(node.update(&mut of(black, Some(way(1.0)))), Impact::NONE);
    assert_eq!(settle(&mut node, mid), Impact::NONE, "on its way");
    assert!(drawn(&node));

    assert_eq!(settle(&mut node, end), Impact::PAINT);
    assert!(!drawn(&node));
    assert_eq!(settle(&mut node, end), Impact::NONE, "told once");
    assert_eq!(node.update(&mut of(black, Some(way(1.0)))), Impact::NONE);
    assert_eq!(
        node.update(&mut of(Color::RED, Some(way(1.0)))),
        Impact::PAINT
    );
    assert_eq!(*node.configuration().color.value(), Color::RED);
    assert!(!drawn(&node), "drawn to its end already");

    assert_eq!(node.update(&mut of(black, Some(way(0.5)))), Impact::PAINT);
    assert!(drawn(&node));
    assert_eq!(node.update(&mut of(black, None)), Impact::PAINT);
    assert_eq!(node.update(&mut of(black, Some(way(0.5)))), Impact::PAINT);
    assert!(drawn(&node), "taken back and stated anew");
}

/// What a [`Trips`] answers for its matrix.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Answer {
    #[default]
    Panics,
    Whole,
    Collapsed,
}

/// Its child, shown through a matrix whose answer can panic.
#[derive(Debug, RenderConfig)]
struct Trips {
    #[affects(paint)]
    answer: Answer,
}

impl Inspect for Trips {
    fn kind(&self) -> &'static str {
        "Trips"
    }

    fn inspect(&self, _: &mut Fields<'_>) {}
}

impl Render for Trips {
    type Children = One<BoxProtocol>;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .transform(|shown| {
            let matrix = match shown.node.answer {
                Answer::Panics => panic!("Trips: no matrix"),
                Answer::Whole => Matrix4::IDENTITY,
                Answer::Collapsed => Matrix4::scaling(0.0, 0.0, 1.0),
            };
            Some(PaintTransform::at_rest(matrix).into())
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque));
}

impl BoxLayout for Trips {
    fn layout(
        &self,
        room: Room,
        child: KidsOf<'_, Self>,
        _: &mut LayoutContext<'_, Self>,
    ) -> RenderResult<Size> {
        child.map_or(Ok(Size::ZERO), |child| {
            let child = child.layout(room)?;
            let size = child.size();
            child.place(Offset::ZERO);
            Ok(size)
        })
    }
}

/// A matrix whose answer panics is a paint of its node that panics (ADR-0478): the box is filled
/// where it lies, reported once and asked no more, and the box beside it is drawn. Another
/// configuration is asked again, and one that is shown nowhere is no filled box any more.
///
/// Red-check: let the panic out of the walk, or ask a filled box again whether it is painted or
/// through which matrix it is hit.
/// ```diff
/// src/pipeline/owner/paint/node.rs
/// -        match flui_foundation::panic::catch(|| render_node.skip_paint()) {
/// +        match Ok::<bool, flui_foundation::panic::CaughtPanic>(render_node.skip_paint()) {
/// ```
/// ```diff
/// src/pipeline/owner/placement.rs
/// -        !self.paint_poison.contains(id) && node.skip_paint()
/// +        (self.paint_poison.contains(id) || true) && node.skip_paint()
/// ```
/// ```diff
/// src/pipeline/owner/hit_test.rs
/// -        let hit_transform = (!hole)
/// +        let hit_transform = true
/// ```
#[test]
fn a_matrix_that_panics_leaves_a_filled_box() {
    let trips = box_node(Mounted::new(Trips {
        answer: Answer::Panics,
    }))
    .label("trips")
    .child(box_node(RenderColoredBox::blue(20.0, 10.0)).label("child"));
    let mut run = RenderTester::mount(
        box_node(Mounted::new(RenderFlex::row()))
            .child(trips)
            .child(box_node(RenderColoredBox::red(20.0, 40.0)).label("sibling")),
    )
    .with_size(Size::new(100.0, 40.0))
    .with_semantics_enabled()
    .try_run_frame()
    .expect("the panic is contained in its node");
    let trips = run.id("trips");
    let (child, sibling) = (run.id("child"), run.id("sibling"));
    let sizes = |run: &FrameRun| {
        let filled = run.draw_list().rects();
        filled
            .iter()
            .map(|(rect, _)| rect.size())
            .collect::<Vec<_>>()
    };
    let presented = |run: &FrameRun| {
        let nodes = run.owner().presented_nodes(TrackTime::REST);
        [trips, child, sibling].map(|id| nodes.iter().any(|node| node.id == id))
    };
    let (small, beside) = (Size::new(20.0, 10.0), Size::new(20.0, 40.0));
    let become_one = |run: &mut FrameRun, answer| {
        update_render_object::<Mounted<Trips>>(run.owner_mut(), trips, |node| {
            node.update(&mut Trips { answer })
        });
        run.try_pump().expect("the panic is contained in its node");
    };

    assert_eq!(sizes(&run), [small, beside]);
    assert_eq!(
        run.draw_list().rects_of(Color::BLUE),
        [],
        "the fill, not the child"
    );
    let [panic] = run.paint_panics() else {
        panic!("one report, got {:?}", run.paint_panics());
    };
    assert_eq!(panic.render_id, trips);
    assert_eq!(presented(&run), [true, false, true]);
    let at = run.owner().presented_nodes(TrackTime::REST);
    let at = at.iter().find(|node| node.id == trips).expect("presented");
    let path = run.hit(at.rect.left() + 5.0, at.rect.top() + 5.0);
    assert!(
        path.contains(&trips) && !path.contains(&child),
        "the fill is hit"
    );
    run.mark_needs_paint(sibling);
    run.try_pump().expect("the filled box is not asked");
    assert_eq!(sizes(&run), [small, beside]);

    become_one(&mut run, Answer::Whole);
    assert_eq!(run.draw_list().rects_of(Color::BLUE).len(), 1);
    assert_eq!(presented(&run), [true, true, true]);
    become_one(&mut run, Answer::Panics);
    assert_eq!(presented(&run), [true, false, true]);
    become_one(&mut run, Answer::Collapsed);
    assert_eq!(sizes(&run), [beside]);
    assert_eq!(presented(&run), [false, false, true]);
}

/// A box that owes a layout is not asked how it is shown: the answer is one at a laid out size.
///
/// Red-check: ask before the gate.
/// ```diff
/// src/pipeline/owner/placement.rs
/// -        !(node.needs_layout()
/// +        !(self.skips_paint(id, node) || node.needs_layout()
/// ```
#[test]
fn a_box_that_owes_a_layout_is_not_asked_for_its_matrix() {
    let trips = Trips {
        answer: Answer::Whole,
    };
    let child = box_node(RenderColoredBox::blue(20.0, 10.0));
    // Under tight constraints the box alone owes the layout, and nothing above it.
    let mut run = RenderTester::mount(box_node(Mounted::new(trips)).label("trips").child(child))
        .with_size(Size::new(40.0, 20.0))
        .run_frame();
    let trips = run.id("trips");
    update_render_object::<Mounted<Trips>>(run.owner_mut(), trips, |node| {
        node.update(&mut Trips {
            answer: Answer::Panics,
        })
    });
    run.owner_mut().mark_needs_layout(trips);
    let presented = run.owner().presented_nodes(TrackTime::REST);
    assert!(presented.iter().all(|node| node.id != trips));
}

/// A track stands in place of the matrix, not over it: the picture, the hits at a time and the
/// coordinates where it rests are those of the track alone, also of a matrix that shows nothing. A
/// box whose hits do not follow is hit where it lies the whole way.
///
/// Red-check: carry the matrix beside the track.
/// ```diff
/// src/layout/pose.rs
///             effects.get_or_insert_with(|| PaintEffects::NONE).track = Some(Arc::clone(track));
/// +            effects.get_or_insert_with(|| PaintEffects::NONE).transform = Some(self.transform);
/// ```
/// Red-check: hit the box under the matrix.
/// ```diff
/// src/layout/pose.rs
/// -        self.hits_follow.then(|| self.matrix_at(at))
/// +        self.hits_follow.then(|| *self.transform.matrix())
/// ```
/// Red-check: leave a box out of the picture by the matrix its track draws over.
/// ```diff
/// src/layout/pose.rs
/// -        self.track.is_none() && self.transform.is_collapsed()
/// +        self.transform.is_collapsed()
/// ```
#[test]
fn a_track_is_drawn_and_hit_in_place_of_the_matrix() {
    let start = TrackTime::from_nanos(1_000_000_000);
    let across = CubicBezierTrack::try_new(
        CubicBezier::LINEAR,
        start,
        Duration::from_millis(100),
        0.0,
        40.0,
    )
    .expect("a track");
    let track = TransformTrack::translation(across.into(), MotionTrack::from(across));
    let half = start.saturating_add(Duration::from_millis(50));
    for matrix in [
        Matrix4::scaling(2.0, 2.0, 1.0),
        Matrix4::scaling(0.0, 1.0, 1.0),
    ] {
        for laid_out_hits in [false, true] {
            let shows = box_node(Mounted::new(Shows {
                through: Some(matrix),
                motion: TransformMotion::AtRest,
                track: Some(track.clone()),
                laid_out_hits,
            }))
            .label("box")
            .child(box_node(RenderColoredBox::blue(20.0, 10.0)).label("child"));
            let run = placed(shows);
            assert_eq!(transforms(&run), 1, "{matrix:?}");
            let drawn = |at: TrackTime| {
                let tree = run.layer_tree().expect("a scene");
                let layer = tree.iter().find_map(|(_, node)| match node.layer() {
                    flui_layer::Layer::Transform(layer) => Some(layer.sample(at).0),
                    _ => None,
                });
                let matrix = layer.expect("a transform layer");
                (
                    matrix.transform_point(0.0, 0.0),
                    matrix.transform_point(1.0, 1.0),
                )
            };
            let ((x, y), (right, bottom)) = drawn(half);
            let (from, _) = drawn(start);
            assert_eq!((x - from.0, y - from.1), (20.0, 20.0), "{matrix:?}");
            assert_eq!((right - x, bottom - y), (1.0, 1.0), "{matrix:?}: no scale");
            assert_eq!(corner(&run), (145.0, 95.0), "where the track rests");

            let hit_at = |x: f64, y: f64, at| {
                let mut path = HitTestResult::new();
                let asked = HitQuery::at(PointerKind::Touch, at);
                (run.owner()).hit_test(Offset::new(x, y), asked, &mut path);
                (path.path().iter()).any(|entry| entry.target == run.id("box"))
            };
            let seen = [
                hit_at(101.0, 51.0, half),
                hit_at(121.0, 71.0, half),
                hit_at(141.0, 91.0, TrackTime::REST),
            ];
            assert_eq!(
                seen,
                if laid_out_hits {
                    [true, false, false]
                } else {
                    [false, true, true]
                },
                "{matrix:?}"
            );
        }
    }
}
