//! A mounted app's element, render and layer trees read as typed snapshots (ADR-0242): the
//! trees link to each other, budgets cut a read with counts of what was left out, and an id
//! from before a removal is gone.

use core::num::NonZeroU32;

use flui_foundation::inspect::{
    Change, DiffOptions, Inspect, Link, OwnedValue, SceneLayer, SnapshotError, SnapshotNode,
    SnapshotQuery, Variant, diff,
};
use flui_testing::scenario::{SnapshotTree, TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_widgets::{Center, Column, RawButton, SizedBox, Text};

#[derive(Clone, StatefulView)]
struct CounterView;

struct CounterState {
    count: Signal<usize>,
}

impl StatefulView for CounterView {
    type State = CounterState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        CounterState {
            count: ctx.signal(0),
        }
    }
}

impl ViewState<CounterView> for CounterState {
    fn build(&self, _view: &CounterView, ctx: &dyn BuildContext) -> impl IntoView {
        let count = self.count;
        Center::new().child(Column::new((
            Text::new(count.get(ctx).to_string()),
            SizedBox::height(16.0),
            RawButton::new(Text::new("Increment"))
                .on_pressed(move |ctx| count.update(ctx, |n| *n += 1)),
        )))
    }
}

/// A view that describes its configuration through `View::inspect`, which the view derive
/// fills from the type's own `Inspect`.
#[derive(Clone, StatelessView, Inspect)]
#[view(inspect)]
struct Labelled {
    label: &'static str,
}

impl StatelessView for Labelled {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.label)
    }
}

fn counter() -> Tester {
    Tester::mount_in(CounterView, TestWindow::new(WindowSpec::new(400, 300)))
}

fn everything() -> SnapshotQuery {
    SnapshotQuery::default()
}

fn from(link: Link) -> SnapshotQuery {
    SnapshotQuery {
        root: Some(link.into()),
        ..SnapshotQuery::default()
    }
}

/// The `tree` of the window under test that `query` asks for.
fn read(
    app: &mut Tester,
    tree: SnapshotTree,
    query: SnapshotQuery,
) -> Result<SnapshotNode, SnapshotError> {
    app.platform().snapshot(tree, query)
}

/// The node itself, then its descendants in pre-order.
fn subtree(node: &SnapshotNode) -> Vec<&SnapshotNode> {
    let mut nodes = vec![node];
    let mut at = 0;
    while let Some(next) = nodes.get(at) {
        nodes.extend(next.children.iter());
        at += 1;
    }
    nodes
}

/// Every element the counter mounted links to a render object of the render tree, and the
/// button's render objects link to the semantics node that announces it.
///
/// Fails when the element tree reports no render links, when the render tree reports no
/// semantics links, or when either names a node the other tree does not hold.
#[test]
fn a_counters_elements_link_to_render_objects_that_link_to_semantics() {
    let mut app = counter();
    let elements =
        read(&mut app, SnapshotTree::Elements, everything()).expect("the app is mounted");
    let render = read(&mut app, SnapshotTree::Render, everything()).expect("the app is laid out");

    let view = elements
        .find_by_kind("CounterView")
        .unique()
        .expect("one counter");
    assert_eq!(view.fact_as::<&str>("element"), Ok("StatefulElement"));
    assert_eq!(
        view.fact_as::<Variant<'_>>("lifecycle").map(|it| it.name),
        Ok("Active")
    );

    let linked: Vec<_> = subtree(view)
        .into_iter()
        .filter_map(|node| node.links.render)
        .collect();
    assert!(
        linked.len() >= 3,
        "the paragraphs, the box and the button's render objects: {linked:?}"
    );
    for id in &linked {
        let node = render
            .find_by_link(Link::Render(*id))
            .unwrap_or_else(|| panic!("element links r{id:?}, which the render tree holds"));
        assert_eq!(node.links.render, Some(*id));
    }

    let button = elements
        .find_by_kind("RawButton")
        .unique()
        .expect("one button");
    let button_render = subtree(button)
        .into_iter()
        .find_map(|node| node.links.render)
        .expect("the button's subtree owns a render object");
    let announced = subtree(
        render
            .find_by_link(Link::Render(button_render))
            .expect("the button's render object is in the render tree"),
    )
    .into_iter()
    .find_map(|node| node.links.semantics)
    .expect("the button's render objects contribute a semantics node");
    let label = app.platform().pipeline_owner().with(|owner| {
        owner
            .semantics_owner()
            .expect("semantics is enabled")
            .get(announced)
            .and_then(|node| node.label().map(str::to_owned))
    });
    assert_eq!(label.as_deref(), Some("Increment"));
    app.finish();
}

/// Render facts are typed: protocol, size and offset read back as values, and the rect is the
/// laid-out box in the parent's coordinates.
#[test]
fn render_facts_read_back_typed() {
    let mut app = counter();
    let render = read(&mut app, SnapshotTree::Render, everything()).expect("laid out");
    let paragraph = render
        .iter()
        .find(|node| node.kind == "RenderParagraph")
        .expect("a paragraph");
    let size = paragraph
        .fact_as::<flui_foundation::geometry::Size>("size")
        .expect("a laid-out box has a size");
    assert!(size.width > 0.0 && size.height > 0.0, "{size:?}");
    let rect = paragraph.rect.expect("a laid-out box has a rect");
    assert_eq!((rect.width(), rect.height()), (size.width, size.height));
    assert!(
        paragraph.get::<&str>("text").is_ok(),
        "the render object's own fields are typed, apart from the facts"
    );
    app.finish();
}

/// A view's own `View::inspect` fields follow the element's facts, and its kind is the view's
/// type name without its path.
#[test]
fn a_views_inspect_fields_follow_the_element_facts() {
    let mut app = Tester::mount(Labelled { label: "hello" });
    let elements = read(&mut app, SnapshotTree::Elements, everything()).expect("mounted");
    let labelled = elements
        .find_by_kind("Labelled")
        .unique()
        .expect("one view");
    assert_eq!(labelled.get::<&str>("label"), Ok("hello"));
    let facts: Vec<_> = labelled.facts.iter().map(|fact| fact.name).collect();
    assert_eq!(
        facts.first(),
        Some(&"element"),
        "the tree's facts: {facts:?}"
    );
    let fields: Vec<_> = labelled.fields.iter().map(|field| field.name).collect();
    assert_eq!(fields, ["label"], "the view's own fields alone");
    let outline = labelled.to_string();
    let line = outline.lines().next().unwrap_or_default();
    assert!(
        line.starts_with("Labelled v")
            && line.contains("element=")
            && line.ends_with("label=\"hello\""),
        "facts, then the view's fields: {line}"
    );
    app.finish();
}

/// A view whose configuration names its fields as the element tree's facts.
#[derive(Clone, StatelessView, Inspect)]
#[view(inspect)]
struct Draft {
    lifecycle: &'static str,
    dirty: bool,
}

impl StatelessView for Draft {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        Text::new(self.lifecycle)
    }
}

/// A view's field named as one of the element's facts reads as the view's value, the fact reads
/// through its own accessor, and a diff pairs each with its own kind: an unchanged configuration
/// is no change, and a changed one is a field change, not a fact's.
///
/// Fails when the snapshot keeps facts and fields in one list: `get` then answers the fact, and
/// the diff compares the view's `lifecycle` with the element's.
#[test]
fn a_views_field_named_as_an_element_fact_reads_and_diffs_as_its_own() {
    let mut app = Tester::mount(Draft {
        lifecycle: "draft",
        dirty: true,
    });
    let before = read(&mut app, SnapshotTree::Elements, everything()).expect("mounted");
    let draft = before.find_by_kind("Draft").unique().expect("one view");
    assert_eq!(draft.get::<&str>("lifecycle"), Ok("draft"));
    assert_eq!(draft.get::<bool>("dirty"), Ok(true));
    assert_eq!(
        draft.fact_as::<Variant<'_>>("lifecycle").map(|it| it.name),
        Ok("Active")
    );
    assert_eq!(draft.fact_as::<bool>("dirty"), Ok(false));

    let again = read(&mut app, SnapshotTree::Elements, everything()).expect("mounted");
    assert_eq!(
        diff(&before, &again, DiffOptions::exact()),
        vec![],
        "the same tree read twice has no changes"
    );

    app.replace_root(Draft {
        lifecycle: "published",
        dirty: true,
    });
    app.pump();
    let after = read(&mut app, SnapshotTree::Elements, everything()).expect("mounted");
    let named: Vec<_> = diff(&before, &after, DiffOptions::exact())
        .into_iter()
        .filter(|change| {
            matches!(
                change,
                Change::Field {
                    name: "lifecycle" | "dirty",
                    ..
                } | Change::Fact {
                    name: "lifecycle" | "dirty",
                    ..
                }
            )
        })
        .collect();
    assert!(
        matches!(
            named.as_slice(),
            [Change::Field {
                name: "lifecycle",
                from: Some(OwnedValue::Str(from)),
                to: Some(OwnedValue::Str(to)),
                ..
            }] if from == "draft" && to == "published"
        ),
        "the view's lifecycle changed, the element's did not: {named:#?}"
    );
    app.finish();
}

/// Depth and node budgets cut every tree, and each cut node counts the children it left out.
///
/// Fails when a tree ignores the budget or drops the count.
#[test]
fn budgets_truncate_every_tree_with_omitted_children_counts() {
    let mut app = counter();
    let trees = [
        ("elements", SnapshotTree::Elements),
        ("render", SnapshotTree::Render),
        ("layers", SnapshotTree::Layers),
    ];
    for (name, tree) in trees {
        let whole =
            read(&mut app, tree, everything()).unwrap_or_else(|error| panic!("{name}: {error}"));
        let total = whole.iter().count();
        assert!(total > 1, "{name}: the app draws more than one node");
        assert!(
            whole.iter().all(|node| node.omitted_children == 0),
            "{name}: an unbudgeted read leaves nothing out"
        );

        let one = read(
            &mut app,
            tree,
            SnapshotQuery {
                max_nodes: Some(NonZeroU32::MIN),
                ..everything()
            },
        )
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert!(
            one.children.is_empty(),
            "{name}: one node is the root alone"
        );
        assert_eq!(
            one.omitted_children as usize,
            whole.children.len(),
            "{name}: the root counts every child it left out"
        );

        let shallow = read(
            &mut app,
            tree,
            SnapshotQuery {
                max_depth: Some(0),
                ..everything()
            },
        )
        .unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(
            shallow.iter().count(),
            1,
            "{name}: depth 0 is the root alone"
        );
        assert_eq!(shallow.omitted_children as usize, whole.children.len());
    }
    app.finish();
}

/// A read that starts at an element or render object removed since answers `gone`, even
/// when a newer node now holds its slot.
///
/// Fails when a removed node reads as empty, as the root, or as whatever holds its slot now.
#[test]
fn an_id_from_before_a_removal_is_gone() {
    let mut app = counter();
    let elements = read(&mut app, SnapshotTree::Elements, everything()).expect("mounted");
    let view = elements
        .find_by_kind("CounterView")
        .unique()
        .expect("one counter");
    let element = view.id.link();
    let render = subtree(view)
        .into_iter()
        .find_map(|node| node.links.render)
        .map(Link::Render)
        .expect("the counter owns render objects");
    assert!(read(&mut app, SnapshotTree::Elements, from(element)).is_ok());
    assert!(read(&mut app, SnapshotTree::Render, from(render)).is_ok());

    app.replace_root(Labelled { label: "replaced" });
    app.pump();

    let Link::Element(old) = element else {
        unreachable!("an element tree names elements")
    };
    let after = read(&mut app, SnapshotTree::Elements, everything()).expect("mounted");
    assert!(
        after.iter().any(|node| matches!(
            node.id.link(),
            Link::Element(id) if id.slot() == old.slot() && id != old
        )),
        "the replacement reuses the counter's slot, so only the count tells them apart"
    );

    assert_eq!(
        read(&mut app, SnapshotTree::Elements, from(element)),
        Err(SnapshotError::Gone(element.into()))
    );
    assert_eq!(
        read(&mut app, SnapshotTree::Render, from(render)),
        Err(SnapshotError::Gone(render.into()))
    );
    app.finish();
}

/// A layer id names its boundary for as long as the boundary stays in the scene: a frame that
/// changes nothing reads every id back, and a repaint keeps the root's. An id of another
/// generation, another scene owner, or an entry past the boundary's content names nothing.
///
/// Fails when the layers are flattened afresh each frame, which mints new ids, or when a kept id
/// is resolved by its slot alone.
#[test]
fn a_layer_id_names_its_boundary_while_it_stays() {
    let mut app = counter();
    let layers = read(&mut app, SnapshotTree::Layers, everything()).expect("painted");
    let ids: Vec<Link> = layers.iter().map(|node| node.id.link()).collect();
    assert!(ids.len() > 1, "a counter paints more than its root");

    app.pump();
    let idle = read(&mut app, SnapshotTree::Layers, everything()).expect("painted");
    assert_eq!(
        idle.iter().map(|node| node.id.link()).collect::<Vec<_>>(),
        ids,
        "a frame that changes nothing keeps every id"
    );

    app.replace_root(Labelled { label: "replaced" });
    app.pump();
    let root = layers.id.link();
    let after = read(&mut app, SnapshotTree::Layers, everything()).expect("painted");
    assert_eq!(after.id.link(), root, "the scene's root boundary stays");
    assert!(read(&mut app, SnapshotTree::Layers, from(root)).is_ok());

    let Link::Layer(node) = root else {
        unreachable!("a scene names layers")
    };
    let later = node
        .generation
        .next()
        .expect("a fixture generation has a successor");
    let other_scene = node.scene.checked_add(1).expect("a fixture lineage fits");
    for stale in [
        SceneLayer {
            generation: later,
            ..node
        },
        SceneLayer {
            scene: other_scene,
            ..node
        },
        SceneLayer {
            entry: Some(u32::MAX),
            ..node
        },
    ] {
        let stale = Link::Layer(stale);
        assert_eq!(
            read(&mut app, SnapshotTree::Layers, from(stale)),
            Err(SnapshotError::Gone(stale.into())),
            "{stale}"
        );
    }
    app.finish();
}

/// The rows of a lazy list are read in the order of their keys, whatever order they were mounted
/// in: rows 2, 0 and 1 come back as 0, 1 and 2.
///
/// Fails under an order by tree slot, which every row of a lazy host shares, or by element id.
#[test]
fn rows_of_a_lazy_list_are_read_in_key_order() {
    use flui_view::testing::lazy_window::{LazyWindow, lazy_window};
    use flui_widgets::CustomScrollView;

    let page = |window: LazyWindow| {
        let row = std::rc::Rc::new(|_| Some(SizedBox::new(10.0, 1.0).into_view().boxed()));
        CustomScrollView::new(vec![lazy_window(window, 3, row).boxed()])
    };
    let rows = |app: &mut Tester| -> Vec<Link> {
        let tree = read(app, SnapshotTree::Elements, everything()).expect("mounted");
        let list = tree
            .iter()
            .find(|node| node.kind.starts_with("SliverMultiBoxAdaptor"))
            .expect("one lazy list");
        list.children.iter().map(|row| row.id.link()).collect()
    };
    let mut app = Tester::mount(page(LazyWindow::new(2..3)));
    let [last] = rows(&mut app)[..] else {
        panic!("one row is mounted")
    };
    app.replace_root(page(LazyWindow::new(0..1).keeping(2)));
    app.pump();
    let [first, kept] = rows(&mut app)[..] else {
        panic!("two rows are mounted")
    };
    assert_eq!(kept, last);

    app.replace_root(page(LazyWindow::new(0..3)));
    app.pump();
    let [zeroth, middle, second] = rows(&mut app)[..] else {
        panic!("three rows are mounted")
    };
    assert_eq!([zeroth, second], [first, last]);
    assert!(![first, last].contains(&middle), "the row mounted last");
    app.finish();
}
