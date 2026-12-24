//! Trees nested deeper than a reader of JSON follows are read over the connection, which goes on.

use flui_driver::protocol::client::Connection;
use flui_driver::protocol::inspect::{InspectParams, InspectReading};
use flui_driver::protocol::method::{InspectRenderTree, InspectWidgetTree, WindowSnapshot};
use flui_driver::protocol::tree::{Place, ReadParams};
use flui_driver::{Driver, Launch};
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{Padding, Semantics, Text};

/// How many groups stand within one another: past `serde_json`'s 128 levels, an element taking two.
const GROUPS: usize = 100;

/// A text inside [`GROUPS`] groups, each padded and named by its place.
#[derive(Clone, StatelessView)]
struct Nested;

impl StatelessView for Nested {
    fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
        (0..GROUPS)
            .rev()
            .fold(Text::new("innermost").boxed(), |inner: BoxedView, place| {
                Semantics::new()
                    .container(true)
                    .label(format!("group {place}"))
                    .child(Padding::all(0.5).child(inner))
                    .boxed()
            })
    }
}

fn nested() -> Driver {
    Driver::launch(Launch::headless(|| Nested).name("nested")).expect("the headless app starts")
}

/// The widget and the render tree of an app are read whole however deep they go.
#[test]
fn an_inspected_tree_is_read_to_its_last_level() {
    let mut driver = nested();
    let window = driver.main_window().expect("a window").id();
    let params = InspectParams::new(window);
    let widgets = driver
        .call::<InspectWidgetTree>(params.clone())
        .expect("the widget tree");
    let render = driver
        .call::<InspectRenderTree>(params)
        .expect("the render tree");
    for (tree, reading) in [("widget", widgets), ("render", render)] {
        let InspectReading {
            nodes, truncated, ..
        } = reading;
        assert!(!truncated, "{tree}");
        let deepest = nodes.iter().map(Place::depth).max();
        assert!(deepest > Some(2 * GROUPS), "{tree}: {deepest:?}");
    }
}

/// A window is read whole by one answer however deep its elements stand, and each says how deep.
#[test]
fn a_window_is_read_to_its_last_level() {
    let mut driver = nested();
    let mut window = driver.main_window().expect("a window");
    let id = window.id();
    let read = window.read().expect("the window");
    let asked = Connection::call::<WindowSnapshot>(&mut driver, ReadParams::new(id))
        .expect("the window over the connection");
    let mut every: Vec<String> = (0..GROUPS).map(|place| format!("group {place}")).collect();
    // The text is read with the group it stands in.
    every[GROUPS - 1] += " innermost";
    for tree in [read, asked] {
        let groups: Vec<_> = tree
            .nodes
            .iter()
            .filter(|node| {
                node.name
                    .as_ref()
                    .is_some_and(|name| name.starts_with("group "))
            })
            .collect();
        let names: Vec<_> = groups.iter().filter_map(|node| node.name.clone()).collect();
        assert_eq!(names, every);
        for [outer, inner] in groups.array_windows() {
            assert!(outer.children().any(|child| child.id == inner.id));
        }
        assert!(!tree.truncated);
    }
}
