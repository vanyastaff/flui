//! `TreeSliver` mounted as an application mounts it: a node's children are asked when it
//! expands; a toggle reveals or hides the node's rows as one block, a second toggle turns it
//! back, and a block's rows leave once it has hidden them; a row keeps its state when rows are
//! inserted above it; each row publishes the semantics of a tree item. The layout is pinned by
//! the `harness_tree_sliver_*` rows of `flui-objects`.

use std::cell::{Cell, RefCell};
#[expect(
    clippy::disallowed_types,
    reason = "the test tree is keyed by node names"
)]
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use flui_foundation::geometry::Size;
use flui_objects::{RenderSemanticsAnnotations, RenderTreeSliver, RosterRevision};
use flui_protocol::wire::Role;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{IntoView, ViewExt, ViewState};
use flui_widgets::{
    CustomScrollView, ScrollController, ScrollView, SizedBox, SliverLayoutBuilder, Text,
    TreeNodeSource, TreeRow, TreeRowExtent, TreeSliver, TreeSliverController,
};

/// The window every test lays its tree out in.
const WINDOW: Size = Size::new(300.0, 400.0);

/// A tree of named nodes, `children` listing each parent's; records each node whose children
/// were asked.
struct Folders {
    roots: Vec<String>,
    #[expect(
        clippy::disallowed_types,
        reason = "the test tree is keyed by node names"
    )]
    children: HashMap<String, Vec<String>>,
    expanded: Vec<String>,
    asked: RefCell<Vec<String>>,
}

impl Folders {
    /// Roots `roots`, and `children` as `(parent, [child, ...])`.
    fn new(roots: &[&str], children: &[(&str, &[&str])]) -> Rc<Self> {
        Self::starting_expanded(roots, children, &[])
    }

    /// The same tree, with `expanded` expanded at the start.
    fn starting_expanded(
        roots: &[&str],
        children: &[(&str, &[&str])],
        expanded: &[&str],
    ) -> Rc<Self> {
        Rc::new(Self {
            roots: roots.iter().map(ToString::to_string).collect(),
            children: children
                .iter()
                .map(|(parent, kids)| {
                    (
                        (*parent).to_owned(),
                        kids.iter().map(ToString::to_string).collect(),
                    )
                })
                .collect(),
            expanded: expanded.iter().map(ToString::to_string).collect(),
            asked: RefCell::default(),
        })
    }

    /// The nodes whose children were asked, in order, taken.
    fn take_asked(&self) -> Vec<String> {
        std::mem::take(&mut *self.asked.borrow_mut())
    }
}

impl TreeNodeSource for Folders {
    type Node = String;

    fn roots(&self) -> Vec<String> {
        self.roots.clone()
    }

    fn children(&self, node: &String) -> Vec<String> {
        self.asked.borrow_mut().push(node.clone());
        self.children.get(node).cloned().unwrap_or_default()
    }

    fn has_children(&self, node: &String) -> bool {
        self.children.contains_key(node)
    }

    fn is_initially_expanded(&self, node: &String) -> bool {
        self.expanded.contains(node)
    }
}

/// A row that names its node.
fn named(row: &TreeRow<String>) -> flui_view::BoxedView {
    Text::new(row.node.clone()).boxed()
}

/// `tree` in a scroll view filling the window, scrolled by `controller`.
fn scrolled(tree: impl IntoView, controller: &ScrollController) -> flui_view::BoxedView {
    Constrain::tight(WINDOW)
        .child(CustomScrollView::new((tree.into_view().boxed(),)).controller(controller.clone()))
        .boxed()
}

/// A tree over `source` with 50 px rows, toggled by `controller`.
fn tree(source: &Rc<Folders>, controller: &TreeSliverController<String>) -> TreeSliver<Folders> {
    TreeSliver::new(Rc::clone(source), TreeRowExtent::fixed(50.0), named)
        .controller(controller.clone())
}

/// The top of the row named `name` in the window.
fn top(t: &mut Tester, name: &str) -> f64 {
    t.rect(&find::text(name)).y
}

/// How many rows the tree's render object lays out.
fn row_count(t: &mut Tester) -> usize {
    let counts = t
        .frame()
        .read_all::<RenderTreeSliver, usize>(RenderTreeSliver::row_count);
    assert_eq!(counts.len(), 1, "one tree sliver");
    counts[0].1
}

/// The revision the tree's render object lays out.
fn revision(t: &mut Tester) -> RosterRevision {
    t.frame()
        .read_all::<RenderTreeSliver, RosterRevision>(RenderTreeSliver::revision)[0]
        .1
}

/// Half the default toggle duration.
const HALF: Duration = Duration::from_millis(75);

/// A node's children are asked when it expands and not before: nothing on mount, A's when A
/// expands, and A's again after a collapse and a second expansion, since the rows are rebuilt.
#[test]
fn a_tree_asks_for_a_nodes_children_only_when_it_expands() {
    let source = Folders::new(&["A", "B"], &[("A", &["A1", "A2"]), ("A1", &["A1x"])]);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    assert_eq!(
        source.take_asked(),
        Vec::<String>::new(),
        "nothing asked on mount"
    );
    t.expect(&find::text("A1"), matcher::gone());

    controller
        .toggle(&"A".to_owned())
        .expect("the tree holds the controller");
    t.settle();
    assert_eq!(
        source.take_asked(),
        vec!["A".to_owned()],
        "A1 is collapsed, so not asked"
    );
    t.expect(&find::text("A1"), matcher::exists());
    t.finish();
}

/// With no duration a toggle changes the rows in the next frame: A's children appear below it
/// and B moves down by their extent, A's set in by one level, then leave and B moves back.
#[test]
fn a_toggle_without_a_duration_changes_rows_at_once() {
    let source = Folders::new(&["A", "B"], &[("A", &["A1", "A2"])]);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller).duration(Duration::ZERO),
        &ScrollController::new(),
    ));
    t.pump();
    controller.toggle(&"A".to_owned()).expect("attached");
    t.pump();
    assert_eq!(top(&mut t, "A1"), 50.0);
    assert_eq!(top(&mut t, "B"), 150.0);
    assert_eq!(row_count(&mut t), 4);
    assert_eq!(
        t.rect(&find::text("A1")).x,
        10.0,
        "a child row is set in by one level"
    );
    assert_eq!(t.rect(&find::text("B")).x, 0.0);
    controller.toggle(&"A".to_owned()).expect("attached");
    t.pump();
    t.expect(&find::text("A1"), matcher::gone());
    assert_eq!(top(&mut t, "B"), 50.0);
    assert_eq!(row_count(&mut t), 2);
    t.finish();
}

/// A collapse slides the block away and removes its rows once it has hidden them.
#[test]
fn collapsing_a_node_removes_its_rows() {
    let source = Folders::starting_expanded(&["A", "B"], &[("A", &["A1", "A2"])], &["A"]);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    assert_eq!(row_count(&mut t), 4, "precondition: A starts expanded");
    controller.collapse(&"A".to_owned()).expect("attached");
    t.pump();
    assert_eq!(row_count(&mut t), 4, "the rows stay while they slide away");
    t.settle();
    assert_eq!(row_count(&mut t), 2);
    t.expect(&find::text("A1"), matcher::gone());
    assert_eq!(top(&mut t, "B"), 50.0);
    t.finish();
}

/// Halfway through A's expansion B lies 50 below its rest, half the 100 of A's block; a second
/// toggle turns the block back from there, so B moves up from 100, never jumping to either end,
/// and the block's rows leave once it is hidden.
#[test]
fn a_second_toggle_during_a_reveal_turns_it_back() {
    let source = Folders::new(&["A", "B"], &[("A", &["A1", "A2"])]);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    controller.toggle(&"A".to_owned()).expect("attached");
    t.pump();
    t.pump_for(HALF);
    let halfway = top(&mut t, "B");
    assert!(
        (95.0..=105.0).contains(&halfway),
        "precondition: B halfway down, at {halfway}"
    );
    controller.toggle(&"A".to_owned()).expect("attached");
    t.pump();
    t.pump_for(Duration::from_millis(15));
    let turned = top(&mut t, "B");
    assert!(
        turned < halfway && turned > 50.0,
        "B moves back up from {halfway}, at {turned}"
    );
    t.settle();
    assert_eq!(row_count(&mut t), 2);
    assert_eq!(top(&mut t, "B"), 50.0);
    t.finish();
}

/// A1 is expanding inside A when A collapses: when A's block is hidden its rows leave, A1's
/// animation goes with them, and the tree settles with no clock running.
#[test]
fn a_parent_collapsing_over_an_animating_child_drops_the_childs_animation() {
    let source = Folders::starting_expanded(
        &["A", "B"],
        &[("A", &["A1", "A2"]), ("A1", &["A1x", "A1y"])],
        &["A"],
    );
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    controller.expand(&"A1".to_owned()).expect("attached");
    t.pump();
    t.pump_for(Duration::from_millis(30));
    controller.collapse(&"A".to_owned()).expect("attached");
    t.settle();
    assert_eq!(row_count(&mut t), 2, "A's block, A1's inside it, has left");
    assert!(
        !controller.is_expanded(&"A".to_owned()).expect("attached"),
        "A is collapsed"
    );
    assert!(
        controller.is_expanded(&"A1".to_owned()).expect("attached"),
        "A1 stays expanded, to show when A expands again"
    );
    controller.expand(&"A".to_owned()).expect("attached");
    t.settle();
    assert_eq!(row_count(&mut t), 6, "A1 comes back expanded");
    t.finish();
}

/// Every node expanded in one frame and every node collapsed in the next settles with only the
/// roots left.
#[test]
fn collapsing_every_node_after_expanding_every_node_settles() {
    let source = Folders::new(
        &["A", "B", "C"],
        &[
            ("A", &["A1", "A2"]),
            ("A1", &["A1x"]),
            ("B", &["B1"]),
            ("C", &["C1", "C2"]),
        ],
    );
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    for node in ["A", "A1", "B", "C"] {
        controller.expand(&node.to_owned()).expect("attached");
    }
    t.pump();
    assert_eq!(row_count(&mut t), 9, "precondition: every node expanded");
    for node in ["A1", "A", "B", "C"] {
        controller.collapse(&node.to_owned()).expect("attached");
    }
    t.settle();
    assert_eq!(row_count(&mut t), 3);
    assert_eq!(top(&mut t, "C"), 100.0);
    t.finish();
}

/// A holds A1, which holds two expanded rows, and A2: a block of four rows, 200 px. Halfway
/// through A's collapse B lies 100 above its place below the block, at 150: the block slides by
/// the extent of every visible descendant, not of A's children alone.
#[test]
fn a_multilevel_collapse_slides_by_its_whole_descendant_extent() {
    let source = Folders::starting_expanded(
        &["A", "B"],
        &[("A", &["A1", "A2"]), ("A1", &["A1x", "A1y"])],
        &["A", "A1"],
    );
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    assert_eq!(top(&mut t, "B"), 250.0, "precondition: the block is 200 px");
    controller.collapse(&"A".to_owned()).expect("attached");
    t.pump();
    t.pump_for(HALF);
    let halfway = top(&mut t, "B");
    assert!(
        (145.0..=155.0).contains(&halfway),
        "B halfway up the whole block, at {halfway}"
    );
    t.settle();
    t.finish();
}

/// Twenty roots, the last expanded over ten rows, scrolled to the end: collapsing it leaves the
/// last roots on screen, the scroll offset clamped to the shorter extent.
#[test]
fn collapsing_the_last_parent_at_the_end_of_the_scroll_keeps_rows_on_screen() {
    let roots: Vec<String> = (0..20).map(|index| format!("R{index}")).collect();
    let root_names: Vec<&str> = roots.iter().map(String::as_str).collect();
    let children: Vec<String> = (0..10).map(|index| format!("R19/{index}")).collect();
    let child_names: Vec<&str> = children.iter().map(String::as_str).collect();
    let source = Folders::starting_expanded(&root_names, &[("R19", &child_names)], &["R19"]);
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(scrolled(tree(&source, &controller), &scroll));
    t.pump();
    let end = scroll.max_scroll_extent();
    assert_eq!(end, 30.0 * 50.0 - WINDOW.height, "precondition: 30 rows");
    scroll.jump_to(end).expect("not during a build");
    t.pump();
    controller.collapse(&"R19".to_owned()).expect("attached");
    t.settle();
    assert_eq!(scroll.max_scroll_extent(), 20.0 * 50.0 - WINDOW.height);
    assert_eq!(scroll.pixels(), scroll.max_scroll_extent());
    assert_eq!(
        top(&mut t, "R19"),
        WINDOW.height - 50.0,
        "the last root at the bottom"
    );
    t.expect(&find::text("R12"), matcher::exists());
    t.finish();
}

/// B's row keeps its element while A's children are inserted above it and removed again: its
/// state is created once, so it is moved by its node's key, not rebuilt at a new index.
#[test]
fn a_row_keeps_its_state_when_rows_are_inserted_above_it() {
    let source = Folders::new(&["A", "B"], &[("A", &["A1", "A2"])]);
    let controller = TreeSliverController::new();
    let states = Rc::new(Cell::new(0));
    let created = Rc::clone(&states);
    let tree = TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), move |row| {
        if row.node == "B" {
            StatefulB {
                name: row.node.clone(),
                created: Rc::clone(&created),
            }
            .boxed()
        } else {
            named(row)
        }
    })
    .controller(controller.clone())
    .duration(Duration::ZERO);
    let mut t = Tester::mount(scrolled(tree, &ScrollController::new()));
    t.pump();
    assert_eq!(states.get(), 1, "precondition: B's state created");
    controller.toggle(&"A".to_owned()).expect("attached");
    t.pump();
    assert_eq!(top(&mut t, "B"), 150.0, "precondition: B moved down");
    controller.toggle(&"A".to_owned()).expect("attached");
    t.pump();
    assert_eq!(top(&mut t, "B"), 50.0);
    assert_eq!(states.get(), 1, "B's state was never created again");
    t.finish();
}

/// B's row, whose state counts how often it is created.
#[derive(Clone, StatefulView)]
struct StatefulB {
    name: String,
    created: Rc<Cell<usize>>,
}

struct StatefulBState;

impl StatefulView for StatefulB {
    type State = StatefulBState;
    fn create_state(&self, _ctx: &dyn LifecycleContext) -> StatefulBState {
        self.created.set(self.created.get() + 1);
        StatefulBState
    }
}

impl ViewState<StatefulB> for StatefulBState {
    fn build(&self, view: &StatefulB, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::new(300.0, 50.0).child(Text::new(view.name.clone()))
    }
}

/// Another extent rule is another roster: the revision's roster changes and the rows take the
/// new extent. An equal fixed extent, or the same function, keeps the roster, and a toggle asks
/// a function only for the rows it adds.
#[test]
fn a_changed_extent_rule_starts_a_new_roster() {
    let source = Folders::new(&["A", "B", "C"], &[("A", &["A1", "A2"])]);
    let controller = TreeSliverController::new();
    let with = |extent: f64| {
        scrolled(
            TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(extent), named)
                .controller(controller.clone()),
            &ScrollController::new(),
        )
    };
    let mut t = Tester::mount(with(40.0));
    t.pump();
    let first = revision(&mut t);
    t.replace_root(with(40.0));
    t.pump();
    assert_eq!(
        revision(&mut t).roster(),
        first.roster(),
        "an equal rule keeps the roster"
    );
    t.replace_root(with(60.0));
    t.pump();
    assert_ne!(
        revision(&mut t).roster(),
        first.roster(),
        "another rule, another roster"
    );
    assert_eq!(top(&mut t, "C"), 120.0);

    // A rule that is a function: the same rule kept across rebuilds keeps the roster, and a
    // toggle asks it only for the rows it adds; another function is another roster.
    let asked = Rc::new(RefCell::new(Vec::<String>::new()));
    let counting = {
        let asked = Rc::clone(&asked);
        TreeRowExtent::by(move |node: &String, _| {
            asked.borrow_mut().push(node.clone());
            50.0
        })
    };
    let by = |rule: &TreeRowExtent<String>| {
        scrolled(
            TreeSliver::new(Rc::clone(&source), rule.clone(), named)
                .controller(controller.clone())
                .duration(Duration::ZERO),
            &ScrollController::new(),
        )
    };
    t.replace_root(by(&counting));
    t.pump();
    let roster = revision(&mut t).roster();
    asked.borrow_mut().clear();
    controller.toggle(&"A".to_owned()).expect("attached");
    t.pump();
    let mut rows = std::mem::take(&mut *asked.borrow_mut());
    rows.sort_unstable();
    assert_eq!(rows, ["A1", "A2"], "a toggle asks only the rows it adds");
    t.replace_root(by(&counting));
    t.pump();
    assert_eq!(
        revision(&mut t).roster(),
        roster,
        "the same function keeps the roster"
    );
    t.replace_root(by(&TreeRowExtent::by(|_: &String, _| 50.0)));
    t.pump();
    assert_ne!(
        revision(&mut t).roster(),
        roster,
        "another function, another roster"
    );
    t.finish();
}

/// A row built during the layout of a tree inside a `SliverLayoutBuilder` expands B the first
/// time it is built: the layout that built it reads the revision it was handed, and the next
/// frame hands the one with B's rows. The row count and every row's place agree with the rows.
#[test]
fn a_toggle_during_a_layout_builder_pass_keeps_rows_and_extents_in_step() {
    let source = Folders::new(&["A", "B", "C"], &[("B", &["B1", "B2"])]);
    let controller = TreeSliverController::new();
    let toggled = Rc::new(Cell::new(false));
    let builder = {
        let source = Rc::clone(&source);
        let toggled = Rc::clone(&toggled);
        SliverLayoutBuilder::new(move |_ctx, _dimensions| {
            let held = controller.clone();
            let toggles = controller.clone();
            let toggled = Rc::clone(&toggled);
            TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), move |row| {
                if row.node == "A" && !toggled.replace(true) {
                    let _ = toggles.toggle(&"B".to_owned());
                }
                named(row)
            })
            .controller(held)
            .duration(Duration::ZERO)
        })
    };
    let mut t = Tester::mount(scrolled(builder, &ScrollController::new()));
    t.pump();
    t.pump();
    assert!(toggled.get(), "precondition: A's row toggled B");
    assert_eq!(row_count(&mut t), 5);
    for (index, name) in ["A", "B", "B1", "B2", "C"].into_iter().enumerate() {
        assert_eq!(top(&mut t, name), 50.0 * index as f64, "{name}");
    }
    t.finish();
}

/// Each row is a tree item: its level is its depth plus one, its position is its place among
/// its siblings, and a row with children publishes whether it is expanded, which follows a
/// toggle.
#[test]
fn a_tree_row_publishes_its_level_and_expanded_state() {
    let source = Folders::starting_expanded(&["A", "B"], &[("A", &["A1", "A2"])], &["A"]);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller).duration(Duration::ZERO),
        &ScrollController::new(),
    ));
    t.pump();
    let mut items: Vec<(Option<u32>, Option<usize>, Option<bool>)> = t
        .frame()
        .read_all::<RenderSemanticsAnnotations, _>(|annotations| {
            let configuration = annotations.configuration();
            (
                configuration.level().map(std::num::NonZeroU32::get),
                configuration.position_in_set(),
                configuration.expanded(),
            )
        })
        .into_iter()
        .map(|(_, item)| item)
        .filter(|(level, ..)| level.is_some())
        .collect();
    items.sort_unstable();
    assert_eq!(
        items,
        vec![
            (Some(1), Some(0), Some(true)),
            (Some(1), Some(1), None),
            (Some(2), Some(0), None),
            (Some(2), Some(1), None),
        ]
    );
    t.expect(&find::role(Role::TreeItem).all(), matcher::count(4));
    let expanded = t.read(&find::text("A")).expanded;
    assert_eq!(expanded, Some(true));
    controller.collapse(&"A".to_owned()).expect("attached");
    t.pump();
    let expanded = t.read(&find::text("A")).expanded;
    assert_eq!(expanded, Some(false));
    t.finish();
}
