//! Tab visits the controls in the order the screen is read (ADR-0575): as they are declared, with
//! `Semantics::reading_rank` for one that is read elsewhere, and never by where they are drawn.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_painting::typography::TextSpan;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::Tester;
use flui_testing::scenario::tree::nodes_below_window;
use flui_view::prelude::*;
use flui_view::{BoxedView, ViewExt};
use flui_widgets::{
    Column, Directionality, InlineContentBuilder, ListView, Positioned, RawButton, Row,
    ScrollController, ScrollView as _, Semantics, SizedBox, Stack, Text,
};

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
    let mut t = Tester::mount(window(Column::new(vec![
        button("before").boxed(),
        Text::rich(linked.build()).on_link(|_ctx, _link| {}).boxed(),
        button("after").boxed(),
    ])));
    t.pump();
    let order = |t: &mut Tester| -> Vec<_> {
        let nodes = t.platform().focus_manager().traversal_order();
        nodes.iter().map(|node| node.id()).collect()
    };
    let shown = order(&mut t);
    assert_eq!(shown.len(), 4);
    t.platform().pipeline_owner().withdraw_layout();
    assert_eq!(order(&mut t), shown);
    t.pump();
    t.finish();
}
