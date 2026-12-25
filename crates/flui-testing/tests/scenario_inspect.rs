//! A window's widget and render trees as an agent inspects them through a scenario (ADR-0242): a
//! list's rows are among the widgets, each render object is some widget's, and a render object says
//! where the window shows it.

use std::collections::BTreeSet;
use std::time::Duration;

use flui_animation::curves;
use flui_foundation::geometry::{Matrix4, Size};
use flui_foundation::inspect::Inspect;
use flui_objects::TranslationFraction;
use flui_painting::styling::Color;
use flui_protocol::geometry::LogicalRect;
use flui_protocol::inspect::{
    InspectHandle, InspectLevel, InspectNode, InspectReading, InspectShown, InspectValue,
};
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::delegates::{FlowDelegate, FlowPaintingContext};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_widgets::{
    AnimatedOpacity, AnimatedSlide, ColoredBox, Flow, ListView, MotionBuilder, Offstage, Opacity,
    Positioned, ScrollController, ScrollView as _, SizedBox, Stack, Transform,
};

/// How high a row is.
const ROW: f64 = 40.0;

/// A row of a list, which its node names by its index.
#[derive(Clone, StatelessView, Inspect)]
#[view(inspect)]
struct Line {
    index: usize,
}

impl StatelessView for Line {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::height(ROW)
    }
}

/// A box of a size, which its node names by `name`.
#[derive(Clone, StatelessView, Inspect)]
#[view(inspect)]
struct Named {
    name: &'static str,
    width: f64,
    height: f64,
}

impl StatelessView for Named {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        ColoredBox::new(Color::RED).child(SizedBox::new(self.width, self.height))
    }
}

fn named(name: &'static str, width: f64, height: f64) -> Named {
    Named {
        name,
        width,
        height,
    }
}

fn window(width: u32, height: u32) -> TestWindow {
    TestWindow::new(WindowSpec::new(width, height))
}

/// The value of `node`'s field `name`.
fn field<'a>(node: &'a InspectNode, name: &str) -> Option<&'a InspectValue> {
    node.fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| &field.value)
}

/// The rows of `widgets`, by index, with the kind of what holds each.
fn lines(widgets: &InspectReading) -> Vec<(u64, String)> {
    let mut open: Vec<&InspectNode> = Vec::new();
    let mut found = Vec::new();
    for place in &widgets.nodes {
        let node = place.node();
        open.truncate(place.depth());
        if node.kind == "Line" {
            let Some(&InspectValue::Uint(index)) = field(node, "index") else {
                panic!("a row names its index: {node:?}");
            };
            let holder = open.last().expect("a row is below a list");
            found.push((index, holder.kind.clone()));
        }
        open.push(node);
    }
    found
}

/// The render objects of the window no widget is said to have made.
fn unclaimed(t: &mut Tester) -> BTreeSet<InspectHandle> {
    let mut left = t
        .inspect_render_tree(InspectLevel::Summary)
        .nodes
        .iter()
        .map(|node| node.id.clone())
        .collect::<BTreeSet<_>>();
    for widget in &t.inspect_widget_tree(InspectLevel::Summary).nodes {
        for link in &widget.links {
            left.remove(link);
        }
    }
    left
}

/// The rows a list built are widgets below its sliver, in the order of the list, as far as it is
/// scrolled, and no render object is without the widget that made it.
///
/// Fails when the walk over the elements leaves out what a lazy host keeps apart: the tree then
/// ends at the sliver.
#[test]
fn a_lists_rows_are_in_the_widget_tree() {
    let scroll = ScrollController::new();
    let list = ListView::builder(1000, ROW, |index| Some(Line { index }.boxed()))
        .controller(scroll.clone());
    let mut t = Tester::mount_in(list, window(300, 200));

    let rows = lines(&t.inspect_widget_tree(InspectLevel::Summary));
    let shown = (0..5).map(|index| (index, "RepaintBoundary".to_owned()));
    assert!(
        rows.iter().take(5).cloned().eq(shown) && rows.len() < 20,
        "the window shows five rows from the first: {rows:?}"
    );
    assert_eq!(unclaimed(&mut t), BTreeSet::new());

    scroll.jump_to(100.0 * ROW).expect("the list is mounted");
    t.pump();
    let rows = lines(&t.inspect_widget_tree(InspectLevel::Summary));
    let indices = rows.iter().map(|&(index, _)| index).collect::<Vec<_>>();
    assert!(
        (100..105).all(|index| indices.contains(&index)) && !indices.contains(&0),
        "the window shows the rows from the hundredth: {indices:?}"
    );
    assert!(indices.is_sorted(), "in the list's order: {indices:?}");
    assert_eq!(unclaimed(&mut t), BTreeSet::new());
}

/// Where the window shows the render object of the box `name`; none when it draws none of it.
fn shown(t: &mut Tester, name: &str) -> Option<InspectShown> {
    let widgets = t.inspect_widget_tree(InspectLevel::Summary);
    let box_of = widgets
        .nodes
        .iter()
        .skip_while(|node| field(node, "name") != Some(&InspectValue::Str(name.to_owned())))
        .find_map(|node| node.node().links.first())
        .unwrap_or_else(|| panic!("`{name}` has a render object"));
    t.inspect_render_tree(InspectLevel::Summary)
        .nodes
        .iter()
        .find(|node| node.id == *box_of)
        .unwrap_or_else(|| panic!("the render tree holds {box_of}"))
        .shown
}

/// A render object says where the window shows it: under the transforms, the clip and the opacity
/// above it, and in the order it is painted in. One the last frame left out says nothing.
///
/// Fails when the place is the object's own rectangle in its parent, when what the window's edge
/// cuts away counts as visible, or when an offstage object has a place.
#[test]
fn a_render_object_says_where_the_window_shows_it() {
    let at = |left: f64, top: f64, child: BoxedView| Positioned::new(child).left(left).top(top);
    let mut t = Tester::mount_in(
        Stack::new((
            at(10.0, 20.0, named("plain", 30.0, 40.0).boxed()),
            at(
                100.0,
                100.0,
                Transform::scale(2.0, 2.0)
                    .child(named("scaled", 20.0, 10.0))
                    .boxed(),
            ),
            at(380.0, 50.0, named("cut", 40.0, 10.0).boxed()),
            at(500.0, 50.0, named("outside", 40.0, 10.0).boxed()),
            Offstage::new().child(named("offstage", 40.0, 10.0)),
            Opacity::new(0.5).child(Opacity::new(0.5).child(named("faded", 40.0, 10.0))),
        )),
        window(400, 300),
    );

    let place = |t: &mut Tester, name| {
        let shown = shown(t, name).unwrap_or_else(|| panic!("the window draws `{name}`"));
        (shown.rect, shown.visible, shown.opacity)
    };
    let rect = LogicalRect::new;
    let plain = rect(10.0, 20.0, 30.0, 40.0);
    assert_eq!(place(&mut t, "plain"), (plain, Some(plain), 1.0));
    let scaled = rect(90.0, 95.0, 40.0, 20.0);
    assert_eq!(place(&mut t, "scaled"), (scaled, Some(scaled), 1.0));
    assert_eq!(
        place(&mut t, "cut"),
        (
            rect(380.0, 50.0, 40.0, 10.0),
            Some(rect(380.0, 50.0, 20.0, 10.0)),
            1.0
        )
    );
    assert_eq!(
        place(&mut t, "outside"),
        (rect(500.0, 50.0, 40.0, 10.0), None, 1.0)
    );
    assert_eq!(place(&mut t, "faded").2, 0.25);
    assert_eq!(shown(&mut t, "offstage"), None);

    let order = ["plain", "scaled", "cut", "faded"]
        .map(|name| shown(&mut t, name).expect("the window draws it").order);
    assert!(
        order.is_sorted_by(|under, over| under < over),
        "in the order of the stack: {order:?}"
    );
}

/// A box a motion track moves or fades is read where the window shows it, not where it will rest.
///
/// Fails when the inspector reads the places of the tree at `TrackTime::REST`.
#[test]
fn a_box_on_a_motion_track_is_read_on_its_way() {
    const HALF: Duration = Duration::from_millis(150);
    let view = |value: f64| {
        AnimatedSlide::new(TranslationFraction::new(value, 0.0))
            .duration(HALF * 2)
            .curve(curves::LINEAR)
            .child(
                AnimatedOpacity::new(1.0 - 0.8 * value)
                    .duration(HALF * 2)
                    .curve(curves::LINEAR)
                    .child(named("moving", 100.0, 20.0)),
            )
    };
    let mut t = Tester::mount_in(view(0.0), window(400, 300));
    let start = shown(&mut t, "moving").expect("the window draws it");
    t.replace_root(view(1.0));
    t.pump_for(HALF);
    let half = shown(&mut t, "moving").expect("the window draws it");
    let share = (half.rect.x - start.rect.x) / start.rect.width;
    assert!((share - 0.5).abs() < 0.12, "half the way: {half:?}");
    assert!(
        (half.opacity - (1.0 - 0.8 * share)).abs() < 1e-3,
        "{half:?}"
    );
    assert_eq!(
        t.frame().report().pipeline.frames_produced,
        0,
        "both runs are tracks"
    );
}

/// Draws its children from the last to the first, all in one place.
#[derive(Debug)]
struct FirstOnTop;

impl FlowDelegate for FirstOnTop {
    fn size(&self, constraints: BoxConstraints) -> Size {
        constraints.biggest()
    }

    fn constraints_for_child(&self, _index: usize, constraints: BoxConstraints) -> BoxConstraints {
        constraints.loosen()
    }

    fn paint_children(&self, context: &mut FlowPaintingContext<'_, '_>) {
        for index in (0..context.child_count()).rev() {
            context.paint_child(index, Matrix4::IDENTITY);
        }
    }

    fn should_relayout(&self, _old: &dyn FlowDelegate) -> bool {
        false
    }

    fn should_repaint(&self, _old: &dyn FlowDelegate) -> bool {
        false
    }
}

/// The order is the one the parent painted its children in, not the one it holds them in.
#[test]
fn what_is_painted_later_has_the_later_place() {
    let mut t = Tester::mount(Flow::new(
        FirstOnTop,
        (named("first", 20.0, 20.0), named("second", 20.0, 20.0)),
    ));
    let mut order = |name| shown(&mut t, name).expect("the window draws it").order;
    let (first, second) = (order("first"), order("second"));
    assert!(first > second, "the first lies on top: {first}, {second}");
}

/// A node links to its counterparts in the other trees and not to itself.
#[test]
fn a_node_does_not_link_to_itself() {
    let mut t = Tester::mount(named("one", 10.0, 10.0));
    for reading in [
        t.inspect_widget_tree(InspectLevel::Summary),
        t.inspect_render_tree(InspectLevel::Summary),
    ] {
        for node in &reading.nodes {
            assert!(!node.links.contains(&node.id), "{node:?}");
        }
    }
}

/// A widget names the module its view is written in, so a reader tells the application's own from
/// the framework's.
#[test]
fn a_widget_names_the_module_of_its_view() {
    let mut t = Tester::mount(named("one", 10.0, 10.0));
    let widgets = t.inspect_widget_tree(InspectLevel::Detail);
    let module_of = |kind: &str| {
        let node = widgets
            .nodes
            .iter()
            .find(|node| node.kind == kind)
            .unwrap_or_else(|| panic!("a `{kind}`"));
        match field(node.node(), "module") {
            Some(InspectValue::Str(module)) => module.clone(),
            other => panic!("`{kind}` names its module: {other:?}"),
        }
    };
    assert_eq!(module_of("Named"), module_path!());
    assert!(module_of("ColoredBox").starts_with("flui_widgets::"));
}
