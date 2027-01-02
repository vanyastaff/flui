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
use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use flui_animation::MotionOverride;
use flui_foundation::geometry::Size;
use flui_interaction::focus::FocusNode;
use flui_objects::{RenderSemanticsAnnotations, RenderTreeSliver};
use flui_protocol::wire::Role;
use flui_rendering::layout::Mounted;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::{Tester, find, matcher};
use flui_view::prelude::{BuildContext, LifecycleContext, StatefulView};
use flui_view::{IntoView, ViewExt, ViewState};
use flui_widgets::{
    CustomScrollView, DEFAULT_TREE_TOGGLE_DURATION, Focus, ScrollController, ScrollView, SizedBox,
    SliverLayoutBuilder, SliverPadding, SliverToBoxAdapter, Text, TreeCommandError, TreeNodeSource,
    TreeRow, TreeRowExtent, TreeSliver, TreeSliverController,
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
fn a_parent_collapsing_over_an_animating_child_drops_its_animation() {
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

/// Another extent rule is another roster: the rows take the new extent and a running reveal is
/// dropped. An equal fixed extent, or the same function, keeps the roster: a collapse halfway
/// through stays halfway, and a function is asked only for the rows a toggle adds, never again
/// for the rows it answered; another function is asked for every row.
#[test]
fn a_changed_extent_rule_starts_a_new_roster() {
    let source = Folders::starting_expanded(&["A", "B", "C"], &[("A", &["A1", "A2"])], &["A"]);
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
    controller.collapse(&"A".to_owned()).expect("attached");
    t.pump();
    t.pump_for(HALF);
    let halfway = top(&mut t, "C");
    assert!(
        (110.0..=130.0).contains(&halfway),
        "precondition: C halfway up A's 80 px block, at {halfway}"
    );
    t.replace_root(with(40.0));
    t.pump();
    let kept = top(&mut t, "C");
    assert!(
        (kept - halfway).abs() < 10.0,
        "an equal rule keeps the roster and its reveal: C at {kept}"
    );
    t.replace_root(with(60.0));
    t.pump();
    assert_eq!(
        top(&mut t, "C"),
        120.0,
        "another rule, another roster: A's rows have left and the rows are 60 px"
    );

    // A rule that is a function: the same rule kept across rebuilds keeps the roster, and a
    // toggle asks it only for the rows it adds; another function is another roster.
    let asked = Rc::new(RefCell::new(Vec::<String>::new()));
    let counting = |asked: &Rc<RefCell<Vec<String>>>| {
        let asked = Rc::clone(asked);
        TreeRowExtent::by(move |node: &String, _| {
            asked.borrow_mut().push(node.clone());
            50.0
        })
    };
    let rule = counting(&asked);
    let by = |rule: &TreeRowExtent<String>| {
        scrolled(
            TreeSliver::new(Rc::clone(&source), rule.clone(), named)
                .controller(controller.clone())
                .duration(Duration::ZERO),
            &ScrollController::new(),
        )
    };
    t.replace_root(by(&rule));
    t.pump();
    asked.borrow_mut().clear();
    controller.toggle(&"A".to_owned()).expect("attached");
    t.pump();
    let mut rows = std::mem::take(&mut *asked.borrow_mut());
    rows.sort_unstable();
    assert_eq!(rows, ["A1", "A2"], "a toggle asks only the rows it adds");
    t.replace_root(by(&rule));
    t.pump();
    assert_eq!(
        std::mem::take(&mut *asked.borrow_mut()),
        Vec::<String>::new(),
        "the same function keeps the roster and asks nothing again"
    );
    let other = Rc::new(RefCell::new(Vec::<String>::new()));
    t.replace_root(by(&counting(&other)));
    t.pump();
    let mut rows = std::mem::take(&mut *other.borrow_mut());
    rows.sort_unstable();
    assert_eq!(
        rows,
        ["A", "A1", "A2", "B", "C"],
        "another function, another roster: every row is asked"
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
    use flui_semantics::SetSize;

    let source = Folders::starting_expanded(&["A", "B"], &[("A", &["A1", "A2"])], &["A"]);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller).duration(Duration::ZERO),
        &ScrollController::new(),
    ));
    t.pump();

    // The tree sliver publishes a `Tree` collection whose members are the 4
    // visible `TreeItem` rows, and the outline carries each row's level.
    t.expect(&find::role(Role::Tree), matcher::exists());
    t.expect(&find::role(Role::TreeItem).all(), matcher::count(4));
    let a = t.read(&find::text("A"));
    assert_eq!(a.level, Some(1), "A node: {a:?}");
    assert_eq!(t.read(&find::text("B")).level, Some(1));
    assert_eq!(t.read(&find::text("A1")).level, Some(2));
    assert_eq!(t.read(&find::text("A2")).level, Some(2));

    let mut items: Vec<_> = t
        .frame()
        .read_all::<Mounted<RenderSemanticsAnnotations>, _>(|annotations| {
            let configuration = annotations.configuration().configuration();
            (
                configuration.level().map(std::num::NonZeroU32::get),
                configuration.position_in_set(),
                configuration.size_of_set(),
                configuration.expanded(),
            )
        })
        .into_iter()
        .map(|(_, item)| item)
        .filter(|(level, ..)| level.is_some())
        .collect();
    items.sort_unstable_by_key(|&(level, pos, _, expanded)| (level, pos, expanded));
    assert_eq!(
        items,
        vec![
            (Some(1), Some(0), Some(SetSize::Known(2)), Some(true)),
            (Some(1), Some(1), Some(SetSize::Known(2)), None),
            (Some(2), Some(0), Some(SetSize::Known(2)), None),
            (Some(2), Some(1), Some(SetSize::Known(2)), None),
        ]
    );
    let expanded = t.read(&find::text("A")).expanded;
    assert_eq!(expanded, Some(true));
    controller.collapse(&"A".to_owned()).expect("attached");
    t.pump();
    let expanded = t.read(&find::text("A")).expanded;
    assert_eq!(expanded, Some(false));
    t.finish();
}

/// A tree told which rows are selected publishes it on each row's tree item: the selected
/// row is announced as selected and every other row as not, and a new rule moves it. A tree
/// told nothing publishes no selection.
///
/// Red-check: leave the rule off the tree item (no row is selected), or put it only on the
/// rows the rule picks (the others carry no state).
/// ```diff
/// src/scroll/tree_sliver/mod.rs
/// -                semantics = semantics.selected(is_selected(&row.node));
/// ```
/// ```diff
/// src/scroll/tree_sliver/mod.rs
/// -                semantics = semantics.selected(is_selected(&row.node));
/// +                if is_selected(&row.node) {
/// +                    semantics = semantics.selected(true);
/// +                }
/// ```
#[test]
fn a_tree_row_publishes_whether_it_is_selected() {
    let source = Folders::starting_expanded(&["A", "B"], &[("A", &["A1", "A2"])], &["A"]);
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let app = |selected: &'static str| {
        scrolled(
            tree(&source, &controller)
                .duration(Duration::ZERO)
                .selected(move |node: &String| node == selected),
            &scroll,
        )
    };
    let mut t = Tester::mount(app("A1"));
    t.pump();
    let selected =
        |t: &mut Tester| ["A", "A1", "A2", "B"].map(|name| t.read(&find::text(name)).selected);
    assert_eq!(
        selected(&mut t),
        [Some(false), Some(true), Some(false), Some(false)],
        "A1 is the selected row"
    );

    t.replace_root(app("B"));
    t.pump();
    assert_eq!(
        selected(&mut t),
        [Some(false), Some(false), Some(false), Some(true)],
        "the selection moves to B"
    );

    t.replace_root(scrolled(
        tree(&source, &controller).duration(Duration::ZERO),
        &scroll,
    ));
    t.pump();
    assert_eq!(
        selected(&mut t),
        [None; 4],
        "a tree with no rule publishes no selection"
    );
    t.finish();
}

/// A tree given a row label names each row's tree item by it, as a row whose content is a
/// button needs: the button keeps the row's text for itself, so without the label the tree
/// item has no name of its own. A new label renames the rows.
///
/// Red-check: leave the label off the tree item, and no tree item is named "folder A1".
/// ```diff
/// src/scroll/tree_sliver/mod.rs
/// -                semantics = semantics.label(label_of(&row.node));
/// ```
#[test]
fn a_tree_row_is_named_by_its_row_label() {
    let source = Folders::starting_expanded(&["A", "B"], &[("A", &["A1", "A2"])], &["A"]);
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let app = |prefix: &'static str| {
        let rows = TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), |row| {
            flui_widgets::RawButton::new(Text::new(row.node.clone()))
                .on_pressed(|_| {})
                .boxed()
        });
        scrolled(
            rows.controller(controller.clone())
                .duration(Duration::ZERO)
                .row_label(move |node: &String| format!("{prefix} {node}")),
            &scroll,
        )
    };
    let mut t = Tester::mount(app("folder"));
    t.pump();
    for name in ["A", "A1", "A2", "B"] {
        let item = t.read(&find::text(format!("folder {name}")));
        assert_eq!(item.role, Role::TreeItem, "folder {name}");
    }

    t.replace_root(app("node"));
    t.pump();
    assert_eq!(t.read(&find::text("node A1")).role, Role::TreeItem);
    t.expect(&find::text("folder A1"), matcher::gone());
    t.finish();
}

/// A1 expands inside A, then A and B collapse in one frame, and A1 is turned back before its
/// reveal ends, so it ends after theirs: A's and B's settle on one tick, A's rows leave with
/// A1's reveal, and B's rows leave too, though A1's reveal, older than both, was dropped while
/// the tree finished A's.
#[test]
fn collapses_that_settle_together_each_remove_their_rows() {
    let source = Folders::starting_expanded(
        &["A", "B"],
        &[("A", &["A1", "A2"]), ("A1", &["A1x"]), ("B", &["B1"])],
        &["A", "B"],
    );
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    assert_eq!(row_count(&mut t), 5, "precondition: A and B start expanded");
    controller.expand(&"A1".to_owned()).expect("attached");
    t.pump();
    t.pump_for(Duration::from_millis(30));
    controller.collapse(&"A".to_owned()).expect("attached");
    controller.collapse(&"B".to_owned()).expect("attached");
    t.pump();
    t.pump_for(Duration::from_millis(90));
    controller.collapse(&"A1".to_owned()).expect("attached");
    t.pump();
    t.settle();
    assert_eq!(row_count(&mut t), 2, "only the roots are left");
    t.expect(&find::text("B1"), matcher::gone());
    t.finish();
}

/// What makes a [`FragileNode`] or its source panic, and what a node's `Drop` asks.
#[derive(Default)]
struct Bombs {
    /// The names whose `Drop` panics, once each.
    drops: RefCell<Vec<&'static str>>,
    /// The name whose `Clone` panics, once and then `clone_again` more times.
    clone: Cell<Option<&'static str>>,
    clone_again: Cell<usize>,
    /// The name whose `Hash` panics after the given number of its hashes passed, once and then
    /// `hash_again` more times.
    hash: Cell<Option<(&'static str, usize)>>,
    hash_again: Cell<usize>,
    /// The name the source panics at, once, when asked whether it has children.
    has_children: Cell<Option<&'static str>>,
    /// The controller each node's `Drop` asks whether the node is expanded, while one is set,
    /// with how many answered and how many of those answered `Busy`: a node dropped while the
    /// tree changes its rows.
    asked: RefCell<Option<TreeSliverController<FragileNode>>>,
    answers: Cell<usize>,
    busy: Cell<usize>,
}

impl Bombs {
    /// Has every node's `Drop` ask `controller` during `run`, and returns how many answered and
    /// how many of those `Busy`.
    fn asking<R>(
        &self,
        controller: &TreeSliverController<FragileNode>,
        run: impl FnOnce() -> R,
    ) -> (R, usize, usize) {
        self.answers.set(0);
        self.busy.set(0);
        *self.asked.borrow_mut() = Some(controller.clone());
        let ran = run();
        *self.asked.borrow_mut() = None;
        (ran, self.answers.get(), self.busy.get())
    }
}

/// A node of [`Fragile`]'s tree, named by `name`, whose `Drop`, `Clone` and `Hash` panic as
/// `bombs` says.
struct FragileNode {
    name: &'static str,
    bombs: Rc<Bombs>,
}

impl fmt::Debug for FragileNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FragileNode({})", self.name)
    }
}

impl Clone for FragileNode {
    fn clone(&self) -> Self {
        if self.bombs.clone.get() == Some(self.name) {
            match self.bombs.clone_again.get() {
                0 => self.bombs.clone.set(None),
                more => self.bombs.clone_again.set(more - 1),
            }
            panic!("{} panics in its Clone", self.name);
        }
        Self {
            name: self.name,
            bombs: Rc::clone(&self.bombs),
        }
    }
}

impl PartialEq for FragileNode {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
    }
}

impl Eq for FragileNode {}

impl std::hash::Hash for FragileNode {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        if let Some((name, pass)) = self.bombs.hash.get()
            && name == self.name
        {
            if pass == 0 {
                match self.bombs.hash_again.get() {
                    0 => self.bombs.hash.set(None),
                    more => self.bombs.hash_again.set(more - 1),
                }
                panic!("{} panics in its Hash", self.name);
            }
            self.bombs.hash.set(Some((name, pass - 1)));
        }
        self.name.hash(state);
    }
}

impl Drop for FragileNode {
    fn drop(&mut self) {
        let asked = self.bombs.asked.borrow().clone();
        if let Some(controller) = asked {
            let answer = controller.is_expanded(self);
            self.bombs.answers.set(self.bombs.answers.get() + 1);
            if answer == Err(TreeCommandError::Busy) {
                self.bombs.busy.set(self.bombs.busy.get() + 1);
            }
        }
        let armed = {
            let mut drops = self.bombs.drops.borrow_mut();
            let at = drops.iter().position(|name| *name == self.name);
            at.map(|at| drops.remove(at))
        };
        assert!(armed.is_none(), "{} panics in its Drop", self.name);
    }
}

/// Roots A and R1 to R9, A holding A1 to A4 and A1 holding A1a; before them, the roots
/// `parents` names, each holding the one child named beside it.
#[derive(Default)]
struct Fragile {
    bombs: Rc<Bombs>,
    parents: Vec<(&'static str, &'static str)>,
}

impl Fragile {
    /// The tree with `count` more roots before A, P0 onward, each holding one child.
    fn with_parents(count: usize) -> Self {
        let name = |name: String| -> &'static str { Box::leak(name.into_boxed_str()) };
        Self {
            bombs: Rc::default(),
            parents: (0..count)
                .map(|index| (name(format!("P{index}")), name(format!("P{index}/c"))))
                .collect(),
        }
    }

    fn node(&self, name: &'static str) -> FragileNode {
        FragileNode {
            name,
            bombs: Rc::clone(&self.bombs),
        }
    }

    /// The tree over `source`, toggled over `duration`, in a scroll view.
    fn mounted_over(
        source: &Rc<Self>,
        controller: &TreeSliverController<FragileNode>,
        scroll: &ScrollController,
        duration: Duration,
    ) -> flui_view::BoxedView {
        scrolled(
            TreeSliver::new(Rc::clone(source), TreeRowExtent::fixed(50.0), |row| {
                Text::new(row.node.name).boxed()
            })
            .controller(controller.clone())
            .duration(duration),
            scroll,
        )
    }

    /// The tree over `source`, toggled over the default duration, in a scroll view.
    fn mounted(
        source: &Rc<Self>,
        controller: &TreeSliverController<FragileNode>,
        scroll: &ScrollController,
    ) -> flui_view::BoxedView {
        Self::mounted_over(source, controller, scroll, DEFAULT_TREE_TOGGLE_DURATION)
    }
}

impl TreeNodeSource for Fragile {
    type Node = FragileNode;

    fn roots(&self) -> Vec<FragileNode> {
        self.parents
            .iter()
            .map(|&(parent, _)| parent)
            .chain(["A", "R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8", "R9"])
            .map(|name| self.node(name))
            .collect()
    }

    fn children(&self, node: &FragileNode) -> Vec<FragileNode> {
        if let Some(&(_, child)) = self.parents.iter().find(|(parent, _)| *parent == node.name) {
            return vec![self.node(child)];
        }
        let names: &[&'static str] = match node.name {
            "A" => &["A1", "A2", "A3", "A4"],
            "A1" => &["A1a"],
            _ => &[],
        };
        names.iter().map(|name| self.node(name)).collect()
    }

    fn has_children(&self, node: &FragileNode) -> bool {
        if self.bombs.has_children.get() == Some(node.name) {
            self.bombs.has_children.set(None);
            panic!("the source panics at {}", node.name);
        }
        matches!(node.name, "A" | "A1")
            || self.parents.iter().any(|(parent, _)| *parent == node.name)
    }
}

/// A node's `Drop` that panics during a collapse, the expanded node's own, a removed row's or
/// both, leaves the tree's expansion, its rows and its render object's extent in step: the
/// collapse commits before a node is dropped, every node is dropped, and the first panic
/// reaches the caller after. The next frame shows the ten roots, and the next expansion lists
/// A's rows once.
#[test]
fn a_node_whose_drop_panics_in_a_collapse_leaves_rows_and_expansion_in_step() {
    for armed in [&["A"][..], &["A1"], &["A1", "A"]] {
        let source = Rc::new(Fragile::default());
        let controller = TreeSliverController::new();
        let scroll = ScrollController::new();
        let mut t = Tester::mount(scrolled(
            TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), |row| {
                Text::new(row.node.name).boxed()
            })
            .controller(controller.clone())
            .duration(Duration::ZERO),
            &scroll,
        ));
        t.pump();
        let a = source.node("A");
        controller.expand(&a).expect("attached");
        t.pump();
        assert_eq!(row_count(&mut t), 14, "{armed:?}: precondition");
        source.bombs.drops.borrow_mut().extend_from_slice(armed);
        let caught = flui_foundation::panic::catch(|| controller.collapse(&a))
            .expect_err("precondition: the node's Drop panics");
        // The node that was expanded is released before the rows its collapse removes.
        let first = if armed.contains(&"A") { "A" } else { armed[0] };
        let expected = format!("{first} panics in its Drop");
        assert_eq!(caught.text(), Some(expected.as_str()), "{armed:?}");
        assert_eq!(
            *source.bombs.drops.borrow(),
            [] as [&str; 0],
            "{armed:?}: every armed node was dropped"
        );
        t.pump();
        assert_eq!(row_count(&mut t), 10, "{armed:?}: A's rows left");
        assert_eq!(
            scroll.max_scroll_extent(),
            10.0 * 50.0 - WINDOW.height,
            "{armed:?}: the scroll extent is the rows'"
        );
        assert!(
            !controller.is_expanded(&a).expect("attached"),
            "{armed:?}: A is collapsed"
        );
        controller.expand(&a).expect("attached");
        t.pump();
        assert_eq!(row_count(&mut t), 14, "{armed:?}: A's rows are listed once");
        t.finish();
    }
}

/// An expansion walks the nodes it shows without keeping a copy of any. A1, expanded under A,
/// is walked when A expands again, and the expansion drops no A1: the bomb armed on it is still
/// armed when the expansion returns. A is expanded with its five rows.
#[test]
fn an_expansion_drops_none_of_the_nodes_it_walks() {
    let source = Rc::new(Fragile::default());
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(scrolled(
        TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), |row| {
            Text::new(row.node.name).boxed()
        })
        .controller(controller.clone())
        .duration(Duration::ZERO),
        &scroll,
    ));
    t.pump();
    let a = source.node("A");
    controller.expand(&a).expect("attached");
    controller.expand(&source.node("A1")).expect("attached");
    controller.collapse(&a).expect("attached");
    t.pump();
    assert_eq!(row_count(&mut t), 10, "precondition: A is collapsed");
    source.bombs.drops.borrow_mut().push("A1");
    controller.expand(&a).expect("attached");
    assert_eq!(
        std::mem::take(&mut *source.bombs.drops.borrow_mut()),
        ["A1"],
        "the expansion dropped no A1"
    );
    assert!(controller.is_expanded(&a).expect("attached"));
    t.pump();
    assert_eq!(row_count(&mut t), 15, "A, its four rows and A1's one");
    t.finish();
}

/// A block's rows are removed by the build that follows its collapse, which copies the rows a
/// revision still holds: R1's `Clone` panics in that copy. The animation that ends the block
/// stays with it, and the tree asks for the build that ends it again: no clock runs any more,
/// so nothing else would. The next frame removes the rows, and the next expansion lists A's
/// rows once.
#[test]
fn a_node_whose_clone_panics_while_a_block_is_removed_leaves_the_block_to_the_next_build() {
    let source = Rc::new(Fragile::default());
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(Fragile::mounted(&source, &controller, &scroll));
    t.pump();
    let a = source.node("A");
    controller.expand(&a).expect("attached");
    t.settle();
    assert_eq!(row_count(&mut t), 14, "precondition: A's rows are shown");
    controller.collapse(&a).expect("attached");
    t.pump();
    source.bombs.clone.set(Some("R1"));
    t.pump_for(DEFAULT_TREE_TOGGLE_DURATION * 2);
    assert_eq!(
        source.bombs.clone.get(),
        None,
        "precondition: the build that removes the block copied R1"
    );
    t.pump();
    assert_eq!(row_count(&mut t), 10, "the next build removes A's rows");
    controller.expand(&a).expect("attached");
    t.settle();
    assert_eq!(row_count(&mut t), 14, "A's rows are listed once");
    t.finish();
}

/// A node's `Hash` that panics every time the tree looks for the blocks to end stops the tree
/// asking for builds: the build that ends the block is asked for three more times and then no
/// more, however many frames follow. The block stays with the animation that ends it, so the
/// next command builds the tree again and, the `Hash` mended, shows A's rows.
#[test]
fn a_block_whose_removal_keeps_panicking_stops_asking_for_builds() {
    let source = Rc::new(Fragile::default());
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(Fragile::mounted(&source, &controller, &scroll));
    t.pump();
    let a = source.node("A");
    controller.expand(&a).expect("attached");
    t.settle();
    controller.collapse(&a).expect("attached");
    t.pump();
    source.bombs.hash.set(Some(("A", 0)));
    source.bombs.hash_again.set(50);
    t.pump_for(DEFAULT_TREE_TOGGLE_DURATION * 2);
    for _frame in 0..10 {
        t.pump();
    }
    assert_eq!(
        source.bombs.hash_again.get(),
        50 - 4,
        "the build that ends the block ran once, and three times more"
    );
    source.bombs.hash.set(None);
    controller.expand(&a).expect("attached");
    t.settle();
    assert_eq!(row_count(&mut t), 14, "A's rows are listed once");
    assert_eq!(top(&mut t, "R1"), 250.0);
    t.finish();
}

/// A node's `Hash` that panics while its node collapses leaves the node, its rows and its
/// clock as they were, at each hash the collapse runs and whether the block is revealing, shown
/// or removed at once: the node is still expanded and its rows settle shown, and the next
/// collapse removes them.
#[test]
fn a_node_whose_hash_panics_in_a_collapse_leaves_the_node_its_rows_and_its_clock_as_they_were() {
    for (case, duration, revealing) in [
        ("revealing", DEFAULT_TREE_TOGGLE_DURATION, true),
        ("shown", DEFAULT_TREE_TOGGLE_DURATION, false),
        ("at once", Duration::ZERO, false),
    ] {
        let mut panicked = 0;
        for pass in 0.. {
            let source = Rc::new(Fragile::default());
            let controller = TreeSliverController::new();
            let scroll = ScrollController::new();
            let mut t = Tester::mount(Fragile::mounted_over(
                &source,
                &controller,
                &scroll,
                duration,
            ));
            t.pump();
            let a = source.node("A");
            controller.expand(&a).expect("attached");
            if revealing {
                t.pump();
                t.pump_for(HALF);
            } else {
                t.settle();
            }
            source.bombs.hash.set(Some(("A", pass)));
            let collapsed = flui_foundation::panic::catch(|| controller.collapse(&a));
            source.bombs.hash.set(None);
            let Err(caught) = collapsed else {
                t.finish();
                break;
            };
            panicked += 1;
            assert_eq!(
                caught.text(),
                Some("A panics in its Hash"),
                "{case}, {pass}"
            );
            assert!(
                controller.is_expanded(&a).expect("attached"),
                "{case}, hash {pass}: A is still expanded"
            );
            // The tree is built again, so the rows the render object lays out are the tree's.
            t.replace_root(Fragile::mounted_over(
                &source,
                &controller,
                &scroll,
                duration,
            ));
            t.settle();
            assert_eq!(row_count(&mut t), 14, "{case}, hash {pass}: A's rows");
            assert_eq!(
                top(&mut t, "R1"),
                250.0,
                "{case}, hash {pass}: A's rows are shown whole"
            );
            controller.collapse(&a).expect("attached");
            t.settle();
            assert_eq!(row_count(&mut t), 10, "{case}, hash {pass}: collapsed");
            assert_eq!(top(&mut t, "R1"), 50.0, "{case}, hash {pass}");
            t.finish();
        }
        assert!(panicked >= 2, "{case}: precondition, {panicked} hashes");
    }
}

/// A node's `Clone` that panics while its node expands leaves the node collapsed with no rows
/// under it: A's own, cloned to keep its expansion, and R1's, cloned when the rows a revision
/// still holds are copied for the edit. The next expansion lists A's rows once.
#[test]
fn a_node_whose_clone_panics_in_an_expansion_leaves_the_node_collapsed() {
    for armed in ["A", "R1"] {
        let source = Rc::new(Fragile::default());
        let controller = TreeSliverController::new();
        let scroll = ScrollController::new();
        let mut t = Tester::mount(Fragile::mounted_over(
            &source,
            &controller,
            &scroll,
            Duration::ZERO,
        ));
        t.pump();
        let a = source.node("A");
        source.bombs.clone.set(Some(armed));
        let caught = flui_foundation::panic::catch(|| controller.expand(&a))
            .expect_err("precondition: the expansion clones the node");
        assert_eq!(
            caught.text(),
            Some(format!("{armed} panics in its Clone").as_str())
        );
        assert!(
            !controller.is_expanded(&a).expect("attached"),
            "{armed}: A is still collapsed"
        );
        t.pump();
        assert_eq!(row_count(&mut t), 10, "{armed}: no row was added");
        controller.expand(&a).expect("attached");
        t.pump();
        assert_eq!(row_count(&mut t), 14, "{armed}: A's rows are listed once");
        t.finish();
    }
}

/// A source that panics in the middle of a walk drops no node while the tree changes its rows.
/// A expands and the source panics when asked about A3: A1 and A2 are walked, A3 is in hand
/// and A4 is still to come. Each is dropped once the tree's state is released, where its
/// `Drop` gets the controller's answer, and the source's panic reaches the caller after.
#[test]
fn a_source_that_panics_in_a_walk_drops_no_node_while_the_tree_changes_its_rows() {
    let source = Rc::new(Fragile::default());
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(Fragile::mounted_over(
        &source,
        &controller,
        &scroll,
        Duration::ZERO,
    ));
    t.pump();
    let a = source.node("A");
    source.bombs.has_children.set(Some("A3"));
    let (caught, answers, busy) = source.bombs.asking(&controller, || {
        flui_foundation::panic::catch(|| controller.expand(&a))
    });
    let caught = caught.expect_err("precondition: the source panics");
    assert_eq!(caught.text(), Some("the source panics at A3"));
    assert_eq!(
        answers, 4,
        "A1, A2, A3 and A4 were dropped by the expansion"
    );
    assert_eq!(
        busy, 0,
        "no node was dropped while the tree changed its rows"
    );
    assert!(!controller.is_expanded(&a).expect("attached"));
    t.pump();
    assert_eq!(row_count(&mut t), 10, "no row was added");
    controller.expand(&a).expect("attached");
    t.pump();
    assert_eq!(row_count(&mut t), 14, "A's rows are listed once");
    t.finish();
}

/// A toggle that needs room for its animation ends the oldest before it changes anything.
/// Thirty-two blocks are hiding when P0 expands: ending the oldest copies the rows a revision
/// holds, and R1's `Clone` panics in that copy. P0 is left collapsed with no animation, so the
/// tree holds no more animations than its render object runs. The next expansion of P0 ends
/// the oldest and reveals P0's row over its animation.
#[test]
fn a_toggle_that_fails_to_make_room_for_its_animation_changes_nothing() {
    let source = Rc::new(Fragile::with_parents(33));
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(Fragile::mounted(&source, &controller, &scroll));
    t.pump();
    let parents: Vec<FragileNode> = source
        .parents
        .iter()
        .map(|&(parent, _)| source.node(parent))
        .collect();
    for parent in &parents[1..] {
        controller.expand(parent).expect("attached");
    }
    t.settle();
    assert_eq!(row_count(&mut t), 33 + 32 + 10, "precondition: expanded");
    for parent in &parents[1..] {
        controller.collapse(parent).expect("attached");
    }
    t.pump();
    source.bombs.clone.set(Some("R1"));
    let caught = flui_foundation::panic::catch(|| controller.expand(&parents[0]))
        .expect_err("precondition: ending the oldest animation copies the rows");
    assert_eq!(caught.text(), Some("R1 panics in its Clone"));
    assert!(
        !controller.is_expanded(&parents[0]).expect("attached"),
        "P0 is still collapsed"
    );
    t.pump();
    assert_eq!(top(&mut t, "P1"), 50.0, "P0 shows no row");
    controller.expand(&parents[0]).expect("attached");
    t.pump();
    t.pump_for(HALF);
    let revealing = top(&mut t, "P1");
    assert!(
        revealing > 50.0 && revealing < 100.0,
        "P0's row is revealing, P1 at {revealing}"
    );
    t.settle();
    assert_eq!(top(&mut t, "P1"), 100.0);
    t.finish();
}

/// A node starts as its source says when it first gets a row, under an ancestor that was
/// collapsed at mount too: A1 starts expanded under A, which starts collapsed, so nothing of
/// A is asked at mount and A's expansion shows A1 with its row. What a command decided is kept
/// over how the node starts: A1 collapsed, by a command given while A hides it or while it
/// shows, stays collapsed when A expands again.
#[test]
fn a_node_under_a_collapsed_ancestor_starts_as_its_source_says_when_it_gets_a_row() {
    let mounted = || {
        let source = Folders::starting_expanded(
            &["A", "B"],
            &[("A", &["A1", "A2"]), ("A1", &["A1a"])],
            &["A1"],
        );
        let controller = TreeSliverController::new();
        let t = Tester::mount(scrolled(
            tree(&source, &controller).duration(Duration::ZERO),
            &ScrollController::new(),
        ));
        (source, controller, t)
    };
    let (a, a1) = ("A".to_owned(), "A1".to_owned());

    let (source, controller, mut t) = mounted();
    t.pump();
    assert_eq!(row_count(&mut t), 2, "precondition: the roots");
    assert_eq!(source.take_asked(), [] as [&str; 0], "nothing under A yet");
    assert_eq!(controller.is_expanded(&a1), Ok(true), "as it starts");
    controller.expand(&a).expect("attached");
    t.pump();
    assert_eq!(row_count(&mut t), 5, "A, A1, A1a, A2 and B");
    assert_eq!(controller.is_expanded(&a1), Ok(true));
    controller.collapse(&a1).expect("attached");
    controller.collapse(&a).expect("attached");
    controller.expand(&a).expect("attached");
    t.pump();
    assert_eq!(row_count(&mut t), 4, "A1 stays collapsed");
    assert_eq!(controller.is_expanded(&a1), Ok(false));
    t.finish();

    let (_source, controller, mut t) = mounted();
    t.pump();
    controller.collapse(&a1).expect("attached");
    controller.expand(&a).expect("attached");
    t.pump();
    assert_eq!(row_count(&mut t), 4, "A1 was collapsed before it had a row");
    t.finish();
}

/// A node that starts expanded has its children asked once at mount.
#[test]
fn a_mount_asks_the_children_of_a_node_that_starts_expanded_once() {
    let source = Folders::starting_expanded(&["A", "B"], &[("A", &["A1", "A2"])], &["A"]);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    assert_eq!(row_count(&mut t), 4, "precondition: A starts expanded");
    assert_eq!(source.take_asked(), ["A"]);
    t.finish();
}

/// A build that changes no row hands the sliver the revision it already holds, so finding a
/// row's key copies no node again. R9 lies far below the window and is in no row the sliver
/// builds: once a rebuild has looked the resident keys up, the next rebuild leaves the bomb on
/// R9's `Clone` armed.
#[test]
fn a_build_that_changes_no_row_copies_no_node_for_its_keys() {
    let source = Rc::new(Fragile::with_parents(33));
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(Fragile::mounted(&source, &controller, &scroll));
    t.pump();
    t.replace_root(Fragile::mounted(&source, &controller, &scroll));
    t.pump();
    source.bombs.clone.set(Some("R9"));
    t.replace_root(Fragile::mounted(&source, &controller, &scroll));
    t.pump();
    assert_eq!(
        source.bombs.clone.take(),
        Some("R9"),
        "the rebuild copied no node of a row it does not build"
    );
    t.finish();
}

/// One controller handed to two trees drives the first that holds it: the second logs the
/// refusal and its rows toggle it through a controller of its own. Once the second tree is
/// gone, the controller still drives the first.
#[test]
fn a_controller_drives_the_first_tree_that_holds_it() {
    let first = Folders::new(&["A"], &[("A", &["A1"])]);
    let second = Folders::new(&["X"], &[("X", &["X1"])]);
    let controller = TreeSliverController::new();
    let rows_controller = Rc::new(RefCell::new(None::<TreeSliverController<String>>));
    let second_tree = {
        let saved = Rc::clone(&rows_controller);
        TreeSliver::new(Rc::clone(&second), TreeRowExtent::fixed(50.0), move |row| {
            *saved.borrow_mut() = Some(row.controller.clone());
            named(row)
        })
        .controller(controller.clone())
        .duration(Duration::ZERO)
    };
    let first_tree = tree(&first, &controller).duration(Duration::ZERO);
    let mut t = Tester::mount(
        Constrain::tight(WINDOW)
            .child(CustomScrollView::new((
                first_tree.clone().boxed(),
                second_tree.boxed(),
            )))
            .boxed(),
    );
    t.pump();
    controller.toggle(&"A".to_owned()).expect("attached");
    controller.toggle(&"X".to_owned()).expect("attached");
    t.pump();
    t.expect(&find::text("A1"), matcher::exists());
    t.expect(&find::text("X1"), matcher::gone());
    let own = rows_controller
        .borrow()
        .clone()
        .expect("precondition: the second tree built its row");
    assert!(own != controller, "the second tree's rows carry its own");
    own.toggle(&"X".to_owned()).expect("attached");
    t.pump();
    t.expect(&find::text("X1"), matcher::exists());

    t.replace_root(
        Constrain::tight(WINDOW)
            .child(CustomScrollView::new((first_tree.boxed(),)))
            .boxed(),
    );
    t.pump();
    t.expect(&find::text("X"), matcher::gone());
    controller
        .toggle(&"A".to_owned())
        .expect("the first tree still holds the controller");
    t.pump();
    t.expect(&find::text("A1"), matcher::gone());
    t.finish();
}

/// A row whose builder panics shortens nothing: the rows after it keep their places, and the
/// tree lays out every row its roster holds.
#[test]
fn a_row_that_fails_to_build_keeps_the_rows_after_it() {
    let source = Folders::new(&["A", "B", "C"], &[]);
    let mut t = Tester::mount(scrolled(
        TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), |row| {
            assert_ne!(row.node, "B", "B's row fails to build");
            named(row)
        }),
        &ScrollController::new(),
    ));
    t.pump();
    assert_eq!(row_count(&mut t), 3);
    t.expect(&find::text("B"), matcher::gone());
    assert_eq!(top(&mut t, "C"), 100.0);
    t.finish();
}

/// A source whose children never end: node `n` holds `n + 1`, and every node starts expanded.
/// The tree mounts with its limit of rows, 2^20 (`TreeNodeSource`'s documentation), and stops
/// there.
#[test]
fn a_source_whose_children_never_end_shows_at_most_its_limit_of_rows() {
    /// Node `n` holds `n + 1`, without end.
    struct Endless;

    impl TreeNodeSource for Endless {
        type Node = u32;

        fn roots(&self) -> Vec<u32> {
            vec![0]
        }

        fn children(&self, node: &u32) -> Vec<u32> {
            vec![node + 1]
        }

        fn has_children(&self, _node: &u32) -> bool {
            true
        }

        fn is_initially_expanded(&self, _node: &u32) -> bool {
            true
        }
    }

    let mut t = Tester::mount(scrolled(
        TreeSliver::new(Rc::new(Endless), TreeRowExtent::fixed(50.0), |row| {
            Text::new(row.node.to_string()).boxed()
        }),
        &ScrollController::new(),
    ));
    t.pump();
    assert_eq!(row_count(&mut t), 1 << 20);
    t.finish();
}

/// A controller no tree holds answers `Detached`, before the tree mounts and after it is gone; a
/// command from the source while the tree asks it for children answers `Busy`.
#[test]
fn a_controller_answers_detached_and_busy() {
    /// Folders A and B, whose `children` asks the controller it is handed.
    struct Asking {
        controller: RefCell<Option<TreeSliverController<String>>>,
        answers: RefCell<Vec<Result<bool, TreeCommandError>>>,
    }

    impl TreeNodeSource for Asking {
        type Node = String;

        fn roots(&self) -> Vec<String> {
            vec!["A".to_owned(), "B".to_owned()]
        }

        fn children(&self, node: &String) -> Vec<String> {
            if let Some(controller) = self.controller.borrow().as_ref() {
                self.answers.borrow_mut().push(controller.is_expanded(node));
            }
            vec![format!("{node}1")]
        }

        fn has_children(&self, node: &String) -> bool {
            !node.ends_with('1')
        }
    }

    let controller = TreeSliverController::new();
    assert_eq!(
        controller.toggle(&"A".to_owned()),
        Err(TreeCommandError::Detached),
        "no tree holds it yet"
    );
    let source = Rc::new(Asking {
        controller: RefCell::new(None),
        answers: RefCell::new(Vec::new()),
    });
    let mut t = Tester::mount(scrolled(
        TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), named)
            .controller(controller.clone())
            .duration(Duration::ZERO),
        &ScrollController::new(),
    ));
    t.pump();
    *source.controller.borrow_mut() = Some(controller.clone());
    controller.toggle(&"A".to_owned()).expect("attached");
    assert_eq!(
        *source.answers.borrow(),
        vec![Err(TreeCommandError::Busy)],
        "a command from the source while the tree changes its rows"
    );
    *source.controller.borrow_mut() = None;
    t.pump();
    t.expect(&find::text("A1"), matcher::exists());
    t.replace_root(SizedBox::new(10.0, 10.0));
    t.pump();
    assert_eq!(
        controller.toggle(&"A".to_owned()),
        Err(TreeCommandError::Detached),
        "the tree that held it is gone"
    );
    t.finish();
}

/// Another controller is another tree: the old controller answers `Detached`, the new one
/// toggles the tree, and a collapse halfway through ends at once in the new roster. Another
/// source is another tree too: its roots replace the old ones.
#[test]
fn a_replaced_controller_or_source_starts_a_new_roster() {
    let source = Folders::starting_expanded(&["A", "B"], &[("A", &["A1", "A2"])], &["A"]);
    let first = TreeSliverController::new();
    let second = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(tree(&source, &first), &ScrollController::new()));
    t.pump();
    first.collapse(&"A".to_owned()).expect("attached");
    t.pump();
    t.pump_for(HALF);
    let halfway = top(&mut t, "B");
    assert!(
        (95.0..=105.0).contains(&halfway),
        "precondition: B halfway up, at {halfway}"
    );
    t.replace_root(scrolled(tree(&source, &second), &ScrollController::new()));
    t.pump();
    assert_eq!(top(&mut t, "B"), 50.0, "the new roster has no reveal");
    assert_eq!(
        first.toggle(&"A".to_owned()),
        Err(TreeCommandError::Detached)
    );
    second.toggle(&"A".to_owned()).expect("attached");
    t.settle();
    t.expect(&find::text("A1"), matcher::exists());

    let other = Folders::new(&["X", "Y"], &[]);
    t.replace_root(scrolled(tree(&other, &second), &ScrollController::new()));
    t.pump();
    t.expect(&find::text("X"), matcher::exists());
    t.expect(&find::text("A"), matcher::gone());
    assert_eq!(row_count(&mut t), 2);
    t.finish();
}

/// Thirty-three nodes expanded in one frame: the tree animates at most 32 blocks, so the oldest
/// is finished at once and shows its row whole, and R1 lies below it at 100 while the others
/// reveal.
#[test]
fn a_thirty_third_reveal_finishes_the_oldest() {
    let roots: Vec<String> = (0..33).map(|index| format!("R{index}")).collect();
    let root_names: Vec<&str> = roots.iter().map(String::as_str).collect();
    let kids: Vec<String> = roots.iter().map(|root| format!("{root}/c")).collect();
    let pairs: Vec<(&str, [&str; 1])> = root_names
        .iter()
        .zip(&kids)
        .map(|(root, kid)| (*root, [kid.as_str()]))
        .collect();
    let children: Vec<(&str, &[&str])> = pairs
        .iter()
        .map(|(root, kid)| (*root, kid.as_slice()))
        .collect();
    let source = Folders::new(&root_names, &children);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    for root in &roots {
        controller.expand(root).expect("attached");
    }
    t.pump();
    t.pump_for(HALF);
    assert_eq!(top(&mut t, "R1"), 100.0, "R0's block is shown whole");
    t.settle();
    t.finish();
}

/// A tree that replaces another in one build takes its controller over. The tree moves from
/// under two paddings to a shallower place, so the new one is built while the old one still
/// holds the controller, and waits for it; the old one is disposed later in the same build, and
/// from then on the controller drives the new tree.
#[test]
fn a_tree_that_replaces_another_in_one_build_takes_its_controller_over() {
    let source = Folders::new(&["A"], &[("A", &["A1"])]);
    let controller = TreeSliverController::new();
    let rows_controller = Rc::new(RefCell::new(None::<TreeSliverController<String>>));
    let tree = || {
        let saved = Rc::clone(&rows_controller);
        TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), move |row| {
            *saved.borrow_mut() = Some(row.controller.clone());
            named(row)
        })
        .controller(controller.clone())
        .duration(Duration::ZERO)
    };
    let filler = || SliverToBoxAdapter::new().child(SizedBox::new(10.0, 10.0));
    let deep = |sliver: flui_view::BoxedView| {
        SliverPadding::all(0.0)
            .child(SliverPadding::all(0.0).child(sliver))
            .boxed()
    };
    let mut t = Tester::mount(
        Constrain::tight(WINDOW)
            .child(CustomScrollView::new((
                deep(tree().boxed()),
                filler().boxed(),
            )))
            .boxed(),
    );
    t.pump();
    assert!(
        rows_controller.borrow().as_ref() == Some(&controller),
        "precondition: the first tree holds the controller"
    );
    t.replace_root(
        Constrain::tight(WINDOW)
            .child(CustomScrollView::new((
                deep(filler().boxed()),
                tree().boxed(),
            )))
            .boxed(),
    );
    t.pump();
    assert!(
        rows_controller.borrow().as_ref() != Some(&controller),
        "precondition: the second tree was built while the first held the controller"
    );
    controller
        .toggle(&"A".to_owned())
        .expect("the tree that replaced the holder holds the controller");
    t.pump();
    t.expect(&find::text("A1"), matcher::exists());
    assert_eq!(row_count(&mut t), 2);
    t.finish();
}

/// A source that lists a node again shows it once with its children. A holds B, which holds A,
/// both starting expanded: the tree mounts as A, B, and A again without its children. A holds B
/// twice, B holding C: the second B is shown without C. And A, expanded, holds X, which holds A:
/// expanding X lists A below it without its children, as a walk from the roots does.
#[test]
fn a_source_that_lists_a_node_again_shows_its_children_once() {
    for (case, children, expanded, toggled, rows) in [
        (
            "below itself",
            &[("A", &["B"][..]), ("B", &["A"])][..],
            &["A", "B"][..],
            None,
            3,
        ),
        (
            "twice in one walk",
            &[("A", &["B", "B"]), ("B", &["C"])],
            &["A", "B"],
            None,
            4,
        ),
        (
            "below itself, under a node that expands",
            &[("A", &["X"]), ("X", &["A"])],
            &["A"],
            Some("X"),
            3,
        ),
    ] {
        let source = Folders::starting_expanded(&["A"], children, expanded);
        let controller = TreeSliverController::new();
        let scroll = ScrollController::new();
        let mounted = || scrolled(tree(&source, &controller).duration(Duration::ZERO), &scroll);
        let mut t = Tester::mount(mounted());
        t.pump();
        if let Some(node) = toggled {
            controller.toggle(&node.to_owned()).expect("attached");
            t.pump();
        }
        assert_eq!(row_count(&mut t), rows, "{case}");
        if toggled.is_some() {
            // A walk from the roots agrees: another extent rule starts a new roster.
            t.replace_root(scrolled(
                TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(60.0), named)
                    .controller(controller.clone())
                    .duration(Duration::ZERO),
                &scroll,
            ));
            t.pump();
            assert_eq!(row_count(&mut t), rows, "{case}: from the roots");
        }
        t.finish();
    }
}

/// What a [`Counted`] node's `Drop` asked of the tree's controller while armed.
#[derive(Default)]
struct DropProbe {
    controller: RefCell<Option<TreeSliverController<Counted>>>,
    armed: Cell<bool>,
    answers: Cell<usize>,
    busy: Cell<usize>,
}

impl DropProbe {
    /// Arms the nodes for `run`, and returns how many answered and how many of those `Busy`.
    fn during(&self, run: impl FnOnce()) -> (usize, usize) {
        self.answers.set(0);
        self.busy.set(0);
        self.armed.set(true);
        run();
        self.armed.set(false);
        (self.answers.get(), self.busy.get())
    }
}

/// Node `n` of [`Chain`], whose `Drop` asks the tree's controller whether it is expanded: the
/// answer is `Busy` when the tree runs the `Drop` while it changes its rows.
#[derive(Clone)]
struct Counted {
    number: u32,
    drop_probe: Rc<DropProbe>,
}

impl fmt::Debug for Counted {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Counted({})", self.number)
    }
}

impl PartialEq for Counted {
    fn eq(&self, other: &Self) -> bool {
        self.number == other.number
    }
}

impl Eq for Counted {}

impl std::hash::Hash for Counted {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.number.hash(state);
    }
}

impl Drop for Counted {
    fn drop(&mut self) {
        if !self.drop_probe.armed.get() {
            return;
        }
        let controller = self.drop_probe.controller.borrow().clone();
        if let Some(controller) = controller {
            let answer = controller.is_expanded(self);
            self.drop_probe
                .answers
                .set(self.drop_probe.answers.get() + 1);
            if answer == Err(TreeCommandError::Busy) {
                self.drop_probe.busy.set(self.drop_probe.busy.get() + 1);
            }
        }
    }
}

/// Node `n` holds `n + 1`, up to `length` nodes or without end, and every node starts
/// expanded.
struct Chain {
    length: Option<u32>,
    drop_probe: Rc<DropProbe>,
}

impl Chain {
    fn node(&self, number: u32) -> Counted {
        Counted {
            number,
            drop_probe: Rc::clone(&self.drop_probe),
        }
    }
}

impl TreeNodeSource for Chain {
    type Node = Counted;

    fn roots(&self) -> Vec<Counted> {
        vec![self.node(0)]
    }

    fn children(&self, node: &Counted) -> Vec<Counted> {
        vec![self.node(node.number + 1)]
    }

    fn has_children(&self, node: &Counted) -> bool {
        self.length.is_none_or(|length| node.number + 1 < length)
    }

    fn is_initially_expanded(&self, _node: &Counted) -> bool {
        true
    }
}

/// The tree over `source`, its rows changed at once, in a scroll view.
fn chain(
    source: &Rc<Chain>,
    controller: &TreeSliverController<Counted>,
    scroll: &ScrollController,
) -> flui_view::BoxedView {
    scrolled(
        TreeSliver::new(Rc::clone(source), TreeRowExtent::fixed(50.0), |row| {
            Text::new(row.node.number.to_string()).boxed()
        })
        .controller(controller.clone())
        .duration(Duration::ZERO),
        scroll,
    )
}

/// An expansion stops at the tree's limit of rows, as a mount does, and runs no node's `Drop`
/// while it changes its rows. A chain without end mounts with 2^20 rows; its root, collapsed
/// and expanded again, has 2^20 rows again, and the clones the walk kept and the node it did
/// not reach are dropped after, when the controller answers.
#[test]
fn an_expansion_stops_at_the_limit_of_rows_and_drops_no_node_while_it_changes_its_rows() {
    let drop_probe = Rc::new(DropProbe::default());
    let source = Rc::new(Chain {
        length: None,
        drop_probe: Rc::clone(&drop_probe),
    });
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(chain(&source, &controller, &scroll));
    t.pump();
    assert_eq!(row_count(&mut t), 1 << 20, "precondition: the limit");
    *drop_probe.controller.borrow_mut() = Some(controller.clone());
    let root = source.node(0);
    controller.collapse(&root).expect("attached");
    t.pump();
    assert_eq!(row_count(&mut t), 1, "precondition: collapsed");
    let (answers, busy) = drop_probe.during(|| controller.expand(&root).expect("attached"));
    assert!(answers > 0, "precondition: the walk kept nodes, {answers}");
    assert_eq!(
        busy, 0,
        "no node was dropped while the tree changed its rows"
    );
    t.pump();
    assert_eq!(row_count(&mut t), 1 << 20);
    *drop_probe.controller.borrow_mut() = None;
    t.finish();
}

/// A tree given another source runs no node's `Drop` while it changes its rows: the rows of the
/// roster the new source replaces are dropped when the controller answers. A tree that is
/// disposed releases the nodes its animations held, and none of them meets a busy tree. A
/// disposed tree has let go of its controller by then, so a node's `Drop` is answered
/// `Detached` wherever it runs: this half pins the release, not where it runs.
#[test]
fn a_restart_and_a_dispose_drop_no_node_while_the_tree_changes_its_rows() {
    let drop_probe = Rc::new(DropProbe::default());
    let source = |length| {
        Rc::new(Chain {
            length: Some(length),
            drop_probe: Rc::clone(&drop_probe),
        })
    };
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let first = source(6);
    let mut t = Tester::mount(chain(&first, &controller, &scroll));
    t.pump();
    assert_eq!(row_count(&mut t), 6, "precondition");
    *drop_probe.controller.borrow_mut() = Some(controller.clone());
    let second = source(4);
    let (answers, busy) = drop_probe.during(|| {
        t.replace_root(chain(&second, &controller, &scroll));
        t.pump();
    });
    assert_eq!(row_count(&mut t), 4, "precondition: the new source's rows");
    assert!(answers >= 6, "the replaced rows were dropped, {answers}");
    assert_eq!(
        busy, 0,
        "a restart: no node was dropped under the tree's state"
    );

    // A collapse that animates holds its node until the tree is disposed.
    t.replace_root(scrolled(
        TreeSliver::new(Rc::clone(&second), TreeRowExtent::fixed(50.0), |row| {
            Text::new(row.node.number.to_string()).boxed()
        })
        .controller(controller.clone()),
        &scroll,
    ));
    t.pump();
    controller.collapse(&second.node(1)).expect("attached");
    t.pump();
    let (answers, busy) = drop_probe.during(|| {
        t.replace_root(SizedBox::new(10.0, 10.0));
        t.pump();
    });
    assert!(
        answers > 0,
        "the disposed tree's nodes were dropped, {answers}"
    );
    assert_eq!(busy, 0, "a dispose: no node met a busy tree");
    *drop_probe.controller.borrow_mut() = None;
    t.finish();
}

/// The clock of a block is an animation controller of normal behaviour, which the platform's
/// reduced-motion policy settles at its first sample: a toggle changes the rows at once, and a
/// block that is hiding when the policy arrives ends at once.
#[test]
fn reduced_motion_changes_rows_at_once() {
    let source = Folders::new(&["A", "B"], &[("A", &["A1", "A2"])]);
    let controller = TreeSliverController::new();
    let mut t = Tester::mount(scrolled(
        tree(&source, &controller),
        &ScrollController::new(),
    ));
    t.pump();
    controller.expand(&"A".to_owned()).expect("attached");
    t.settle();
    controller.collapse(&"A".to_owned()).expect("attached");
    t.pump();
    t.pump_for(HALF);
    let halfway = top(&mut t, "B");
    assert!(
        (95.0..=105.0).contains(&halfway),
        "precondition: B halfway up without the policy, at {halfway}"
    );
    t.platform().set_motion(MotionOverride::Reduce);
    t.pump();
    assert_eq!(top(&mut t, "B"), 50.0, "the block that was hiding ended");
    assert_eq!(row_count(&mut t), 2);

    controller.expand(&"A".to_owned()).expect("attached");
    t.pump();
    assert_eq!(
        top(&mut t, "B"),
        150.0,
        "an expansion shows its rows at once"
    );
    controller.collapse(&"A".to_owned()).expect("attached");
    t.pump();
    assert_eq!(
        top(&mut t, "B"),
        50.0,
        "a collapse removes its rows at once"
    );
    assert_eq!(row_count(&mut t), 2);
    t.finish();
}

/// A row of a block that is revealing takes no focus, since the reveal may hide it whole; once
/// the block settles, it does.
#[test]
fn a_row_of_a_block_that_is_revealing_takes_no_focus() {
    let source = Folders::new(&["A", "B"], &[("A", &["A1", "A2"])]);
    let controller = TreeSliverController::new();
    let node = FocusNode::with_debug_label("A2");
    let in_a2 = Rc::clone(&node);
    let tree = TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(50.0), move |row| {
        if row.node == "A2" {
            Focus::new(named(row)).focus_node(Rc::clone(&in_a2)).boxed()
        } else {
            named(row)
        }
    })
    .controller(controller.clone());
    let mut t = Tester::mount(scrolled(tree, &ScrollController::new()));
    t.pump();
    controller.expand(&"A".to_owned()).expect("attached");
    t.pump();
    t.pump_for(Duration::from_millis(15));
    let _outcome = node.request_focus();
    t.pump();
    assert!(!node.has_focus(), "a row of a revealing block");
    t.settle();
    let _outcome = node.request_focus();
    t.pump();
    assert!(node.has_focus(), "the same row once the block settled");
    t.finish();
}

/// Forty roots of 50 px, R0 holding four rows, scrolled to 1,000 with R20 at the top. R0
/// expands and collapses above the viewport: R20 stays at the top at every step of both
/// animations, and the scroll offset follows the block, to 1,200 and back.
#[test]
fn a_toggle_above_the_viewport_keeps_the_top_row_at_the_top_through_its_animation() {
    let roots: Vec<String> = (0..40).map(|index| format!("R{index}")).collect();
    let root_names: Vec<&str> = roots.iter().map(String::as_str).collect();
    let source = Folders::new(&root_names, &[("R0", &["a", "b", "c", "d"])]);
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let mut t = Tester::mount(scrolled(tree(&source, &controller), &scroll));
    t.pump();
    scroll.jump_to(1_000.0).expect("not during a build");
    t.pump();
    assert_eq!(top(&mut t, "R20"), 0.0, "precondition");
    for (expand, settled) in [(true, 1_200.0), (false, 1_000.0)] {
        controller.toggle(&"R0".to_owned()).expect("attached");
        t.pump();
        for step in 0..4 {
            t.pump_for(Duration::from_millis(30));
            let at = top(&mut t, "R20");
            assert!(
                at.abs() < 1e-6,
                "expand {expand}, step {step}: R20 at the top, at {at}"
            );
        }
        let halfway = scroll.pixels();
        assert!(
            (1_000.0..1_200.0).contains(&halfway) && halfway != 1_000.0,
            "expand {expand}: precondition, the block is part-way, the offset at {halfway}"
        );
        t.settle();
        assert_eq!(scroll.pixels(), settled, "expand {expand}: settled");
        assert_eq!(top(&mut t, "R20"), 0.0, "expand {expand}: settled");
    }
    t.finish();
}

/// A tree whose roster is replaced, or whose edits outran the roster's log, keeps the row at
/// the top of the viewport there, found by its node. Eighty roots, each holding one row,
/// scrolled to 3,500 with R70 at the top: another extent rule, of 60 px, lays R70 out at 4,200;
/// and seventy roots above it expanded in one handler, more edits than the log keeps, at 7,000.
#[test]
fn a_new_roster_keeps_the_row_at_the_top_by_its_node() {
    let roots: Vec<String> = (0..80).map(|index| format!("R{index}")).collect();
    let root_names: Vec<&str> = roots.iter().map(String::as_str).collect();
    let kids: Vec<String> = roots.iter().map(|root| format!("{root}/c")).collect();
    let pairs: Vec<(&str, [&str; 1])> = root_names
        .iter()
        .zip(&kids)
        .map(|(root, kid)| (*root, [kid.as_str()]))
        .collect();
    let children: Vec<(&str, &[&str])> = pairs
        .iter()
        .map(|(root, kid)| (*root, kid.as_slice()))
        .collect();
    let source = Folders::new(&root_names, &children);
    let controller = TreeSliverController::new();
    let scroll = ScrollController::new();
    let with = |extent: f64| {
        scrolled(
            TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(extent), named)
                .controller(controller.clone())
                .duration(Duration::ZERO),
            &scroll,
        )
    };
    let mut t = Tester::mount(with(50.0));
    t.pump();
    scroll.jump_to(3_500.0).expect("not during a build");
    t.pump();
    assert_eq!(top(&mut t, "R70"), 0.0, "precondition");

    t.replace_root(with(60.0));
    t.pump();
    assert_eq!(scroll.pixels(), 4_200.0, "another extent rule");
    assert_eq!(top(&mut t, "R70"), 0.0, "another extent rule");

    t.replace_root(with(50.0));
    t.pump();
    assert_eq!(scroll.pixels(), 3_500.0, "precondition: back to 50 px rows");
    for root in &roots[..70] {
        controller.expand(root).expect("attached");
    }
    t.pump();
    assert_eq!(row_count(&mut t), 150, "precondition: seventy rows more");
    assert_eq!(scroll.pixels(), 7_000.0, "more edits than the log keeps");
    assert_eq!(top(&mut t, "R70"), 0.0, "more edits than the log keeps");
    t.finish();
}

/// A `TreeSliver` wrapped in `FocusableSliver` inside a `CustomScrollView` is
/// one Tab stop whose Up/Down arrows move between rows, Right/Left arrows
/// expand and collapse the focused node, and End scrolls to and focuses an
/// unbuilt row.
#[test]
fn a_focusable_tree_sliver_traverses_expands_collapses_and_reaches_unbuilt_rows() {
    use flui_widgets::{Column, FocusableSliver, RawButton, SizedBox, SliverToBoxAdapter};

    let mut roots: Vec<String> = vec!["A".to_owned()];
    roots.extend((0..200).map(|i| format!("R{i}")));
    let root_names: Vec<&str> = roots.iter().map(String::as_str).collect();
    let source = Folders::new(&root_names, &[("A", &["A1", "A2"])]);
    let controller = TreeSliverController::new();
    let tree = TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(40.0), |row| {
        RawButton::new(Text::new(row.node.clone()))
            .on_pressed(|_ctx| {})
            .boxed()
    })
    .controller(controller)
    .duration(Duration::ZERO);

    let view = Column::new((
        SizedBox::new(400.0, 200.0).child(CustomScrollView::new((
            SliverToBoxAdapter::new().child(RawButton::new(Text::new("Header")).on_pressed(|_| {})),
            FocusableSliver::new(tree),
        ))),
        RawButton::new(Text::new("After")).on_pressed(|_| {}),
    ));
    let mut t = Tester::mount(Constrain::tight(Size::new(400.0, 300.0)).child(view));
    t.pump();

    t.press_keys(&["Tab"]);
    t.expect(&find::button("Header"), matcher::focused());
    t.press_keys(&["Tab"]);
    t.expect(&find::button("A"), matcher::focused());

    // Expand A with ArrowRight, move into its child A1, then back up and collapse.
    t.press_keys(&["ArrowRight"]);
    t.expect(&find::button("A1"), matcher::visible());
    t.press_keys(&["ArrowDown"]);
    t.expect(&find::button("A1"), matcher::focused());
    t.press_keys(&["ArrowUp"]);
    t.expect(&find::button("A"), matcher::focused());
    t.press_keys(&["ArrowLeft"]);
    t.expect(&find::button("A1"), matcher::gone());

    // Reach unbuilt last row R199 with End, then Tab exits in one stop to After.
    t.press_keys(&["End"]);
    t.expect(&find::button("R199"), matcher::focused());
    t.press_keys(&["Tab"]);
    t.expect(&find::button("After"), matcher::focused());
    t.finish();
}

/// A focused row takes the bare arrow alone: a chord is a command of the application, as
/// Alt+Left is Back, so it leaves the node as it was and goes on to the shortcuts above.
#[test]
fn a_chord_on_a_focused_tree_row_goes_on_to_the_shortcuts_above() {
    use flui_widgets::{CallbackShortcuts, FocusableSliver, RawButton, SingleActivator};

    let source = Folders::new(&["A", "B"], &[("A", &["A1"])]);
    let tree = TreeSliver::new(source, TreeRowExtent::fixed(40.0), |row| {
        RawButton::new(Text::new(row.node.clone()))
            .on_pressed(|_ctx| {})
            .boxed()
    })
    .controller(TreeSliverController::new())
    .duration(Duration::ZERO);
    let went_back = Rc::new(Cell::new(0));
    let counted = Rc::clone(&went_back);
    let view = CallbackShortcuts::new(CustomScrollView::new((FocusableSliver::new(tree),)))
        .binding(
            SingleActivator::named(flui_platform::input::keyboard::NamedKey::ArrowLeft).alt(),
            move |_ctx| counted.set(counted.get() + 1),
        );
    let mut t = Tester::mount(Constrain::tight(WINDOW).child(view));
    t.press_keys(&["Tab", "ArrowRight"]);
    t.expect(&find::button("A1"), matcher::visible());

    for chord in [
        "Alt+ArrowLeft",
        "Control+ArrowLeft",
        "Meta+ArrowLeft",
        "Shift+ArrowLeft",
    ] {
        t.press_keys(&[chord]);
        t.expect(&find::button("A1"), matcher::visible());
    }
    assert_eq!(went_back.get(), 1, "Alt+Left reached the shortcut above");

    t.press_keys(&["ArrowLeft"]);
    t.expect(&find::button("A1"), matcher::gone());
    t.finish();
}

/// Rebuilding a `TreeSliver` with hundreds of expanded off-screen branches must not clone every
/// expanded node: each visible row already records whether it is expanded in the shared revision.
#[test]
fn rebuilding_a_tree_with_many_expanded_nodes_does_not_clone_offscreen_nodes() {
    #[derive(Debug)]
    struct CountedNode {
        id: u32,
        clones: Rc<Cell<usize>>,
    }

    impl Clone for CountedNode {
        fn clone(&self) -> Self {
            self.clones.set(self.clones.get() + 1);
            Self {
                id: self.id,
                clones: Rc::clone(&self.clones),
            }
        }
    }

    impl PartialEq for CountedNode {
        fn eq(&self, other: &Self) -> bool {
            self.id == other.id
        }
    }
    impl Eq for CountedNode {}

    impl std::hash::Hash for CountedNode {
        fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
            self.id.hash(state);
        }
    }

    struct DeepExpanded {
        branches: u32,
        clones: Rc<Cell<usize>>,
    }

    impl TreeNodeSource for DeepExpanded {
        type Node = CountedNode;

        fn roots(&self) -> Vec<CountedNode> {
            (0..self.branches)
                .map(|id| CountedNode {
                    id,
                    clones: Rc::clone(&self.clones),
                })
                .collect()
        }

        fn children(&self, node: &CountedNode) -> Vec<CountedNode> {
            if node.id < self.branches {
                vec![CountedNode {
                    id: 1000 + node.id,
                    clones: Rc::clone(&self.clones),
                }]
            } else {
                Vec::new()
            }
        }

        fn has_children(&self, node: &CountedNode) -> bool {
            node.id < self.branches
        }

        fn is_initially_expanded(&self, node: &CountedNode) -> bool {
            node.id < self.branches
        }
    }

    let rebuild_clones_for = |branches: u32| {
        let clones = Rc::new(Cell::new(0));
        let source = Rc::new(DeepExpanded {
            branches,
            clones: Rc::clone(&clones),
        });
        let scroll = ScrollController::new();
        let app = |current: u32| {
            scrolled(
                TreeSliver::new(Rc::clone(&source), TreeRowExtent::fixed(40.0), move |row| {
                    Text::new(format!("{}:{}:{current}", row.node.id, row.is_expanded)).boxed()
                })
                .duration(Duration::ZERO),
                &scroll,
            )
        };
        let mut t = Tester::mount(app(0));
        t.pump();

        clones.set(0);
        t.replace_root(app(1));
        t.pump();
        let count = clones.get();
        t.finish();
        count
    };

    let clones_50 = rebuild_clones_for(50);
    let clones_200 = rebuild_clones_for(200);
    assert_eq!(
        clones_50, clones_200,
        "rebuild clone count must scale with the visible viewport, not expanded branch count"
    );
    assert!(
        clones_200 <= 40,
        "rebuilding a tree of 200 expanded branches cloned {clones_200} nodes instead of only visible rows"
    );
}
