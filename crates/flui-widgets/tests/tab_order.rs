//! Tab visits the controls in the order the screen is read (ADR-0575): as they are declared, with
//! `Semantics::reading_rank` for one that is read elsewhere, and never by where they are drawn.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Axis, Size};
use flui_objects::VerticalDirection;
use flui_painting::typography::TextSpan;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_testing::scenario::tree::nodes_below_window;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Column, Directionality, InlineContentBuilder, ListBody, ListView, OverflowBar, Positioned,
    RawButton, Row, ScrollController, ScrollView as _, Semantics, SingleChildScrollView, SizedBox,
    Stack, Text, Wrap,
};

use crate::common::{lay_out, loose};

fn button(name: &'static str) -> RawButton {
    RawButton::new(Text::new(name)).on_pressed(|_ctx| {})
}

fn window(content: impl IntoView) -> Constrain {
    Constrain::loose(Size::new(700.0, 400.0)).child(content)
}

/// The names the focus comes to over `count` presses of `chord`.
fn visited(t: &mut Tester, chord: &str, count: usize) -> Vec<String> {
    (0..count)
        .map(|_| {
            t.press_keys(&[chord]);
            let tree = t.snapshot();
            nodes_below_window(&tree)
                .into_iter()
                .find(|node| node.focused)
                .and_then(|node| node.name.clone())
                .expect("Tab lands on a named control")
        })
        .collect()
}

/// `name` drawn at `(left, top)` of a stack.
fn at(left: f64, top: f64, content: impl IntoView) -> BoxedView {
    Positioned::new(content).left(left).top(top).boxed()
}

/// Each case would read otherwise by rows of rectangles, the order before ADR-0575.
#[test]
fn tab_goes_by_declaration_and_rank_wherever_the_controls_are_drawn() {
    let cases: [(&str, BoxedView, [&str; 4]); 5] = [
        (
            "drawn against their declaration",
            Stack::new(vec![
                at(0.0, 200.0, button("a")),
                at(200.0, 0.0, button("b")),
                at(0.0, 0.0, button("c")),
                at(0.0, 100.0, button("d")),
            ])
            .boxed(),
            ["a", "b", "c", "d"],
        ),
        (
            "declared last and read first",
            Stack::new(vec![
                at(0.0, 0.0, button("body")),
                at(0.0, 100.0, button("more body")),
                at(0.0, 200.0, button("last")),
                at(
                    0.0,
                    300.0,
                    Semantics::new().reading_rank(-1).child(button("bar")),
                ),
            ])
            .boxed(),
            ["bar", "body", "more body", "last"],
        ),
        (
            "a rank stays inside its parent",
            Column::new((
                button("outer"),
                Column::new((
                    button("inner"),
                    Semantics::new().reading_rank(-9).child(button("ranked")),
                )),
                button("end"),
            ))
            .boxed(),
            ["outer", "ranked", "inner", "end"],
        ),
        (
            "columns side by side",
            Row::new((
                Column::new((button("a"), button("b"))),
                Column::new((button("c"), button("d"))),
            ))
            .boxed(),
            ["a", "b", "c", "d"],
        ),
        (
            "a right-to-left row in a left-to-right page",
            Column::new((
                button("above"),
                Directionality::new(
                    TextDirection::Rtl,
                    Row::new((button("right"), button("middle"), button("left"))),
                ),
            ))
            .boxed(),
            ["above", "right", "middle", "left"],
        ),
    ];
    for (case, content, order) in cases {
        let mut t = Tester::mount(window(content));
        assert_eq!(visited(&mut t, "Tab", 5)[..4], order, "{case}");
        let mut back = visited(&mut t, "Shift+Tab", 4);
        back.reverse();
        // The fifth Tab wrapped to the first, so going back starts at the last.
        assert_eq!(back, order, "{case}, backwards");
        t.finish();
    }
}

/// Fails against an order by attachment: a moved child keeps its focus node, which stays where it
/// was attached.
#[test]
fn a_reorder_of_keyed_children_reorders_tab() {
    #[derive(Clone, StatelessView)]
    struct Entry {
        #[view(key)]
        key: flui_foundation::ValueKey<&'static str>,
    }
    impl StatelessView for Entry {
        fn build(&self, _ctx: &dyn BuildContext) -> impl IntoView {
            button(self.key.value())
        }
    }
    let list = |names: [&'static str; 3]| {
        window(Column::new(
            names
                .map(|name| Entry {
                    key: flui_foundation::ValueKey::new(name),
                })
                .to_vec(),
        ))
    };
    let mut t = Tester::mount(list(["a", "b", "c"]));
    assert_eq!(visited(&mut t, "Tab", 3), ["a", "b", "c"]);
    t.replace_root(list(["c", "b", "a"]));
    assert_eq!(
        visited(&mut t, "Tab", 3),
        ["b", "a", "c"],
        "from c, now first"
    );
    t.finish();
}

/// Rows scrolled off above what stands over the list are not visited before it.
#[test]
fn scrolling_does_not_change_where_tab_goes_next() {
    let names = ["row 0", "row 1", "row 2", "row 3", "row 4", "row 5"];
    let controller = ScrollController::new();
    let list = ListView::builder(names.len(), 40.0, move |index| {
        names.get(index).map(|&name| button(name).boxed())
    })
    .controller(controller.clone());
    let mut t = Tester::mount(window(Column::new((
        button("above"),
        SizedBox::new(200.0, 100.0).child(list),
    ))));
    controller.jump_to(60.0).expect("no build is running");
    t.pump();
    assert_eq!(visited(&mut t, "Tab", 2), ["above", "row 0"]);
    t.finish();
}

/// Fails against a place for a link that says nothing of the children beside it.
#[test]
fn a_link_is_visited_between_the_widgets_of_its_text() {
    let mut content = InlineContentBuilder::new();
    content
        .widget(button("first button"))
        .text(" and ")
        .span(TextSpan::new("one").with_link("app://one"))
        .text(" or ")
        .span(TextSpan::new("two").with_link("app://two"))
        .text(" then ")
        .widget(button("last button"));
    let mut t = Tester::mount(window(
        Text::rich(content.build()).on_link(|_ctx, _link| {}),
    ));
    assert_eq!(
        visited(&mut t, "Tab", 4),
        ["first button", "one", "two", "last button"]
    );
    t.finish();
}

/// Where a link is cut by what is in it, Tab comes to it where it is read as a link.
///
/// Fails against the order the links open in, and against the first text of a link that says nothing.
#[test]
fn a_link_cut_by_what_is_in_it_is_visited_where_it_is_read() {
    let link = |target: &str| TextSpan::new("").with_link(target);
    let mut begins_with_a_link = InlineContentBuilder::new();
    begins_with_a_link.nested(link("app://outer"), |content| {
        content
            .span(TextSpan::new("inner").with_link("app://inner"))
            .text("outer");
    });
    let mut begins_with_a_widget = InlineContentBuilder::new();
    begins_with_a_widget.nested(link("app://name"), |content| {
        content.text(" ").widget(button("avatar")).text("name");
    });
    for (mut content, order) in [
        (begins_with_a_link, ["inner", "outer"]),
        (begins_with_a_widget, ["avatar", "name"]),
    ] {
        let mut t = Tester::mount(window(
            Text::rich(content.build()).on_link(|_ctx, _link| {}),
        ));
        assert_eq!(visited(&mut t, "Tab", 2), order);
        t.finish();
    }
}

/// A frame that fails or waits for its text withdraws the layout. The order is of the tree, so Tab
/// goes on by it, to the links of a text too.
#[test]
fn the_order_stands_while_the_layout_is_withdrawn() {
    let mut linked = InlineContentBuilder::new();
    linked.nested(TextSpan::new("").with_link("app://outer"), |content| {
        content
            .span(TextSpan::new("inner").with_link("app://inner"))
            .text("outer");
    });
    let laid = lay_out(
        window(Column::new(vec![
            button("before").boxed(),
            Text::rich(linked.build()).on_link(|_ctx, _link| {}).boxed(),
            button("after").boxed(),
        ])),
        loose(700.0),
    );
    let order = || -> Vec<_> {
        let nodes = laid.focus_manager().traversal_order();
        nodes.iter().map(|node| node.id()).collect()
    };
    let shown = order();
    assert_eq!(shown.len(), 4);
    laid.pipeline_owner().withdraw_layout();
    assert_eq!(order(), shown);
}

/// Each layout shows its children in another order than it declares them, and is read and tabbed
/// through as it is shown (ADR-0587).
///
/// Fails against an order by declaration and the children's own ranks alone.
#[test]
fn a_reversed_layout_is_read_as_it_is_shown() {
    fn boxes() -> Vec<BoxedView> {
        ["a", "b", "c", "d"]
            .map(|name| SizedBox::new(100.0, 40.0).child(button(name)).boxed())
            .to_vec()
    }
    let bar = |width: f64| {
        SizedBox::width(width)
            .child(OverflowBar::new(boxes()).overflow_direction(VerticalDirection::Up))
            .boxed()
    };
    let wrap = |direction: Axis, width: f64, height: f64| {
        SizedBox::new(width, height)
            .child(
                Wrap::new(boxes())
                    .direction(direction)
                    .vertical_direction(VerticalDirection::Up),
            )
            .boxed()
    };
    let body = |axis: Axis| {
        SingleChildScrollView::new()
            .scroll_direction(axis)
            .child(ListBody::new(boxes()).main_axis(axis).reverse(true))
            .boxed()
    };
    let cases: [(&str, BoxedView, [&str; 4]); 10] = [
        (
            "a column laid out upwards",
            Column::new(boxes())
                .vertical_direction(VerticalDirection::Up)
                .boxed(),
            ["d", "c", "b", "a"],
        ),
        (
            "a rank of a child wins over the column's",
            Column::new((
                button("a"),
                Semantics::new().reading_rank(-1).child(button("b")),
                button("c"),
                button("d"),
            ))
            .vertical_direction(VerticalDirection::Up)
            .boxed(),
            ["b", "d", "c", "a"],
        ),
        (
            "a row, which upwards does not reorder",
            Row::new(boxes())
                .vertical_direction(VerticalDirection::Up)
                .boxed(),
            ["a", "b", "c", "d"],
        ),
        (
            "a reversed list body",
            body(Axis::Vertical),
            ["d", "c", "b", "a"],
        ),
        (
            "a reversed horizontal list body",
            body(Axis::Horizontal),
            ["d", "c", "b", "a"],
        ),
        (
            "a reversed horizontal list body in right-to-left text",
            Directionality::new(TextDirection::Rtl, body(Axis::Horizontal)).boxed(),
            ["d", "c", "b", "a"],
        ),
        ("a bar that fits", bar(500.0), ["a", "b", "c", "d"]),
        ("a bar that overflows", bar(250.0), ["d", "c", "b", "a"]),
        (
            "a wrap whose runs go upwards",
            wrap(Axis::Horizontal, 210.0, 200.0),
            ["c", "d", "a", "b"],
        ),
        (
            "a vertical wrap whose runs are filled upwards",
            wrap(Axis::Vertical, 300.0, 90.0),
            ["b", "a", "d", "c"],
        ),
    ];
    let mut wrong = Vec::new();
    for (case, content, order) in cases {
        let mut t = Tester::mount(window(content));
        let tree = t.snapshot();
        let read: Vec<String> = nodes_below_window(&tree)
            .into_iter()
            .filter_map(|node| node.name.clone())
            .filter(|name| name.len() == 1)
            .collect();
        let tabbed = visited(&mut t, "Tab", 4);
        if read != order || tabbed != order {
            wrong.push(format!(
                "{case}: shown {order:?}, read {read:?}, tabbed {tabbed:?}"
            ));
        }
        t.finish();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
