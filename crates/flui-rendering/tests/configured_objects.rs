//! Render objects written as a configuration (`flui_rendering::layout`, ADR-0521): what the
//! derived update takes over, marks and leaves behind, and what a node whose child is passed
//! `Through` answers in a box tree and in a sliver tree.

use std::any::TypeId;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_foundation::inspect::{Fields, Inspect};
use flui_objects::{RenderColoredBox, RenderParagraph, RenderSliverToBoxAdapter, RenderViewport};
use flui_painting::typography::TextSpan;
use flui_rendering::RenderUpdateImpact as Impact;
use flui_rendering::constraints::{AxisDirection, BoxConstraints, SliverGeometry};
use flui_rendering::layout::{Hooks, Mounted, Render, RenderConfig, Through};
use flui_rendering::parent_data::{BoxParentData, SliverPhysicalParentData};
use flui_rendering::protocol::{BoxProtocol, SliverProtocol};
use flui_rendering::testing::{BoxQueryRun, Probe, RenderTester, TreeNode, box_node, sliver_node};
use flui_rendering::traits::{PaintEffects, PaintOpacity, RenderObject, TextBaseline};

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
        .effects(|shown| {
            PaintEffects::NONE.with_opacity(PaintOpacity::new(shown.size.width / 100.0))
        })
        .skip_paint(|veil| veil.down)
        .visits(|shown, slot| !shown.node.down && slot == 0);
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
    fn answers<P: flui_rendering::protocol::Protocol>(
        node: &dyn RenderObject<P>,
    ) -> (Option<f64>, bool, [bool; 2]) {
        let size = Size::new(30.0, 20.0);
        (
            node.paint_effects(size).opacity.map(PaintOpacity::alpha),
            node.skip_paint(),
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
    assert!(RenderObject::<BoxProtocol>::forwards_baseline_to_only_child(&plain));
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
