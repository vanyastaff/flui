//! Render objects written as a configuration (`flui_rendering::layout`, ADR-0521): what the
//! derived update takes over, marks and leaves behind, and what a node whose child is passed
//! `Through` answers in a box tree and in a sliver tree.

use std::any::TypeId;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use flui_foundation::geometry::{Offset, Point, Rect, Size};
use flui_foundation::inspect::{Fields, Inspect};
use flui_foundation::{ChangeNotifier, RenderId, Single, Subscription, TextDirection};
use flui_interaction::events::{CursorIcon, PointerKind};
use flui_interaction::pointer::{CursorRequest, HitMetadata, HitTestBehavior};
use flui_layer::{CubicBezier, CubicBezierTrack, Layer, TrackTime};
use flui_objects::{
    RenderColoredBox, RenderInputRegion, RenderParagraph, RenderSliverToBoxAdapter, RenderStack,
    RenderViewport,
};
use flui_painting::paint::{BlendMode, Clip, ColorFilter, Paint};
use flui_painting::styling::Color;
use flui_painting::typography::TextSpan;
use flui_rendering::RenderResult;
use flui_rendering::RenderUpdateImpact as Impact;
use flui_rendering::constraints::{AxisDirection, BoxConstraints, SliverGeometry};
use flui_rendering::context::PaintContext;
use flui_rendering::input_regions::{InputRegion, InputRegionKind};
use flui_rendering::layout::{
    Boundary, BoxLayout, Hit, Hooks, LaidOutNode, LayoutContext, Line, Mounted, Render,
    RenderConfig, Room, Source, SubtreeAnchor, Targets, Through, Watched,
};
use flui_rendering::parent_data::{BoxParentData, SliverPhysicalParentData};
use flui_rendering::pipeline::{LocalRenderInvalidationHandle, PipelineOwner};
use flui_rendering::protocol::{BoxProtocol, Protocol, SliverProtocol};
use flui_rendering::testing::{
    BoxQueryRun, FrameRun, Probe, RenderTester, TreeNode, box_node, sliver_node,
};
use flui_rendering::traits::{
    LineOwner, PaintClip, PaintEffects, PaintFilter, PaintOpacity, RenderObject, TextBaseline,
};
use flui_semantics::{
    SemanticsConfiguration, SemanticsRegion, SemanticsRegionKey, SemanticsRegions,
};

/// A value equal to every other of its number, whatever its `copy`: which of two equal values a
/// configuration holds can be seen.
#[derive(Debug, Clone, Copy)]
struct Numbered {
    number: u32,
    copy: &'static str,
}

impl PartialEq for Numbered {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

const fn shown(number: u32) -> Numbered {
    Numbered {
        number,
        copy: "shown",
    }
}

const fn next(number: u32) -> Numbered {
    Numbered {
        number,
        copy: "next",
    }
}

/// One field of each kind `#[affects(..)]` knows.
#[derive(Debug, RenderConfig)]
struct EachKind {
    #[affects(none)]
    none: Numbered,
    #[affects(layout)]
    layout: Numbered,
    #[affects(paint)]
    paint: Numbered,
    #[affects(layer)]
    layer: Numbered,
    #[affects(semantics)]
    semantics: Numbered,
    #[affects(by = growth)]
    by: Numbered,
}

/// Growing asks for a layout; shrinking asks for nothing.
fn growth(shown: &Numbered, next: &Numbered) -> Impact {
    if next.number > shown.number {
        Impact::LAYOUT
    } else {
        Impact::NONE
    }
}

impl Inspect for EachKind {
    fn kind(&self) -> &'static str {
        "EachKind"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for EachKind {
    type Children = Through;
}

impl EachKind {
    /// Every field at 1, from `side`.
    fn ones(side: fn(u32) -> Numbered) -> Self {
        Self {
            none: side(1),
            layout: side(1),
            paint: side(1),
            layer: side(1),
            semantics: side(1),
            by: side(1),
        }
    }

    fn fields(&self) -> [Numbered; 6] {
        [
            self.none,
            self.layout,
            self.paint,
            self.layer,
            self.semantics,
            self.by,
        ]
    }
}

/// An edit of the next configuration.
type Change = fn(&mut EachKind);

/// A changed field marks what it states and nothing else, and several mark the union.
#[test]
fn a_changed_field_marks_what_it_affects() {
    let cases: [(&str, Change, Impact); 9] = [
        ("nothing", |_| {}, Impact::NONE),
        ("none", |c| c.none = next(2), Impact::NONE),
        ("layout", |c| c.layout = next(2), Impact::LAYOUT),
        ("paint", |c| c.paint = next(2), Impact::PAINT),
        (
            "layer",
            |c| c.layer = next(2),
            Impact::COMPOSITED_LAYER_UPDATE,
        ),
        ("semantics", |c| c.semantics = next(2), Impact::SEMANTICS),
        ("by, growing", |c| c.by = next(2), Impact::LAYOUT),
        ("by, shrinking", |c| c.by = next(0), Impact::NONE),
        (
            "layer and semantics",
            |c| {
                c.layer = next(2);
                c.semantics = next(2);
            },
            Impact::COMPOSITED_LAYER_UPDATE.union(Impact::SEMANTICS),
        ),
    ];
    for (name, change, expected) in cases {
        let mut mounted = Mounted::new(EachKind::ones(shown));
        let mut configuration = EachKind::ones(next);
        change(&mut configuration);
        let numbers = configuration.fields().map(|field| field.number);
        assert_eq!(mounted.update(&mut configuration), expected, "{name}");
        assert_eq!(
            mounted.configuration().fields().map(|field| field.number),
            numbers,
            "{name}: the next configuration is shown"
        );
    }
}

/// A changed field changes places with the shown one, so the replaced value is the caller's to
/// drop; an equal one stays where it is. A `by` field is taken over whatever its function says.
#[test]
fn a_replaced_value_is_left_in_the_next_configuration() {
    let mut mounted = Mounted::new(EachKind::ones(shown));
    let mut configuration = EachKind {
        paint: next(2),
        ..EachKind::ones(next)
    };
    let _ = mounted.update(&mut configuration);
    // none, layout, paint, layer, semantics, by
    assert_eq!(
        mounted.configuration().fields().map(|field| field.copy),
        ["shown", "shown", "next", "shown", "shown", "next"]
    );
    assert_eq!(
        configuration.fields().map(|field| field.copy),
        ["next", "next", "shown", "next", "next", "shown"]
    );
    assert_eq!(configuration.paint.number, 1);
}

/// Paints its child at a hundredth of its width in strength, and says which slots it leaves out.
#[derive(Debug, RenderConfig, Inspect)]
struct Veil {
    #[affects(paint)]
    down: bool,
}

impl Render for Veil {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .effects(|laid_out_node| {
            PaintEffects::NONE.with_opacity(PaintOpacity::new(laid_out_node.size.width / 100.0))
        })
        .skip_paint(|veil| veil.down)
        .visits(|laid_out_node, slot| !laid_out_node.node.down && slot == 0);
}

/// Passes its child through and adds nothing.
#[derive(Debug, RenderConfig, Inspect)]
struct Plain {}

impl Render for Plain {
    type Children = Through;
}

/// Each hook reaches the pipeline's question in both trees with the configuration, the size and
/// the slot asked about; a type without hooks answers each question's default.
#[test]
fn a_hook_answers_in_both_trees() {
    fn answers<P: Protocol>(node: &dyn RenderObject<P>) -> (Option<f64>, bool, [bool; 2]) {
        let size = Size::new(30.0, 20.0);
        (
            (node.paint_effects(size))
                .and_then(|effects| effects.opacity)
                .map(PaintOpacity::alpha),
            node.skip_paint(size),
            [0, 1].map(|slot| node.visits_child_for_semantics(slot, size)),
        )
    }
    for (down, expected) in [
        (false, (Some(0.3), false, [true, false])),
        (true, (Some(0.3), true, [false, false])),
    ] {
        let veil = Mounted::new(Veil { down });
        assert_eq!(answers::<BoxProtocol>(&veil), expected, "box, down={down}");
        assert_eq!(
            answers::<SliverProtocol>(&veil),
            expected,
            "sliver, down={down}"
        );
    }
    let plain = Mounted::new(Plain {});
    let defaults = (None, false, [true, true]);
    assert_eq!(answers::<BoxProtocol>(&plain), defaults);
    assert_eq!(answers::<SliverProtocol>(&plain), defaults);
}

/// The parent data a child gets, and that a box finds no hit outside its size, are those of a
/// one-child wrapper of either protocol.
#[test]
fn a_through_node_states_the_contract_of_a_wrapper() {
    let plain = Mounted::new(Plain {});
    assert_eq!(
        RenderObject::<BoxProtocol>::child_parent_data_type_id(&plain),
        TypeId::of::<BoxParentData>()
    );
    assert_eq!(
        RenderObject::<SliverProtocol>::child_parent_data_type_id(&plain),
        TypeId::of::<SliverPhysicalParentData>()
    );
    assert!(RenderObject::<BoxProtocol>::hit_test_stays_in_size(&plain));
    assert_eq!(
        RenderObject::<BoxProtocol>::line_owner(&plain, TextBaseline::Alphabetic),
        LineOwner::FirstChild
    );
    assert!(!RenderObject::<SliverProtocol>::hit_test_stays_in_size(
        &plain
    ));
}

/// In a box tree the node takes its child's size, answers every question with its child's
/// answer, and is hit where the child is and nowhere else.
#[test]
fn a_through_box_answers_as_its_child() {
    let mut run = RenderTester::mount(
        box_node(Mounted::new(Plain {}))
            .label("plain")
            .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child")),
    )
    .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
    .run_layout();
    let (plain, child) = (run.id("plain"), run.id("child"));
    assert_eq!(run.box_geometry(plain), Size::new(40.0, 30.0));

    let narrow = BoxConstraints::loose(Size::new(20.0, 90.0));
    let answers = |run: &mut flui_rendering::testing::LayoutRun, id| {
        (
            [
                run.min_intrinsic_width(id, 90.0),
                run.max_intrinsic_width(id, 90.0),
                run.min_intrinsic_height(id, 90.0),
                run.max_intrinsic_height(id, 90.0),
            ],
            run.dry_layout(id, narrow),
            run.dry_baseline(id, narrow, TextBaseline::Alphabetic),
        )
    };
    let of_child = answers(&mut run, child);
    assert_eq!(of_child.1, Size::new(20.0, 30.0), "the child is asked");
    assert_eq!(answers(&mut run, plain), of_child);

    assert_eq!(run.hit(39.0, 29.0), [child, plain]);
    assert_eq!(run.hit(41.0, 29.0), []);
}

/// A baseline asked before a layout is the child's own: a wrapped line of text aligns as it
/// would alone.
#[test]
fn a_through_box_has_the_baseline_of_its_child() {
    let text = RenderParagraph::new(TextSpan::new("line"), TextDirection::Ltr);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(Plain {}))
            .label("plain")
            .child(box_node(text).label("child")),
    )
    .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
    .run_layout();
    let (plain, child) = (run.id("plain"), run.id("child"));
    let loose = BoxConstraints::loose(Size::new(100.0, 100.0));
    let of_child = run.dry_baseline(child, loose, TextBaseline::Alphabetic);
    assert!(of_child.is_some(), "a text has a baseline");
    assert_eq!(
        run.dry_baseline(plain, loose, TextBaseline::Alphabetic),
        of_child
    );
}

/// Without a child a box takes the least size of its constraints and is not hit, and a sliver
/// takes no extent.
#[test]
fn a_childless_through_node_takes_the_least() {
    let run = RenderTester::mount(box_node(Mounted::new(Plain {})).label("plain"))
        .with_constraints(BoxConstraints::new(10.0, 50.0, 5.0, 50.0))
        .run_layout();
    assert_eq!(run.box_geometry(run.id("plain")), Size::new(10.0, 5.0));
    assert_eq!(run.hit(2.0, 2.0), []);

    let run = in_viewport(sliver_node(Mounted::new(Plain {})).label("plain"));
    assert_eq!(run.sliver_geometry(run.id("plain")), SliverGeometry::ZERO);
}

/// An area by itself.
#[derive(Debug, RenderConfig, Inspect)]
struct Surface {}

impl Render for Surface {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.fills_without_child();
}

/// With the flag a childless box takes all the room it is given, in a layout and in a dry one,
/// and a box with a child takes the child's size.
#[test]
fn a_node_that_fills_takes_all_the_room_until_it_has_a_child() {
    let constraints = BoxConstraints::new(10.0, 50.0, 5.0, 30.0);
    let alone = || box_node(Mounted::new(Surface {})).label("surface");
    let filled = alone().child(box_node(RenderColoredBox::red(20.0, 20.0)));
    for (tree, size) in [
        (alone(), Size::new(50.0, 30.0)),
        (filled, Size::new(20.0, 20.0)),
    ] {
        let mut run = RenderTester::mount(tree)
            .with_constraints(constraints)
            .run_layout();
        let surface = run.id("surface");
        assert_eq!(run.box_geometry(surface), size);
        assert_eq!(run.dry_layout(surface, constraints), size);
    }
}

/// An area by itself that takes every hit in it and around it, unless it is `away`.
#[derive(Debug, RenderConfig, Inspect)]
struct Stall {
    #[affects(paint)]
    away: bool,
}

impl Render for Stall {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .offstage(|stall| stall.away)
        .adds_regions(|laid_out_node, regions| {
            let own = Rect::from_origin_size(Point::ZERO, laid_out_node.size);
            regions.add(InputRegionKind::SystemGestureExclusion, own);
        })
        .claims_presses(|_| true)
        .effects(|_| PaintEffects::NONE.with_opacity(PaintOpacity::new(0.5)))
        .fills_without_child()
        .hit(|_| Hit::ABSORB)
        .hit_area(|laid_out_node, _| {
            Some(Rect::from_origin_size(Point::ZERO, laid_out_node.size).inflate(9.0, 9.0))
        });
}

/// Offstage, a box lays its child out as it would be shown, and takes the least room itself: in a
/// layout, in a dry one and in its intrinsic sizes, with a child and without. It has no line of
/// text, and no hook of a hit test brings it back.
#[test]
fn an_offstage_box_is_out_of_the_picture_with_its_child_laid_out() {
    let constraints = BoxConstraints::new(10.0, 200.0, 5.0, 100.0);
    let least = Size::new(10.0, 5.0);
    let stall = |away| box_node(Mounted::new(Stall { away })).label("stall");
    let line = || {
        let text = RenderParagraph::new(TextSpan::new("line"), TextDirection::Ltr);
        box_node(text).label("line")
    };
    let mut shown = RenderTester::mount(stall(false).child(line()))
        .with_constraints(constraints)
        .run_layout();
    let of_line = shown.box_geometry(shown.id("line"));
    let id = shown.id("stall");
    assert_eq!(shown.box_geometry(id), of_line);
    assert!(shown.max_intrinsic_width(id, 90.0) > 0.0);
    assert!(
        shown
            .dry_baseline(id, constraints, TextBaseline::Alphabetic)
            .is_some()
    );
    assert_eq!(shown.hit(2.0, 2.0), [id]);

    for (tree, child) in [
        (stall(true).child(line()), Some(of_line)),
        (stall(true), None),
    ] {
        let mut run = RenderTester::mount(tree)
            .with_constraints(constraints)
            .run_layout();
        let id = run.id("stall");
        assert_eq!(run.box_geometry(id), least);
        if let Some(size) = child {
            assert_eq!(run.box_geometry(run.id("line")), size);
        }
        assert_eq!(run.dry_layout(id, constraints), least);
        assert_eq!(
            [
                run.min_intrinsic_width(id, 90.0),
                run.max_intrinsic_width(id, 90.0),
                run.min_intrinsic_height(id, 90.0),
                run.max_intrinsic_height(id, 90.0),
            ],
            [0.0; 4]
        );
        assert_eq!(
            run.dry_baseline(id, constraints, TextBaseline::Alphabetic),
            None
        );
        assert_eq!(run.hit(2.0, 2.0), []);
    }

    let answers = |away| {
        let node = Mounted::new(Stall { away });
        let node: &dyn RenderObject<BoxProtocol> = &node;
        (
            node.hit_slop_area(least, PointerKind::Touch).is_some(),
            node.blocks_hit_slop(),
            node.line_owner(TextBaseline::Alphabetic),
            (node.paint_effects(least))
                .and_then(|effects| effects.opacity)
                .map(PaintOpacity::alpha),
            node.excludes_semantics_subtree(),
        )
    };
    assert_eq!(
        answers(false),
        (true, true, LineOwner::FirstChild, Some(0.5), false)
    );
    assert_eq!(answers(true), (false, false, LineOwner::Itself, None, true));
}

/// Drawn over its child along the left edge and under it along the top one, in parts that show a
/// cursor of their own and are told to assistive technology.
#[derive(Debug, RenderConfig, Inspect)]
struct Framed {
    #[affects(layout)]
    away: bool,
}

impl Render for Framed {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .offstage(|framed| framed.away)
        .hit_over_child(|_, at| {
            (at.dx < 10.0).then_some(CursorRequest::Show(CursorIcon::EwResize.into()))
        })
        .hit_under_child(|_, at| {
            (at.dy < 10.0).then_some(CursorRequest::Show(CursorIcon::NsResize.into()))
        })
        .semantics_regions(|laid_out_node| {
            let own = Rect::from_origin_size(Point::ZERO, laid_out_node.size);
            SemanticsRegions {
                after_children: vec![SemanticsRegion::new(
                    SemanticsRegionKey(1),
                    own,
                    SemanticsConfiguration::new(),
                )],
                ..SemanticsRegions::default()
            }
        });
}

/// A part over the child is hit before the child is asked, one under it where the child is not, each
/// with its own cursor; a hit of the child has none. Offstage none of them is hit or told of.
#[test]
fn a_part_of_a_node_is_hit_over_its_child_or_under_it() {
    let size = Size::new(40.0, 40.0);
    let hit = |away, at, child_is_hit| {
        let node = Mounted::new(Framed { away });
        let node: &dyn RenderObject<BoxProtocol> = &node;
        let asked = Cell::new(false);
        let outcome = node.hit_test_raw(at, 1, size, &mut |_, _, _| {
            asked.set(true);
            child_is_hit
        });
        assert_eq!(outcome.add_self, outcome.blocks_below);
        (outcome.add_self, outcome.cursor, asked.get())
    };
    let show = |icon: CursorIcon| Some(CursorRequest::Show(icon.into()));
    let (corner, top, middle) = (
        Offset::new(5.0, 5.0),
        Offset::new(20.0, 5.0),
        Offset::new(20.0, 20.0),
    );
    let over = (true, show(CursorIcon::EwResize), false);
    for child_is_hit in [false, true] {
        assert_eq!(hit(false, corner, child_is_hit), over);
        assert_eq!(hit(true, corner, child_is_hit), (false, None, false));
        assert_eq!(hit(true, top, child_is_hit), (false, None, false));
        let outside = Offset::new(5.0, 41.0);
        assert_eq!(hit(false, outside, child_is_hit), (false, None, false));
    }
    let under = (true, show(CursorIcon::NsResize), true);
    assert_eq!(hit(false, top, false), under);
    assert_eq!(hit(false, top, true), (true, None, true));
    assert_eq!(hit(false, middle, false), (false, None, true));

    let told = |away| {
        let node = Mounted::new(Framed { away });
        RenderObject::<BoxProtocol>::semantics_regions(&node, size)
            .iter()
            .map(|region| region.rect)
            .collect::<Vec<_>>()
    };
    assert_eq!(told(false), [Rect::from_origin_size(Point::ZERO, size)]);
    assert_eq!(told(true), []);
}

/// A box without children, 30 by 20 where it may be, with the hit hook `HIT` names.
#[derive(RenderConfig, Inspect)]
struct Lone<const HIT: u8> {}

impl<const HIT: u8> Render for Lone<HIT> {
    type Children = ();
    const HOOKS: Hooks<Self> = {
        let hooks = Hooks::<Self>::NONE;
        let left = |_: &LaidOutNode<'_, Self>, at: Offset| {
            (at.dx < 10.0).then_some(CursorRequest::Show(CursorIcon::EwResize.into()))
        };
        match HIT {
            0 => hooks,
            1 => hooks.hit(|_| Hit::NOTHING),
            2 => hooks.hit_over_child(left),
            _ => hooks.hit_under_child(left),
        }
    };
}

impl<const HIT: u8> BoxLayout for Lone<HIT> {
    fn layout(&self, room: Room, (): (), _: &mut LayoutContext<'_, Self>) -> RenderResult<Size> {
        Ok(room.clamp(Size::new(30.0, 20.0)))
    }
}

/// A box without children is hit in its whole size, unless a hook says where it is.
#[test]
fn a_box_without_children_is_hit_itself() {
    fn hits<const HIT: u8>() -> [bool; 3] {
        let below = box_node(RenderColoredBox::red(40.0, 40.0)).label("below");
        let lone = box_node(Mounted::new(Lone::<HIT> {})).label("lone");
        let run = RenderTester::mount(
            box_node(Mounted::new(RenderStack::new()))
                .child(below)
                .child(lone),
        )
        .with_constraints(BoxConstraints::new(0.0, 60.0, 0.0, 60.0))
        .run_frame();
        assert_eq!(run.box_geometry(run.id("lone")), Size::new(30.0, 20.0));
        // Its left part, its right part, and past its lower edge.
        [(5.0, 5.0), (20.0, 5.0), (5.0, 30.0)].map(|(x, y)| {
            let hit = run.hit_first(x, y);
            assert!(hit == Some(run.id("lone")) || hit == Some(run.id("below")));
            hit == Some(run.id("lone"))
        })
    }
    assert_eq!(hits::<0>(), [true, true, false]);
    assert_eq!(hits::<1>(), [false, false, false]);
    assert_eq!(hits::<2>(), [true, false, false]);
    assert_eq!(hits::<3>(), [true, false, false]);
}

/// Its one body answers a question about its size, and it has no line.
#[test]
fn a_box_without_children_answers_by_its_layout() {
    let mut run = RenderTester::mount(box_node(Mounted::new(Lone::<0> {})))
        .with_constraints(BoxConstraints::new(0.0, 25.0, 0.0, 60.0))
        .run_layout();
    let root = run.root();
    let room = BoxConstraints::new(0.0, 12.0, 0.0, 60.0);
    assert_eq!(run.box_geometry(root), Size::new(25.0, 20.0));
    assert_eq!(run.dry_layout(root, room), Size::new(12.0, 20.0));
    assert_eq!(run.min_intrinsic_width(root, 60.0), 30.0);
    assert_eq!(run.dry_baseline(root, room, TextBaseline::Alphabetic), None);
}

/// Offstage, a box adds no input region of its own and takes no press out of the area it stands
/// in, also where its constraints leave it its whole size.
#[test]
fn an_offstage_box_says_nothing_of_the_window() {
    let kinds = |away| {
        let bar = RenderInputRegion::new(InputRegionKind::WindowMove);
        let run = RenderTester::mount(
            box_node(Mounted::new(bar)).child(box_node(Mounted::new(Stall { away }))),
        )
        .with_size(Size::new(40.0, 20.0))
        .run_frame();
        let regions = run.owner().input_regions();
        regions.iter().map(InputRegion::kind).collect::<Vec<_>>()
    };
    assert_eq!(
        kinds(false),
        [
            InputRegionKind::WindowMove,
            InputRegionKind::SystemGestureExclusion,
            InputRegionKind::WindowContent,
        ]
    );
    assert_eq!(kinds(true), [InputRegionKind::WindowMove]);
}

/// In a sliver tree the node reports its child's geometry and is hit where the child is.
#[test]
fn a_through_sliver_answers_as_its_child() {
    let run = in_viewport(
        sliver_node(Mounted::new(Plain {})).label("plain").child(
            sliver_node(RenderSliverToBoxAdapter::new())
                .label("child")
                .child(box_node(RenderColoredBox::red(100.0, 40.0)).label("content")),
        ),
    );
    let geometry = run.sliver_geometry(run.id("plain"));
    assert_eq!(geometry.scroll_extent, 40.0);
    assert_eq!(geometry, run.sliver_geometry(run.id("child")));
    assert_eq!(run.hit_first(10.0, 10.0), Some(run.id("content")));
    assert_ne!(run.hit_first(10.0, 60.0), Some(run.id("content")));
}

fn in_viewport(sliver: TreeNode) -> flui_rendering::testing::LayoutRun {
    RenderTester::mount(box_node(RenderViewport::new(AxisDirection::TopToBottom)).child(sliver))
        .with_size(Size::new(100.0, 100.0))
        .run_layout()
}

/// The tree names a mounted configuration by the configuration: its kind, and its fields.
#[test]
fn a_mounted_configuration_is_inspected_as_itself() {
    let run = RenderTester::mount(box_node(Mounted::new(Veil { down: true })))
        .with_constraints(BoxConstraints::tight(Size::new(10.0, 10.0)))
        .run_layout();
    flui_rendering::testing::assert_properties(&run.render_snapshot(), &["down"]);
    assert_eq!(run.render_snapshot().kind, "Veil");
}

/// Every hook both trees ask that [`Veil`] does not have, each behind a flag where the hook
/// depends on the configuration.
#[derive(Debug, RenderConfig, Inspect)]
struct Ward {
    #[affects(paint)]
    up: bool,
}

impl Render for Ward {
    type Children = Through;

    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .boundary(Boundary::Repaint)
        .hit(|ward| {
            if ward.up {
                Hit::ABSORB
            } else {
                Hit::CHILD.joining()
            }
        })
        .targets(|ward| Targets::NONE.with_metadata(ward.up.then(|| HitMetadata::new("ward"))))
        .adds_regions(|laid_out_node, regions| {
            if laid_out_node.node.up {
                regions.add(
                    InputRegionKind::WindowMove,
                    Rect::from_origin_size(Point::ZERO, laid_out_node.size),
                );
            }
        })
        .semantics(|ward, semantics| {
            if ward.up {
                semantics.set_label("ward");
            }
        })
        .excludes_semantics(|ward| ward.up);
}

/// A measuring point for the paint below it.
#[derive(Debug, RenderConfig, Inspect)]
struct Post {}

impl Render for Post {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.boundary(Boundary::PaintAnchor);
}

/// What a node says to the walks over the tree, beside what [`Veil`]'s hooks answer.
#[derive(Debug, Default, PartialEq)]
struct Said {
    boundary: bool,
    anchor: bool,
    joins: bool,
    blocks_slop: bool,
    metadata: Option<&'static str>,
    reports_regions: bool,
    label: Option<String>,
    excludes: bool,
}

fn said<P: Protocol>(node: &dyn RenderObject<P>) -> Said {
    let mut semantics = SemanticsConfiguration::new();
    node.describe_semantics_configuration(&mut semantics);
    Said {
        boundary: node.is_repaint_boundary(),
        anchor: node.is_paint_anchor(),
        joins: node.joins_hits_below(),
        blocks_slop: node.blocks_hit_slop(),
        metadata: node
            .targets()
            .metadata
            .and_then(|mark| mark.downcast_ref::<&'static str>().copied()),
        reports_regions: node.reports_input_regions(),
        label: semantics.label().map(str::to_owned),
        excludes: node.excludes_semantics_subtree(),
    }
}

/// The hooks of the walks over the tree answer the same in both trees: a boundary and a source of
/// input regions by the type, the rest by the configuration. A type without hooks says nothing.
#[test]
fn the_walks_over_the_tree_hear_the_same_in_both_trees() {
    let up = Said {
        boundary: true,
        blocks_slop: true,
        metadata: Some("ward"),
        reports_regions: true,
        label: Some("ward".to_owned()),
        excludes: true,
        ..Said::default()
    };
    let down = Said {
        boundary: true,
        joins: true,
        reports_regions: true,
        ..Said::default()
    };
    for (is_up, expected) in [(true, up), (false, down)] {
        let ward = Mounted::new(Ward { up: is_up });
        assert_eq!(said::<BoxProtocol>(&ward), expected, "box, up={is_up}");
        assert_eq!(
            said::<SliverProtocol>(&ward),
            expected,
            "sliver, up={is_up}"
        );
    }

    let post = Mounted::new(Post {});
    let anchor = Said {
        boundary: true,
        anchor: true,
        ..Said::default()
    };
    assert_eq!(said::<BoxProtocol>(&post), anchor);
    assert_eq!(said::<SliverProtocol>(&post), anchor);

    let plain = Mounted::new(Plain {});
    assert_eq!(said::<BoxProtocol>(&plain), Said::default());
    assert_eq!(said::<SliverProtocol>(&plain), Said::default());
}

/// Meets a position as its field says.
#[derive(Debug, RenderConfig)]
struct Meets {
    #[affects(none)]
    hit: Hit,
}

impl Inspect for Meets {
    fn kind(&self) -> &'static str {
        "Meets"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Meets {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.hit(|meets| meets.hit);
}

fn meets(hit: Hit) -> Mounted<Meets> {
    Mounted::new(Meets { hit })
}

/// A box and a sliver meet a position alike: each [`Hit`] over a child that is hit, and over one
/// that lets the position through.
#[test]
fn a_position_meets_what_the_hook_says() {
    let behind = Hit::behind_child;
    // (the node's hit, the labels of the path over a child that is hit, over one that is not)
    let table: [(&str, Hit, &[&str], &[&str]); 7] = [
        ("child", Hit::CHILD, &["leaf", "node"], &[]),
        ("nothing", Hit::NOTHING, &[], &[]),
        ("absorb", Hit::ABSORB, &["node"], &["node"]),
        (
            "opaque",
            behind(HitTestBehavior::Opaque),
            &["leaf", "node"],
            &["node"],
        ),
        (
            "translucent",
            behind(HitTestBehavior::Translucent),
            &["leaf", "node"],
            &["node"],
        ),
        ("joining", Hit::CHILD.joining(), &["leaf", "node"], &[]),
        ("nothing, joining", Hit::NOTHING.joining(), &[], &[]),
    ];
    for (name, hit, over_child, over_gap) in table {
        for (child, expected) in [(Hit::ABSORB, over_child), (Hit::NOTHING, over_gap)] {
            let leaf = || box_node(RenderColoredBox::red(100.0, 40.0));
            let in_box = RenderTester::mount(
                box_node(meets(hit))
                    .label("node")
                    .child(box_node(meets(child)).label("leaf").child(leaf())),
            )
            .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
            .run_layout();
            let in_sliver = in_viewport(
                sliver_node(meets(hit)).label("node").child(
                    sliver_node(meets(child))
                        .label("leaf")
                        .child(sliver_node(RenderSliverToBoxAdapter::new()).child(leaf())),
                ),
            );
            for (tree, run) in [("box", &in_box), ("sliver", &in_sliver)] {
                let labelled = ["leaf", "node"].map(|label| (run.id(label), label));
                let path: Vec<&str> = run
                    .hit(10.0, 10.0)
                    .iter()
                    .filter_map(|id| {
                        labelled
                            .iter()
                            .find_map(|&(labelled, label)| (labelled == *id).then_some(label))
                    })
                    .collect();
                assert_eq!(path, expected, "{tree}: {name} over {child:?}");
            }
        }
    }
}

/// A node that lets the position through is on the path wherever it or its child is hit, and what
/// lies below it is asked too. It keeps no position from the expanded area of a neighbour.
#[test]
fn a_node_that_lets_through_hides_nothing_below() {
    let opaque = Hit::behind_child(HitTestBehavior::Opaque);
    for (child, over) in [(Hit::ABSORB, "its child"), (Hit::NOTHING, "itself")] {
        for (hit, hides) in [(opaque, true), (opaque.letting_through(), false)] {
            let fill = || box_node(RenderColoredBox::red(40.0, 40.0));
            let run = RenderTester::mount(
                box_node(Mounted::new(RenderStack::new()))
                    .child(fill().label("below"))
                    .child(
                        box_node(meets(hit))
                            .label("node")
                            .child(box_node(meets(child)).child(fill())),
                    ),
            )
            .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
            .run_layout();
            let path = run.hit(10.0, 10.0);
            assert!(path.contains(&run.id("node")), "over {over}, hides={hides}");
            assert_eq!(!path.contains(&run.id("below")), hides, "over {over}");
        }
    }
    let blocks_slop = |hit| RenderObject::<BoxProtocol>::blocks_hit_slop(&meets(hit));
    assert!(blocks_slop(Hit::ABSORB));
    assert!(!blocks_slop(Hit::ABSORB.letting_through()));
}

/// A node that joins is on the path of a translucent hit below it, which claims no position for
/// its ancestors; one that does not join is left off. In both trees.
#[test]
fn a_joining_node_is_on_the_path_of_a_translucent_hit_below() {
    for (hit, joins) in [(Hit::CHILD, false), (Hit::CHILD.joining(), true)] {
        let translucent = || meets(Hit::behind_child(HitTestBehavior::Translucent));
        let gap =
            || box_node(meets(Hit::NOTHING)).child(box_node(RenderColoredBox::red(100.0, 40.0)));
        let in_box = RenderTester::mount(
            box_node(meets(hit))
                .label("node")
                .child(box_node(translucent()).label("glass").child(gap())),
        )
        .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
        .run_layout();
        let in_sliver = in_viewport(
            sliver_node(meets(hit)).label("node").child(
                sliver_node(translucent())
                    .label("glass")
                    .child(sliver_node(RenderSliverToBoxAdapter::new()).child(gap())),
            ),
        );
        for (tree, run) in [("box", &in_box), ("sliver", &in_sliver)] {
            let path = run.hit(10.0, 10.0);
            assert!(path.contains(&run.id("glass")), "{tree}, joins={joins}");
            assert_eq!(path.contains(&run.id("node")), joins, "{tree}");
        }
    }
}

/// Is hit in its left half alone.
#[derive(Debug, RenderConfig, Inspect)]
struct LeftHalf {}

impl Render for LeftHalf {
    type Children = Through;
    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE.hit_shape(|laid_out_node, at| at.dx < laid_out_node.size.width / 2.0);
}

/// Is reached from a margin around it, by touch.
#[derive(Debug, RenderConfig, Inspect)]
struct Margin {}

impl Render for Margin {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.hit_area(|laid_out_node, kind| {
        (kind == PointerKind::Touch)
            .then(|| Rect::from_origin_size(Point::ZERO, laid_out_node.size).inflate(8.0, 8.0))
    });
}

/// A shape cuts the box it is in, so the node still finds its hits inside its size; an area
/// reaches past it, so the node does not.
#[test]
fn a_shape_cuts_the_box_and_an_area_reaches_past_it() {
    let shape = Mounted::new(LeftHalf {});
    let area = Mounted::new(Margin {});
    assert!(RenderObject::<BoxProtocol>::hit_test_stays_in_size(&shape));
    assert!(!RenderObject::<BoxProtocol>::hit_test_stays_in_size(&area));

    let size = Size::new(40.0, 30.0);
    let slop = |node: &dyn RenderObject<BoxProtocol>, kind| node.hit_slop_area(size, kind);
    assert_eq!(
        slop(&area, PointerKind::Touch),
        Some(Rect::from_ltrb(-8.0, -8.0, 48.0, 38.0))
    );
    assert_eq!(slop(&area, PointerKind::Mouse), None);
    assert_eq!(slop(&shape, PointerKind::Touch), None);

    let run = RenderTester::mount(
        box_node(shape)
            .label("shape")
            .child(box_node(RenderColoredBox::red(40.0, 30.0)).label("child")),
    )
    .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
    .run_layout();
    assert_eq!(run.hit(19.0, 5.0), [run.id("child"), run.id("shape")]);
    assert_eq!(run.hit(21.0, 5.0), []);
}

/// Draws a mark in its own size before its child, which it paints itself.
#[derive(Debug, RenderConfig, Inspect)]
struct Plate {}

impl Render for Plate {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.paint(|laid_out_node, ctx| {
        assert_eq!(
            laid_out_node.size,
            ctx.size(),
            "both say the committed size"
        );
        let plate = Rect::from_origin_size(Point::ZERO, laid_out_node.size);
        ctx.canvas().draw_rect(plate, &Paint::fill(Color::GREEN));
        ctx.paint_child();
    });
}

/// The paint hook stands in place of the paint of the child: it draws, and paints the child where
/// it says, in a box tree and in a sliver tree. Without a child it still draws.
#[test]
fn a_paint_hook_paints_the_node_and_its_child_in_both_trees() {
    let red = || box_node(RenderColoredBox::red(100.0, 40.0));
    let in_box = RenderTester::mount(box_node(Mounted::new(Plate {})).child(red()))
        .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
        .run_frame();
    assert_eq!(in_box.draw_list().colors(), [Color::GREEN, Color::RED]);

    let sliver = sliver_node(Mounted::new(Plate {}))
        .child(sliver_node(RenderSliverToBoxAdapter::new()).child(red()));
    let in_sliver = RenderTester::mount(
        box_node(RenderViewport::new(AxisDirection::TopToBottom)).child(sliver),
    )
    .with_size(Size::new(100.0, 100.0))
    .run_frame();
    assert_eq!(in_sliver.draw_list().colors(), [Color::GREEN, Color::RED]);

    let childless = RenderTester::mount(box_node(Mounted::new(Plate {})))
        .with_size(Size::new(10.0, 10.0))
        .run_frame();
    assert_eq!(childless.draw_list().colors(), [Color::GREEN]);
}

/// Fills what it paints, and the transparent pixels around it, with one colour.
#[derive(Debug, RenderConfig, Inspect)]
struct Dyed {}

fn dye() -> PaintEffects {
    let fill = ColorFilter::mode(Color::BLUE, BlendMode::SrcOver);
    PaintEffects::NONE
        .with_opacity(PaintOpacity::new(0.5))
        .with_filter(PaintFilter::color(Arc::new(fill)))
}

impl Render for Dyed {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.effects(|_| dye());
}

/// The same around a plate of its own.
#[derive(Debug, RenderConfig, Inspect)]
struct DyedPlate {}

impl Render for DyedPlate {
    type Children = Through;
    const HOOKS: Hooks<Self> =
        Hooks::<Self>::NONE
            .effects(|_| dye())
            .paint(|laid_out_node, ctx| {
                let plate = Rect::from_origin_size(Point::ZERO, laid_out_node.size);
                ctx.canvas().draw_rect(plate, &Paint::fill(Color::GREEN));
            });
}

/// Fades out as a motion track, over whatever it holds.
#[derive(Debug, RenderConfig, Inspect)]
struct Fading {}

impl Render for Fading {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.effects(|_| {
        let run = CubicBezierTrack::try_new(
            CubicBezier::LINEAR,
            TrackTime::from_nanos(1),
            Duration::from_millis(100),
            1.0,
            0.0,
        );
        let mut effects = PaintEffects::NONE;
        effects.fade = Some(Arc::new(run.expect("a fade").into()));
        effects
    });
}

/// A filter, an opacity and a fade are layers around a child or around what the node draws itself. Around
/// neither there is none: they would change the pixels up to the clip.
#[test]
fn an_effect_with_nothing_under_it_is_no_layer() {
    let layers = |node: TreeNode| {
        let run = RenderTester::mount(node)
            .with_size(Size::new(40.0, 40.0))
            .run_frame();
        let effects = |tree: &flui_layer::LayerTree| {
            tree.iter()
                .filter(|(_, node)| {
                    matches!(node.layer(), Layer::ColorFilter(_) | Layer::Opacity(_))
                })
                .count()
        };
        run.layer_tree().map_or(0, effects)
    };
    let red = || box_node(RenderColoredBox::red(40.0, 40.0));
    assert_eq!(layers(box_node(Mounted::new(Dyed {})).child(red())), 2);
    assert_eq!(layers(box_node(Mounted::new(Dyed {}))), 0);
    assert_eq!(layers(box_node(Mounted::new(DyedPlate {}))), 2);
    assert_eq!(layers(box_node(Mounted::new(Fading {})).child(red())), 1);
    assert_eq!(layers(box_node(Mounted::new(Fading {}))), 0);
}

/// Cut to its box twice: whichever hook comes last says how.
#[derive(Debug, RenderConfig, Inspect)]
struct CutTwice<const LAYER_LAST: bool> {}

fn whole_box<const LAYER_LAST: bool>(
    laid_out_node: &LaidOutNode<'_, CutTwice<LAYER_LAST>>,
) -> PaintClip {
    let rect = Rect::from_origin_size(Point::ZERO, laid_out_node.size);
    PaintClip::Rect {
        rect,
        behavior: Clip::HardEdge,
    }
}

impl<const LAYER_LAST: bool> Render for CutTwice<LAYER_LAST> {
    type Children = Through;
    const HOOKS: Hooks<Self> = if LAYER_LAST {
        Hooks::<Self>::NONE
            .clip_in_paint(|laid_out_node| Some(whole_box(laid_out_node)))
            .clip(|laid_out_node| Some(whole_box(laid_out_node)))
    } else {
        Hooks::<Self>::NONE
            .clip(|laid_out_node| Some(whole_box(laid_out_node)))
            .clip_in_paint(|laid_out_node| Some(whole_box(laid_out_node)))
    };
}

/// The clip of a layer stands over nothing too; one in the picture goes with what it would cut.
#[test]
fn the_later_of_two_clip_hooks_holds() {
    let clips = |node: TreeNode| {
        let run = RenderTester::mount(node)
            .with_size(Size::new(40.0, 40.0))
            .run_frame();
        let clips = |tree: &flui_layer::LayerTree| {
            tree.iter()
                .filter(|(_, node)| matches!(node.layer(), Layer::ClipRect(_)))
                .count()
        };
        run.layer_tree().map_or(0, clips)
    };
    assert_eq!(clips(box_node(Mounted::new(CutTwice::<true> {}))), 1);
    assert_eq!(clips(box_node(Mounted::new(CutTwice::<false> {}))), 0);
}

/// Paints a plate over its whole size, and its child in the left half of it alone.
#[derive(Debug, RenderConfig, Inspect)]
struct Drawer {
    #[affects(paint)]
    #[inspect(skip)]
    behavior: Clip,
}

impl Drawer {
    fn opening(&self, size: Size) -> PaintClip {
        PaintClip::Rect {
            rect: Rect::from_xywh(0.0, 0.0, size.width / 2.0, size.height),
            behavior: self.behavior,
        }
    }
}

impl Render for Drawer {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .paint(|laid_out_node, ctx| {
            let plate = Rect::from_origin_size(Point::ZERO, laid_out_node.size);
            ctx.canvas().draw_rect(plate, &Paint::fill(Color::BLUE));
            ctx.with_clip(
                laid_out_node.node.opening(laid_out_node.size),
                PaintContext::<Single>::paint_child,
            );
        })
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .clip_child(|laid_out_node| Some(laid_out_node.node.opening(laid_out_node.size)));
}

/// The clip of the child alone leaves the node to be hit outside it, and is what assistive
/// technology is told; a clip that cuts nothing does neither. The node keeps its own paint whole:
/// one clip layer, which the paint opened.
///
/// Red-check: ask the child wherever the node is hit.
/// ```diff
/// src/layout/node.rs
/// -            (!cuts_child_alone || is_left())
/// +            (!cuts_child_alone || is_left() || true)
/// ```
/// Red-check: miss the node with its child.
/// ```diff
/// src/layout/node.rs
/// -            || (!cuts_child_alone && !is_left())
/// +            || !is_left()
/// ```
#[test]
fn a_child_cut_alone_leaves_the_rest_of_the_node() {
    for (behavior, outside, told) in [
        (
            Clip::HardEdge,
            "drawer",
            Some(Rect::from_xywh(0.0, 0.0, 50.0, 40.0)),
        ),
        (Clip::None, "child", None),
    ] {
        let run = RenderTester::mount(
            box_node(Mounted::new(Drawer { behavior }))
                .label("drawer")
                .child(box_node(RenderColoredBox::red(100.0, 40.0)).label("child")),
        )
        .with_size(Size::new(100.0, 40.0))
        .run_frame();
        let first = |x: f64| run.hit_first(x, 20.0);
        assert_eq!(first(10.0), Some(run.id("child")), "{behavior:?}");
        assert_eq!(first(90.0), Some(run.id(outside)), "{behavior:?}");

        let owner = run.owner();
        let node = owner
            .render_object::<Mounted<Drawer>>(run.id("drawer"))
            .expect("the drawer is mounted");
        let size = Size::new(100.0, 40.0);
        assert_eq!(
            RenderObject::<BoxProtocol>::describe_approximate_paint_clip(node, 0, size),
            told,
            "{behavior:?}"
        );

        let clips = run.layer_tree().map_or(0, |tree| {
            tree.iter()
                .filter(|(_, node)| matches!(node.layer(), Layer::ClipRect(_)))
                .count()
        });
        assert_eq!(clips, 1, "{behavior:?}: the paint opens the clip");
    }
}

/// Cut to a shape that holds nothing: a line at the left edge.
#[derive(Debug, RenderConfig, Inspect)]
struct Shut {}

impl Render for Shut {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.clip_in_paint(|laid_out_node| {
        Some(PaintClip::Rect {
            rect: Rect::from_xywh(0.0, 0.0, 0.0, laid_out_node.size.height),
            behavior: Clip::HardEdge,
        })
    });
}

/// A shape that holds nothing is not hit on its line, though the line contains the points on it.
///
/// Red-check: ask an empty shape what it contains.
/// ```diff
/// src/layout/node.rs
/// -            .is_none_or(|clip| !clip.is_empty() && clip.contains(at))
/// +            .is_none_or(|clip| clip.contains(at))
/// ```
#[test]
fn an_empty_clip_is_not_hit_on_its_line() {
    let run = RenderTester::mount(
        box_node(Mounted::new(Shut {})).child(box_node(RenderColoredBox::red(40.0, 40.0))),
    )
    .with_size(Size::new(40.0, 40.0))
    .run_frame();
    assert_eq!(run.hit_first(0.0, 20.0), None);
}

/// Is hit itself in its left half, behind its child.
#[derive(Debug, RenderConfig, Inspect)]
struct LeftSide {}

impl Render for LeftSide {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|_| Hit::behind_child(HitTestBehavior::Opaque))
        .hit_self(|laid_out_node, at| at.dx < laid_out_node.size.width / 2.0);
}

/// The child is asked first and everywhere in the box; where it is not hit the node is, inside
/// its own shape alone. The shape lets nothing out of the box.
#[test]
fn a_node_is_hit_in_its_own_shape_behind_its_child() {
    let over = |child: Hit| {
        RenderTester::mount(
            box_node(Mounted::new(LeftSide {})).label("node").child(
                box_node(meets(child))
                    .label("child")
                    .child(box_node(RenderColoredBox::red(40.0, 30.0))),
            ),
        )
        .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
        .run_layout()
    };
    let hit = over(Hit::ABSORB);
    let both = [hit.id("child"), hit.id("node")];
    assert_eq!(hit.hit(5.0, 5.0), both, "the child, in the shape");
    assert_eq!(hit.hit(35.0, 5.0), both, "the child, outside the shape");
    assert_eq!(hit.hit(45.0, 5.0), [], "outside the box");

    let let_through = over(Hit::NOTHING);
    assert_eq!(let_through.hit(5.0, 5.0), [let_through.id("node")]);
    assert_eq!(let_through.hit(35.0, 5.0), []);
    assert_eq!(let_through.hit(-5.0, 5.0), []);

    let node = Mounted::new(LeftSide {});
    assert!(RenderObject::<BoxProtocol>::hit_test_stays_in_size(&node));
}

/// Asks its child wherever the position is, and is hit itself where its child is not.
#[derive(Debug, RenderConfig)]
struct Elsewhere {
    #[affects(none)]
    hit: Hit,
}

impl Inspect for Elsewhere {
    fn kind(&self) -> &'static str {
        "Elsewhere"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Elsewhere {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE
        .hit(|node| node.hit)
        .asks_child_outside_size();
}

/// With the flag a position outside the node's size reaches the child, and never the node itself.
/// A node whose child is not asked is not hit there either.
#[test]
fn a_child_shown_elsewhere_is_asked_outside_the_size() {
    const SIZE: Size = Size::new(40.0, 30.0);
    /// The outcome at `(x, 5)`, over a child hit everywhere from 50 on.
    fn outcome(node: &dyn RenderObject<BoxProtocol>, x: f64) -> (bool, bool) {
        let position = Offset::new(x, 5.0);
        // A child asked at no position of its own is asked where it was placed: at the origin.
        let outcome = node.hit_test_raw(position, 1, SIZE, &mut |_, at, _| {
            at.unwrap_or(position).dx >= 50.0
        });
        (outcome.add_self, outcome.blocks_below)
    }
    let opaque = Hit::behind_child(HitTestBehavior::Opaque);
    let elsewhere = Mounted::new(Elsewhere { hit: opaque });
    assert_eq!(outcome(&elsewhere, 60.0), (true, true), "the child");
    assert_eq!(outcome(&elsewhere, 45.0), (false, false), "neither");
    assert_eq!(outcome(&elsewhere, 5.0), (true, true), "the node itself");
    assert_eq!(outcome(&meets(opaque), 60.0), (false, false), "no flag");
    let shut = Mounted::new(Elsewhere { hit: Hit::ABSORB });
    assert_eq!(outcome(&shut, 60.0), (false, false), "the child not asked");

    assert!(!RenderObject::<BoxProtocol>::hit_test_stays_in_size(
        &elsewhere
    ));
}

/// Has no line, whatever its child has.
#[derive(Debug, RenderConfig, Inspect)]
struct Lineless {}

impl Render for Lineless {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.line(|_, _| Line::None);
}

/// A box without a line answers no baseline before a layout and forwards none after it.
#[test]
fn a_box_without_a_line_has_no_baseline() {
    let text = RenderParagraph::new(TextSpan::new("line"), TextDirection::Ltr);
    let mut run = RenderTester::mount(
        box_node(Mounted::new(Lineless {}))
            .label("lineless")
            .child(box_node(text).label("child")),
    )
    .with_constraints(BoxConstraints::loose(Size::new(100.0, 100.0)))
    .run_layout();
    let (lineless, child) = (run.id("lineless"), run.id("child"));
    let loose = BoxConstraints::loose(Size::new(100.0, 100.0));
    assert!(
        run.dry_baseline(child, loose, TextBaseline::Alphabetic)
            .is_some(),
        "a text has a baseline"
    );
    assert_eq!(
        run.dry_baseline(lineless, loose, TextBaseline::Alphabetic),
        None
    );
    let node = Mounted::new(Lineless {});
    assert_eq!(
        RenderObject::<BoxProtocol>::line_owner(&node, TextBaseline::Alphabetic),
        LineOwner::Itself
    );
}

/// Names itself where it is told to, if anywhere.
#[derive(Debug, RenderConfig)]
struct Landmark {
    #[affects(none)]
    anchor: Option<SubtreeAnchor>,
}

impl Inspect for Landmark {
    fn kind(&self) -> &'static str {
        "Landmark"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Landmark {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.identity(|node| node.anchor.as_ref());
}

/// A node is named from its insertion to its removal, and an update moves the name. An update
/// that keeps the anchor leaves it to a node that took it since, and so does a removal.
#[test]
fn a_mounted_node_is_named_in_the_anchor_of_its_configuration() {
    let (first, second) = (SubtreeAnchor::new(), SubtreeAnchor::new());
    let named = |anchor: Option<&SubtreeAnchor>| Landmark {
        anchor: anchor.cloned(),
    };
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let insert = |owner: &mut PipelineOwner, anchor| {
        owner.insert::<BoxProtocol>(Box::new(Mounted::new(named(Some(anchor)))))
    };
    let update = |owner: &mut PipelineOwner, id, anchor| {
        let impact = owner
            .update_render_object::<Mounted<Landmark>>(id, |node| node.update(&mut named(anchor)));
        assert_eq!(impact, Some(Impact::NONE));
    };

    let node = insert(&mut owner, &first);
    assert_eq!(first.get(), Some(node));
    update(&mut owner, node, Some(&second));
    assert_eq!((first.get(), second.get()), (None, Some(node)));
    update(&mut owner, node, None);
    assert_eq!(second.get(), None);
    update(&mut owner, node, Some(&first));
    assert_eq!(first.get(), Some(node));

    let newer = insert(&mut owner, &first);
    assert_eq!(first.get(), Some(newer));
    update(&mut owner, node, Some(&first));
    assert_eq!(first.get(), Some(newer), "kept by the newer node");
    owner.remove_render_object(node);
    assert_eq!(
        first.get(),
        Some(newer),
        "a removal takes its own name alone"
    );
    owner.remove_render_object(newer);
    assert_eq!(first.get(), None);
}

/// Its last field fails when it is compared.
#[derive(Debug, RenderConfig)]
struct Faulty {
    #[affects(none)]
    anchor: SubtreeAnchor,
    #[affects(by = fails)]
    fault: u8,
}

fn fails(_: &u8, _: &u8) -> Impact {
    panic!("compared")
}

impl Inspect for Faulty {
    fn kind(&self) -> &'static str {
        "Faulty"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Faulty {
    type Children = Through;
    const HOOKS: Hooks<Self> = Hooks::<Self>::NONE.identity(|node| Some(&node.anchor));
}

/// An update that panics after it replaced the anchor leaves the node named in the one its
/// configuration holds, so its removal leaves no name behind.
#[test]
fn an_update_that_fails_half_way_leaves_no_stale_name() {
    let (first, second) = (SubtreeAnchor::new(), SubtreeAnchor::new());
    let faulty = |anchor: &SubtreeAnchor| Faulty {
        anchor: anchor.clone(),
        fault: 0,
    };
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let node = owner.insert::<BoxProtocol>(Box::new(Mounted::new(faulty(&first))));
    let mut next = faulty(&second);
    let updated = flui_foundation::panic::catch(|| {
        owner.update_render_object::<Mounted<Faulty>>(node, |shown| shown.update(&mut next))
    });
    assert!(updated.is_err());
    assert_eq!((first.get(), second.get()), (None, Some(node)));
    owner.remove_render_object(node);
    assert_eq!((first.get(), second.get()), (None, None));
}

/// A source that counts how often it was listened to, and whose withdrawal may fail.
#[derive(Clone)]
struct Bell(Rc<BellState>);

struct BellState {
    changed: ChangeNotifier,
    registered: Cell<usize>,
    withdrawn: Cell<usize>,
    withdrawal_fails: bool,
}

impl Bell {
    fn new() -> Self {
        Self::of(false)
    }

    fn of(withdrawal_fails: bool) -> Self {
        Self(Rc::new(BellState {
            changed: ChangeNotifier::new(),
            registered: Cell::new(0),
            withdrawn: Cell::new(0),
            withdrawal_fails,
        }))
    }

    fn ring(&self) {
        self.0.changed.notify_listeners();
    }

    /// How often it was listened to, and how often a listener went.
    fn heard(&self) -> (usize, usize) {
        (self.0.registered.get(), self.0.withdrawn.get())
    }
}

impl Source for Bell {
    fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    fn mark_on_change(&self, node: &LocalRenderInvalidationHandle, impact: Impact) -> Subscription {
        self.0.registered.set(self.0.registered.get() + 1);
        let counted = Subscription::for_source(&self.0, (), |bell, (), _| {
            bell.withdrawn.set(bell.withdrawn.get() + 1);
            assert!(!bell.withdrawal_fails, "withdrawn");
        });
        Subscription::joined(self.0.changed.mark_on_change(node, impact), counted)
    }
}

/// Watches in each way a field can, each field for a mark of its own.
#[derive(RenderConfig, Default)]
struct Listening {
    #[affects(paint)]
    many: Vec<Watched<Bell>>,
    #[affects(semantics)]
    perhaps: Option<Watched<Bell>>,
}

impl Inspect for Listening {
    fn kind(&self) -> &'static str {
        "Listening"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Listening {
    type Children = Through;
}

fn listening(many: &[&Bell], perhaps: Option<&Bell>) -> Listening {
    Listening {
        many: many
            .iter()
            .map(|bell| Watched::new((*bell).clone()))
            .collect(),
        perhaps: perhaps.cloned().map(Watched::from),
    }
}

fn insert_listening(owner: &mut PipelineOwner, node: Listening) -> RenderId {
    owner.insert::<BoxProtocol>(Box::new(Mounted::new(node)))
}

/// A source is listened to from the insertion of its node to its removal. An update listens to a
/// source it brings, ends the subscription of one it leaves out, and touches no other, whatever
/// place in the list it moved to.
#[test]
fn an_update_keeps_the_subscription_of_a_source_that_stays() {
    let [first, second, third, own] = std::array::from_fn(|_| Bell::new());
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let update = |owner: &mut PipelineOwner, id, mut next: Listening| {
        owner
            .update_render_object::<Mounted<Listening>>(id, |node| node.update(&mut next))
            .expect("the node is mounted")
    };

    let configuration = listening(&[&first, &second], Some(&own));
    assert_eq!(first.heard(), (0, 0), "nothing is mounted");
    let node = insert_listening(&mut owner, configuration);
    assert_eq!([first.heard(), second.heard(), own.heard()], [(1, 0); 3]);

    let same = listening(&[&first, &second], Some(&own));
    assert_eq!(update(&mut owner, node, same), Impact::NONE);
    let moved = listening(&[&third, &first], Some(&own));
    assert_eq!(update(&mut owner, node, moved), Impact::PAINT);
    assert_eq!([first.heard(), third.heard(), own.heard()], [(1, 0); 3]);
    assert_eq!(second.heard(), (1, 1));

    let none = listening(&[&third, &first], None);
    assert_eq!(update(&mut owner, node, none), Impact::SEMANTICS);
    assert_eq!(own.heard(), (1, 1));

    owner.remove_render_object(node);
    assert_eq!([first.heard(), third.heard()], [(1, 1); 2]);
}

/// A source that stands alone in its field is listened to, heard and left as one in a list is.
#[test]
fn a_source_alone_in_its_field_is_watched() {
    #[derive(RenderConfig)]
    struct Alone(#[affects(layout)] Watched<Bell>);
    impl Inspect for Alone {
        fn kind(&self) -> &'static str {
            "Alone"
        }

        fn inspect(&self, _out: &mut Fields<'_>) {}
    }
    impl Render for Alone {
        type Children = Through;
    }

    let (first, second) = (Bell::new(), Bell::new());
    let of = |bell: &Bell| Alone(Watched::new(bell.clone()));
    let mut run = RenderTester::mount(box_node(Mounted::new(of(&first))).label("node")).run_frame();
    let node = run.id("node");
    first.ring();
    let owner = run.owner_mut();
    owner.drain_pending_dirty();
    assert_eq!(owner.queued_for_layout(), [node]);

    let mut update = |bell: &Bell| {
        owner
            .update_render_object::<Mounted<Alone>>(node, |shown| shown.update(&mut of(bell)))
            .expect("the node is mounted")
    };
    assert_eq!(update(&first), Impact::NONE);
    assert_eq!(update(&second), Impact::LAYOUT);
    assert_eq!([first.heard(), second.heard()], [(1, 1), (1, 0)]);
}

/// A source that panics when it is listened to leaves its node without a subscription, and the next
/// update that keeps the source listens to it, rather than take it for one that is heard.
///
/// Red-check: listen to the sources an update brings alone.
/// ```diff
/// src/layout/mounted.rs
/// -        self.listen(impact, failure)
/// +        if impact.is_none() { impact } else { self.listen(impact, failure) }
/// ```
#[test]
fn a_source_that_refused_its_listener_is_heard_after_the_next_update() {
    #[derive(Clone)]
    struct Refusing(Rc<(Cell<bool>, ChangeNotifier)>);
    impl Source for Refusing {
        fn is_same(&self, other: &Self) -> bool {
            Rc::ptr_eq(&self.0, &other.0)
        }

        fn mark_on_change(
            &self,
            node: &LocalRenderInvalidationHandle,
            impact: Impact,
        ) -> Subscription {
            assert!(!self.0.0.get(), "the source refuses");
            self.0.1.mark_on_change(node, impact)
        }
    }
    #[derive(RenderConfig, Inspect)]
    struct Follows {
        #[affects(paint)]
        #[inspect(skip)]
        source: Watched<Refusing>,
    }
    impl Render for Follows {
        type Children = Through;
    }

    let refusing = Refusing(Rc::new((Cell::new(false), ChangeNotifier::new())));
    let first = Refusing(Rc::new((Cell::new(false), ChangeNotifier::new())));
    let of = |source: &Refusing| Follows {
        source: Watched::new(source.clone()),
    };
    let mut run = RenderTester::mount(box_node(Mounted::new(of(&first)))).run_frame();
    let node = run.root();
    let mut update = |source: &Refusing| {
        let mut next = of(source);
        run.owner_mut()
            .update_render_object::<Mounted<Follows>>(node, |shown| shown.update(&mut next))
    };
    refusing.0.0.set(true);
    let refused = flui_foundation::panic::catch(|| update(&refusing));
    assert!(refused.is_err());
    assert!(refusing.0.1.is_empty());

    refusing.0.0.set(false);
    assert_eq!(update(&refusing), Some(Impact::NONE));
    assert_eq!(refusing.0.1.len(), 1, "listened to by the update");
}

/// A source that refuses to be listened to, where it is made so.
struct PickySource {
    refuses: bool,
    changed: ChangeNotifier,
}
#[derive(Clone)]
struct Maybe(Rc<PickySource>);
impl Maybe {
    fn new(refuses: bool) -> Self {
        let changed = ChangeNotifier::new();
        Self(Rc::new(PickySource { refuses, changed }))
    }
}
impl Source for Maybe {
    fn is_same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    fn mark_on_change(&self, node: &LocalRenderInvalidationHandle, impact: Impact) -> Subscription {
        assert!(!self.0.refuses, "the source refuses");
        self.0.changed.mark_on_change(node, impact)
    }
}

/// A source that panics as it is listened to keeps no other unheard, and the update that brought them
/// is served all the same, though its answer went with the unwinding.
#[test]
fn a_source_that_refuses_costs_no_other_its_listener_nor_the_update_its_marks() {
    #[derive(RenderConfig, Inspect)]
    struct FollowsTwo {
        #[affects(layout)]
        #[inspect(skip)]
        first: Watched<Maybe>,
        #[affects(paint)]
        #[inspect(skip)]
        second: Watched<Maybe>,
    }
    impl Render for FollowsTwo {
        type Children = Through;
    }
    let of = |first: &Maybe, second: &Maybe| FollowsTwo {
        first: Watched::new(first.clone()),
        second: Watched::new(second.clone()),
    };

    let (quiet, other) = (Maybe::new(false), Maybe::new(false));
    let mut run = RenderTester::mount(box_node(Mounted::new(of(&quiet, &quiet)))).run_frame();
    let node = run.root();
    let owner = run.owner_mut();
    assert_eq!(owner.queued_for_layout(), []);
    let mut next = of(&Maybe::new(true), &other);
    let refused = flui_foundation::panic::catch(|| {
        owner.update_render_object::<Mounted<FollowsTwo>>(node, |shown| shown.update(&mut next))
    });
    assert!(refused.is_err());
    assert_eq!(other.0.changed.len(), 1);
    owner.drain_pending_dirty();
    assert_eq!(owner.queued_for_layout(), [node]);
}

/// The same of the sources of one field.
#[test]
fn a_source_that_refuses_costs_no_other_of_its_field_its_listener() {
    #[derive(RenderConfig, Inspect)]
    struct FollowsAll {
        #[affects(paint)]
        #[inspect(skip)]
        sources: Vec<Watched<Maybe>>,
    }
    impl Render for FollowsAll {
        type Children = Through;
    }
    let other = Maybe::new(false);
    let mut run = RenderTester::mount(box_node(Mounted::new(FollowsAll {
        sources: Vec::new(),
    })))
    .run_frame();
    let node = run.root();
    let mut next = FollowsAll {
        sources: vec![Watched::new(Maybe::new(true)), Watched::new(other.clone())],
    };
    let refused = flui_foundation::panic::catch(|| {
        run.owner_mut()
            .update_render_object::<Mounted<FollowsAll>>(node, |shown| shown.update(&mut next))
    });
    assert!(refused.is_err());
    assert_eq!(other.0.changed.len(), 1);
}

/// A comparison that panics half way through an update leaves a node that shows some of the next
/// configuration: all of it is done again, and what the update brought is listened to.
#[test]
fn an_update_that_fails_half_way_is_done_again_and_heard() {
    #[derive(RenderConfig, Inspect)]
    struct HalfWay {
        #[affects(paint)]
        #[inspect(skip)]
        source: Watched<Maybe>,
        #[affects(by = fails)]
        #[inspect(skip)]
        fault: u8,
    }
    impl Render for HalfWay {
        type Children = Through;
    }
    let of = |source: &Maybe| HalfWay {
        source: Watched::new(source.clone()),
        fault: 0,
    };
    let brought = Maybe::new(false);
    let mut run = RenderTester::mount(box_node(Mounted::new(of(&Maybe::new(false)))))
        .with_semantics_enabled()
        .run_frame();
    let node = run.root();
    let owner = run.owner_mut();
    let mut next = of(&brought);
    let updated = flui_foundation::panic::catch(|| {
        owner.update_render_object::<Mounted<HalfWay>>(node, |shown| shown.update(&mut next))
    });
    assert!(updated.is_err());
    owner.drain_pending_dirty();
    assert_eq!(owner.queued_for_layout(), [node]);
    assert_eq!(owner.queued_for_semantics(), [node]);
    assert_eq!(brought.0.changed.len(), 1);
}

/// A change a source tells of marks what its field names, with no update.
#[test]
fn a_change_of_a_watched_source_marks_what_its_field_affects() {
    let (painted, described, late) = (Bell::new(), Bell::new(), Bell::new());
    let mut run = RenderTester::mount(
        box_node(Mounted::new(listening(&[&painted], Some(&described)))).label("node"),
    )
    .with_semantics_enabled()
    .run_frame();
    let node = run.id("node");
    let marks_of = |run: &mut FrameRun, bell: &Bell| {
        run.pump();
        assert!(!run.owner().has_dirty_nodes(), "at rest");
        bell.ring();
        let owner = run.owner_mut();
        owner.drain_pending_dirty();
        let queued = [
            owner.queued_for_layout(),
            owner.queued_for_paint(),
            owner.queued_for_semantics(),
        ];
        let marked = queued.map(|queue| !queue.is_empty());
        run.pump();
        marked
    };
    assert_eq!(marks_of(&mut run, &painted), [false, true, false]);
    assert_eq!(marks_of(&mut run, &described), [false, false, true]);

    run.owner_mut()
        .update_render_object::<Mounted<Listening>>(node, |shown| {
            shown.update(&mut listening(&[&painted, &late], Some(&described)))
        });
    assert_eq!(
        marks_of(&mut run, &late),
        [false, true, false],
        "come by an update"
    );
}

/// A node taken out of the tree is not listening, and hears its sources again where it is put back.
#[test]
fn a_moved_node_listens_again() {
    let bell = Bell::new();
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let node = insert_listening(&mut owner, listening(&[&bell], None));
    let token = owner
        .detach_render_subtrees(&[node])
        .expect("the node is attached");
    assert_eq!(bell.heard(), (1, 1));
    owner
        .attach_render_subtrees(token)
        .expect("nothing changed while the node was out");
    assert_eq!(bell.heard(), (2, 1));

    owner.drain_pending_dirty();
    assert!(!owner.has_pending_invalidations());
    bell.ring();
    assert!(owner.has_pending_invalidations(), "marked where it is now");
}

/// A frame driver is told of a node whose layout was asked for once, and not of one to be painted.
#[test]
fn a_driver_notes_a_node_marked_for_layout_once() {
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let node = insert_listening(&mut owner, Listening::default());
    owner.drain_pending_dirty();
    let handle = owner
        .local_render_invalidation_handle(node)
        .expect("the node is attached");
    let pipeline = flui_rendering::pipeline::PipelineCell::new(owner);
    let mut noted = flui_rendering::pipeline::NotedLayouts::default();

    handle.mark_needs_paint().expect("the node is attached");
    assert!(!pipeline.note_layout_marks(&mut noted), "a paint mark");
    handle.mark_needs_layout().expect("the node is attached");
    assert!(
        pipeline.note_layout_marks(&mut noted),
        "beside a paint mark"
    );
    assert!(!pipeline.note_layout_marks(&mut noted), "noted before");
}

/// Sources whose withdrawals panic leave no other listened to, and the node keeps none.
#[test]
fn a_withdrawal_that_fails_leaves_no_other_source_listened_to() {
    let (failing, next, own) = (Bell::of(true), Bell::new(), Bell::of(true));
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let place = insert_listening(&mut owner, Listening::default());
    let handle = owner
        .local_render_invalidation_handle(place)
        .expect("the node is attached");
    let mut node = Mounted::new(listening(&[&failing, &next], Some(&own)));
    let object: &mut dyn RenderObject<BoxProtocol> = &mut node;
    object.attach(handle);
    let detached = flui_foundation::panic::catch(|| object.detach());
    assert!(detached.is_err());
    assert_eq!([failing.heard(), next.heard(), own.heard()], [(1, 1); 3]);
}

/// A configuration made of others: one that is always there and one that may be absent.
#[derive(RenderConfig)]
struct Whole {
    #[affects(part)]
    always: Listening,
    #[affects(part = layout)]
    perhaps: Option<Box<Listening>>,
}

impl Inspect for Whole {
    fn kind(&self) -> &'static str {
        "Whole"
    }

    fn inspect(&self, _out: &mut Fields<'_>) {}
}

impl Render for Whole {
    type Children = Through;
}

/// A part marks what its own fields say of a change, a source of it is listened to for the node of
/// the whole, and one that arrives or leaves marks what the whole says.
#[test]
fn a_part_marks_and_listens_as_a_configuration_of_its_own() {
    let [painted, described, late] = std::array::from_fn(|_| Bell::new());
    let whole = |many: &[&Bell], perhaps: Option<&Bell>| Whole {
        always: listening(many, None),
        perhaps: perhaps.map(|bell| Box::new(listening(&[], Some(bell)))),
    };
    let mut owner = PipelineOwner::new(flui_rendering::TextContextHandle::standalone());
    let node = owner.insert::<BoxProtocol>(Box::new(Mounted::new(whole(&[&painted], None))));
    let mut update = |mut next: Whole| {
        owner
            .update_render_object::<Mounted<Whole>>(node, |shown| shown.update(&mut next))
            .expect("the node is mounted")
    };

    assert_eq!(update(whole(&[&painted], None)), Impact::NONE);
    assert_eq!(
        update(whole(&[&painted, &late], None)),
        Impact::PAINT,
        "its own field"
    );
    assert_eq!(
        update(whole(&[&painted], Some(&described))),
        Impact::PAINT | Impact::LAYOUT,
        "arrived"
    );
    assert_eq!(update(whole(&[&painted], Some(&described))), Impact::NONE);
    assert_eq!(
        update(whole(&[&painted], Some(&late))),
        Impact::SEMANTICS,
        "a part that stays"
    );
    assert_eq!([painted.heard(), described.heard()], [(1, 0), (1, 1)]);
    assert_eq!(late.heard(), (2, 1), "left the one part, came to the other");
    assert_eq!(update(whole(&[&painted], None)), Impact::LAYOUT, "left");
    assert_eq!(late.heard(), (2, 2));

    assert_eq!(update(whole(&[&painted], Some(&described))), Impact::LAYOUT);
    owner.remove_render_object(node);
    assert_eq!([painted.heard(), described.heard()], [(1, 1), (2, 2)]);
}

/// A change that a source of a part tells of marks the node of the whole with no update.
#[test]
fn a_source_of_a_part_marks_the_node_of_the_whole() {
    let (painted, described) = (Bell::new(), Bell::new());
    let mut run = RenderTester::mount(
        box_node(Mounted::new(Whole {
            always: listening(&[&painted], None),
            perhaps: Some(Box::new(listening(&[], Some(&described)))),
        }))
        .label("node"),
    )
    .with_semantics_enabled()
    .run_frame();
    let node = run.id("node");
    run.pump();
    let owner = run.owner_mut();
    painted.ring();
    owner.drain_pending_dirty();
    assert_eq!(owner.queued_for_paint(), [node]);
    assert_eq!(owner.queued_for_semantics(), []);
    described.ring();
    owner.drain_pending_dirty();
    assert_eq!(owner.queued_for_semantics(), [node]);
    assert_eq!(owner.queued_for_layout(), []);
}
