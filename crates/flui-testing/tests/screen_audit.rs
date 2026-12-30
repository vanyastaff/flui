//! `audit.screen`'s rules of layout over screens built from widgets (ADR-0238 §10): content with
//! no room, a cut text and a control nobody can reach are found on the element that has them, and
//! a screen that only looks like one of these is spared.

use std::rc::Rc;

use flui_foundation::geometry::Axis;
use flui_foundation::{IdMint, PopupId};
use flui_interaction::focus::{FocusNode, FocusTraversalPolicy, ReadingOrderPolicy};
use flui_objects::{MainAxisSize, TrackSize, VerticalDirection};
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_painting::styling::Color;
use flui_painting::typography::{TextOverflow, TextWrap};
use flui_protocol::audit::AuditRule::{
    self, ContentOverflow, OffCentre, TargetSize, TextCut, Unreachable,
};
use flui_protocol::client::{Connection as _, EndChecks};
use flui_testing::scenario::{TestError, TestWindow, Tester, WindowSpec};
use flui_view::Child;
use flui_view::prelude::*;
use flui_widgets::{
    Align, Center, ClipRect, ColoredBox, Column, CustomScrollView, Expanded, FocusTraversalGroup,
    Grid, ListView, Offstage, Opacity, OverflowBar, OverflowBox, Padding, PinnedHeaderSliver,
    Positioned, RawButton, RotatedBox, Row, ScrollController, ScrollView as _, SelectionArea,
    SingleChildScrollView, SizedBox, SliverClipRect, SliverConstrainedCrossAxis,
    SliverMainAxisGroup, SliverToBoxAdapter, Stack, StickyRows, Table, TableRow, Text, Transform,
    UnconstrainedBox, Wrap,
};

use crate::popups::Page;

/// A named button of `width` × `height`.
fn button(name: &'static str, width: f64, height: f64) -> BoxedView {
    RawButton::new(SizedBox::new(width, height).child(Text::new(name)))
        .on_pressed(|_| {})
        .boxed()
}

/// Three named buttons, 120 px together.
fn three_buttons() -> Vec<BoxedView> {
    ["One", "Two", "Three"]
        .into_iter()
        .map(|name| button(name, 40.0, 48.0))
        .collect()
}

/// `child` in a box of `width` × `height` at the window's top left corner.
fn within(width: f64, height: f64, child: impl IntoView) -> BoxedView {
    Align::new(Alignment::TOP_LEFT)
        .child(SizedBox::new(width, height).child(child))
        .boxed()
}

/// What `rules` find on `screen`, shown in a window of 400 × 300.
fn findings(name: &str, screen: BoxedView, rules: &[AuditRule]) -> Vec<(AuditRule, String)> {
    let mut t = Tester::mount_in(screen, TestWindow::new(WindowSpec::new(400, 300)));
    let found = match t.try_audit(rules) {
        Ok(_) => Vec::new(),
        Err(TestError::AuditFailed { report, .. }) => {
            assert!(report.not_checked.is_empty(), "{name}: {report:?}");
            report
                .findings
                .iter()
                .map(|finding| (finding.rule, finding.detail.clone()))
                .collect::<Vec<_>>()
        }
        Err(other) => panic!("{name}: {other}"),
    };
    let ended = t.connection_mut().finish(&EndChecks::none());
    assert!(ended.is_empty(), "{name}: {ended:?}");
    found
}

/// Each defect is found by its own rule alone, once, and said with the numbers that show it; its
/// twin that has room, that is drawn nowhere, or that is made to stand past its box is not.
#[test]
fn a_screen_is_judged_by_the_room_its_content_has() {
    const LONG: &str = "The quick brown fox jumps over the lazy dog";
    type Case = (
        &'static str,
        BoxedView,
        Option<(AuditRule, &'static [&'static str])>,
    );
    let cases: Vec<Case> = vec![
        (
            "a row with no room for its last button",
            within(100.0, 48.0, Row::new(three_buttons())),
            Some((
                ContentOverflow,
                &[
                    "RenderFlex of 100 × 48 px",
                    "screen_audit.rs:",
                    "20 px past its right edge",
                    "child 2",
                ],
            )),
        ),
        (
            "a row with room for each",
            within(120.0, 48.0, Row::new(three_buttons())),
            None,
        ),
        (
            "a column with room for one and a half",
            within(40.0, 72.0, Column::new(three_buttons())),
            Some((
                ContentOverflow,
                &[
                    "holds 2 child(ren)",
                    "72 px past its bottom edge",
                    "child 1",
                ],
            )),
        ),
        (
            "runs of a wrap past its height",
            within(80.0, 48.0, Wrap::new(three_buttons())),
            Some((
                ContentOverflow,
                &["RenderWrap", "48 px past its bottom edge"],
            )),
        ),
        (
            "a grid whose second column has no room",
            within(
                100.0,
                48.0,
                Grid::new(vec![
                    SizedBox::new(40.0, 48.0).boxed(),
                    SizedBox::new(80.0, 48.0).boxed(),
                ])
                .columns(vec![TrackSize::Fixed(40.0), TrackSize::Fixed(80.0)]),
            ),
            Some((
                ContentOverflow,
                &["RenderGrid", "20 px past its right edge"],
            )),
        ),
        (
            "a table wider than its box",
            within(
                100.0,
                48.0,
                Table::new(vec![TableRow::new(vec![
                    SizedBox::new(120.0, 48.0).boxed(),
                ])])
                .default_column_width(TrackSize::Fixed(120.0)),
            ),
            Some((
                ContentOverflow,
                &["RenderTable", "20 px past its right edge"],
            )),
        ),
        (
            "a bar whose buttons stand in a column higher than it",
            within(80.0, 48.0, OverflowBar::new(three_buttons())),
            Some((
                ContentOverflow,
                &["RenderOverflowBar", "past its bottom edge"],
            )),
        ),
        (
            "a text whose neighbours leave it no width, painted over them",
            within(
                100.0,
                48.0,
                Row::new((
                    button("Wide", 100.0, 48.0),
                    Expanded::new(Text::new("Lost").wrap(TextWrap::NoWrap)),
                )),
            ),
            Some((ContentOverflow, &["Lost", "painted past it"])),
        ),
        (
            "a text that loses its second line and paints the first past its box",
            within(
                40.0,
                48.0,
                Text::new("A wide first line\ntwo")
                    .wrap(TextWrap::NoWrap)
                    .max_lines(1),
            ),
            Some((ContentOverflow, &["A wide first line", "painted past it"])),
        ),
        (
            "a panel closed to no height under its clip",
            within(
                100.0,
                48.0,
                Column::new((
                    SizedBox::new(100.0, 0.0).child(ClipRect::new().child(Text::new("Shut"))),
                )),
            ),
            None,
        ),
        (
            "a child let out of its constraints on purpose",
            within(
                40.0,
                48.0,
                UnconstrainedBox::new().child(button("Wide", 60.0, 48.0)),
            ),
            None,
        ),
        (
            "a row its scroll view gives all the room it asks",
            within(
                100.0,
                48.0,
                SingleChildScrollView::new()
                    .scroll_direction(Axis::Horizontal)
                    .child(Row::new(three_buttons())),
            ),
            None,
        ),
        (
            "a panel folded under a clip",
            within(
                100.0,
                0.0,
                ClipRect::new().child(Column::new(three_buttons())),
            ),
            None,
        ),
        (
            "a row nobody sees",
            within(
                100.0,
                48.0,
                Opacity::new(0.0).child(Row::new(three_buttons())),
            ),
            None,
        ),
        (
            "a row kept offstage",
            within(
                100.0,
                48.0,
                Offstage::new().child(Row::new(three_buttons())),
            ),
            None,
        ),
        (
            "a badge set past the corner of its stack",
            within(
                100.0,
                48.0,
                Stack::new((
                    SizedBox::new(100.0, 48.0),
                    Positioned::new(SizedBox::new(10.0, 10.0))
                        .top(-5.0)
                        .right(-5.0),
                ))
                .clip_behavior(Clip::None),
            ),
            None,
        ),
        (
            "a box made to overflow",
            within(
                40.0,
                48.0,
                OverflowBox::new()
                    .max_width(80.0)
                    .child(SizedBox::new(80.0, 48.0)),
            ),
            None,
        ),
        (
            "a text clipped after one line of its three",
            within(120.0, 24.0, Text::new(LONG).overflow(TextOverflow::Clip)),
            Some((
                TextCut,
                &[
                    "\"The quick brown fox jumps over the lazy",
                    "screen_audit.rs:",
                    "in a box of 120 × 24, which clips them",
                ],
            )),
        ),
        (
            "a text whose lines past the first are left out",
            within(120.0, 48.0, Text::new(LONG).max_lines(1)),
            Some((TextCut, &["lines past the most it may keep are left out"])),
        ),
        (
            "a text whose last line loses the room under its glyphs",
            within(120.0, 16.0, Text::new("The quick")),
            None,
        ),
        (
            "a word wider than its box",
            within(
                40.0,
                48.0,
                Text::new("Incomprehensibilities").wrap(TextWrap::NoWrap),
            ),
            Some((
                ContentOverflow,
                &["in a box of 40 × 48, and are painted past it"],
            )),
        ),
        (
            "a text that ends in an ellipsis",
            within(
                120.0,
                48.0,
                Text::new(LONG)
                    .max_lines(1)
                    .overflow(TextOverflow::Ellipsis),
            ),
            None,
        ),
        (
            "a text with room for all its lines",
            within(120.0, 200.0, Text::new(LONG)),
            None,
        ),
        (
            "a button of no size",
            within(
                100.0,
                48.0,
                Stack::new((Positioned::new(button("Gone", 0.0, 0.0)).left(5.0).top(5.0),)),
            ),
            Some((Unreachable, &["laid out with no size"])),
        ),
        (
            "a button past the edge of the window",
            Stack::new((Positioned::new(button("Away", 48.0, 48.0))
                .left(500.0)
                .top(5.0),))
            .clip_behavior(Clip::None)
            .boxed(),
            Some((
                Unreachable,
                &[
                    "48 × 48 logical px at (500, 5)",
                    "nothing scrolls it into view",
                ],
            )),
        ),
        (
            "a button a clip hides whole, as a closed drawer is",
            Stack::new((Positioned::new(button("Away", 48.0, 48.0))
                .left(500.0)
                .top(5.0),))
            .boxed(),
            None,
        ),
        (
            "a button a scroll brings into view",
            within(
                100.0,
                48.0,
                SingleChildScrollView::new().child(Column::new((
                    SizedBox::new(100.0, 400.0),
                    button("Below", 100.0, 48.0),
                ))),
            ),
            None,
        ),
    ];
    let rules = [ContentOverflow, TextCut, Unreachable];
    let mut wrong = Vec::new();
    for (name, screen, expected) in cases {
        let found = findings(name, screen, &rules);
        let as_expected = match (&found[..], expected) {
            ([], None) => true,
            ([(rule, detail)], Some((expected, parts))) => {
                *rule == expected && parts.iter().all(|part| detail.contains(part))
            }
            _ => false,
        };
        if !as_expected {
            wrong.push(format!("{name}: expected {expected:?}, found {found:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `content` in a scroll view of `width` × `height` that has scrolled `offset` along `axis`.
fn scrolled(axis: Axis, width: f64, height: f64, offset: f64, content: BoxedView) -> BoxedView {
    SizedBox::new(width, height)
        .child(
            SingleChildScrollView::new()
                .scroll_direction(axis)
                .controller(ScrollController::with_initial_scroll_offset(offset))
                .child(content),
        )
        .boxed()
}

/// `row` above enough room to scroll it out of a list.
fn first_of_a_list(row: BoxedView) -> BoxedView {
    Column::new((row, SizedBox::new(100.0, 1000.0))).boxed()
}

/// `child` as a sliver.
fn sliver(child: impl IntoView) -> BoxedView {
    SliverToBoxAdapter::new().child(child).boxed()
}

/// `slivers`, and room to scroll them out, in a view that has scrolled `offset`.
fn scrolled_slivers(offset: f64, mut slivers: Vec<BoxedView>) -> BoxedView {
    slivers.push(sliver(SizedBox::new(100.0, 1000.0)));
    SizedBox::new(100.0, 200.0)
        .child(
            CustomScrollView::new(slivers)
                .controller(ScrollController::with_initial_scroll_offset(offset)),
        )
        .boxed()
}

/// A pinned header 40 px high.
fn header() -> BoxedView {
    PinnedHeaderSliver::new(SizedBox::new(100.0, 40.0)).boxed()
}

/// `child`, up to 100 px wide, in a box `width` × 48 px that it passes.
fn overflowing(width: f64, child: BoxedView) -> BoxedView {
    SizedBox::new(width, 48.0)
        .child(
            OverflowBox::new()
                .alignment(Alignment::TOP_LEFT)
                .max_width(100.0)
                .child(child),
        )
        .boxed()
}

/// `child` laid out `width` × `height` in a box of `shown` px that clips what is past it.
fn clipped(shown: (f64, f64), width: f64, height: f64, child: BoxedView) -> BoxedView {
    SizedBox::new(shown.0, shown.1)
        .child(
            ClipRect::new().child(
                OverflowBox::new()
                    .alignment(Alignment::TOP_LEFT)
                    .min_width(width)
                    .max_width(width)
                    .min_height(height)
                    .max_height(height)
                    .child(child),
            ),
        )
        .boxed()
}

/// A target is judged by what a pointer reaches once every scroll view above it has shown what it
/// can of it. What a scroll view hides along its axis, at its edge or under a pinned header, is not
/// lost; what a clip that does not move hides is.
#[test]
fn a_target_is_judged_by_the_size_scrolling_gives_it() {
    type Case = (&'static str, BoxedView, Option<&'static str>);
    let roomy = || button("Roomy", 100.0, 48.0);
    let small = || button("Small", 100.0, 20.0);
    let (down, across) = (Axis::Vertical, Axis::Horizontal);
    let popup = IdMint::<PopupId>::new().next().expect("an id");
    let past_the_window =
        |child: BoxedView| Stack::new((Positioned::new(child).left(500.0).top(5.0),)).boxed();
    let cases: Vec<Case> = vec![
        (
            "a row of which a list shows 4 px",
            scrolled(down, 100.0, 100.0, 44.0, first_of_a_list(roomy())),
            None,
        ),
        (
            "a small row of which a list shows 4 px",
            scrolled(down, 100.0, 100.0, 16.0, first_of_a_list(small())),
            Some("is 100 × 20 logical px, under"),
        ),
        (
            "a button of which a list across shows 4 px",
            scrolled(
                across,
                100.0,
                48.0,
                96.0,
                Row::new((roomy(), SizedBox::new(1000.0, 48.0))).boxed(),
            ),
            None,
        ),
        (
            "a row of which a list turned on its side shows 4 px",
            RotatedBox::new(1)
                .child(scrolled(down, 100.0, 100.0, 44.0, first_of_a_list(roomy())))
                .boxed(),
            None,
        ),
        (
            "a row of which a pinned header leaves 4 px",
            scrolled_slivers(44.0, vec![header(), sliver(roomy())]),
            None,
        ),
        (
            "a small row of which a pinned header leaves 4 px",
            scrolled_slivers(16.0, vec![header(), sliver(small())]),
            Some("is 100 × 20 logical px, under"),
        ),
        (
            "a row for which a tall pinned header leaves 30 px of the list",
            scrolled_slivers(
                0.0,
                vec![
                    PinnedHeaderSliver::new(SizedBox::new(100.0, 170.0)).boxed(),
                    sliver(roomy()),
                ],
            ),
            Some("is 100 × 30 logical px, clipped from its 100 × 48 bounds"),
        ),
        (
            "a row for which the tall sticky row of its section leaves 30 px of the list",
            SizedBox::new(100.0, 200.0)
                .child(
                    ListView::builder(20, 100.0, move |index| {
                        Some(match index {
                            0 => SizedBox::new(100.0, 170.0).boxed(),
                            1 => button("Roomy", 100.0, 48.0),
                            _ => SizedBox::new(100.0, 100.0).boxed(),
                        })
                    })
                    .sticky_rows(StickyRows::try_new([0]).expect("one header")),
                )
                .boxed(),
            Some("is 100 × 30 logical px, clipped from its 100 × 48 bounds"),
        ),
        (
            "a row of which the header of its group leaves 4 px",
            scrolled_slivers(
                44.0,
                vec![SliverMainAxisGroup::new(vec![header(), sliver(roomy())]).boxed()],
            ),
            None,
        ),
        (
            "a row of which a clip that ends at a pinned header leaves 4 px",
            scrolled_slivers(
                44.0,
                vec![header(), SliverClipRect::new(sliver(roomy())).boxed()],
            ),
            None,
        ),
        (
            "a row such a clip cuts at its side",
            scrolled_slivers(
                44.0,
                vec![
                    header(),
                    SliverConstrainedCrossAxis::try_new(
                        20.0,
                        SliverClipRect::new(sliver(overflowing(20.0, roomy()))),
                    )
                    .expect("a finite width")
                    .boxed(),
                ],
            ),
            Some("is 20 × 48 logical px, clipped from its 100 × 48 bounds"),
        ),
        (
            "a row longer than its list",
            scrolled(
                down,
                100.0,
                20.0,
                0.0,
                first_of_a_list(button("Tall", 100.0, 200.0)),
            ),
            Some("is 100 × 20 logical px, clipped from its 100 × 200 bounds"),
        ),
        (
            "a row in a list inside a shorter list",
            scrolled(
                down,
                100.0,
                20.0,
                0.0,
                scrolled(down, 100.0, 300.0, 0.0, first_of_a_list(roomy())),
            ),
            Some("is 100 × 20 logical px, clipped from its 100 × 48 bounds"),
        ),
        (
            "a row in a list a clip cuts",
            clipped(
                (100.0, 20.0),
                100.0,
                300.0,
                scrolled(down, 100.0, 300.0, 0.0, first_of_a_list(roomy())),
            ),
            Some("is 100 × 20 logical px, clipped from its 100 × 48 bounds"),
        ),
        (
            "a row a list cuts at its side",
            scrolled(
                down,
                20.0,
                100.0,
                44.0,
                first_of_a_list(overflowing(20.0, roomy())),
            ),
            Some("is 20 × 48 logical px, clipped from its 100 × 48 bounds"),
        ),
        (
            "a button a clip cuts, half out of a list",
            scrolled(
                down,
                100.0,
                100.0,
                16.0,
                first_of_a_list(clipped((100.0, 20.0), 100.0, 48.0, roomy())),
            ),
            Some("is 100 × 20 logical px, clipped from its 100 × 48 bounds"),
        ),
        (
            "a small button on a popup wholly past the window",
            past_the_window(
                Page {
                    popup,
                    child: Child::some(small()),
                }
                .boxed(),
            ),
            Some("is 100 × 20 logical px, under"),
        ),
        (
            "a roomy button on a popup wholly past the window",
            past_the_window(
                Page {
                    popup,
                    child: Child::some(roomy()),
                }
                .boxed(),
            ),
            None,
        ),
        (
            "a small button wholly past the window, on no popup",
            past_the_window(small()),
            None,
        ),
        (
            "a button the window cuts",
            Stack::new((Positioned::new(roomy()).left(380.0).top(5.0),)).boxed(),
            Some("is 20 × 48 logical px, clipped from its 100 × 48 bounds"),
        ),
    ];
    let mut wrong = Vec::new();
    for (name, screen, expected) in cases {
        let screen = Align::new(Alignment::TOP_LEFT).child(screen).boxed();
        let found = findings(name, screen, &[TargetSize]);
        let as_expected = match (&found[..], expected) {
            ([], None) => true,
            ([(_, detail)], Some(part)) => detail.contains(part),
            _ => false,
        };
        if !as_expected {
            wrong.push(format!("{name}: expected {expected:?}, found {found:#?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The end of a test holds its last frame to every rule of [`EndChecks::RULES`]. A rule the test
/// says it breaks is passed over and the others are not; one that finds nothing fails too, so what
/// was expected does not outlive its cause.
#[test]
fn the_end_of_a_test_judges_the_room_its_screen_has() {
    let broken = || {
        Column::new((
            within(100.0, 48.0, Row::new(three_buttons())),
            within(120.0, 48.0, Text::new("one\ntwo").max_lines(1)),
            button("Gone", 0.0, 0.0),
        ))
    };
    let unpassed = |expected: &[AuditRule]| {
        let mut t = Tester::mount_in(broken(), TestWindow::new(WindowSpec::new(400, 300)));
        for &rule in expected {
            t.expect_finding(rule, "broken on purpose");
        }
        t.try_finish().err().map(|report| report.to_string())
    };
    let all = [ContentOverflow, TextCut, Unreachable];
    for expected in [&[][..], &[TextCut], &all[..2]] {
        let report = unpassed(expected).expect("a rule the test did not name fails its end");
        for rule in all {
            assert_eq!(
                report.contains(&format!("{rule:?} at ")),
                !expected.contains(&rule),
                "{expected:?}: {report}"
            );
        }
    }
    assert_eq!(unpassed(&all), None, "each finding is expected");

    let mut roomy = Tester::mount(button("Save", 100.0, 48.0));
    roomy.expect_finding(TextCut, "the label was cut once");
    let stale = roomy.try_finish().expect_err("nothing is cut").to_string();
    assert!(
        stale.contains("the label was cut once") && stale.contains("breaks no such rule"),
        "{stale}"
    );
}

/// Visits the controls of its group last to first.
#[derive(Debug)]
struct LastToFirst;

impl FocusTraversalPolicy for LastToFirst {
    fn order(&self, nodes: &mut [Rc<FocusNode>]) {
        ReadingOrderPolicy.order(nodes);
        nodes.reverse();
    }
}

/// A step of Tab back to what is read before it is found on the control it lands on. Spared are a
/// step out to the control that holds the one it leaves, and a step inside a selectable text, which
/// is read by where it is laid out.
#[test]
fn a_step_of_tab_back_in_the_reading_order_is_found() {
    let backwards = |content: BoxedView| {
        FocusTraversalGroup::new(content)
            .policy(Rc::new(LastToFirst))
            .boxed()
    };
    let two = || Column::new((button("One", 100.0, 48.0), button("Two", 100.0, 48.0))).boxed();
    let upwards = || {
        Column::new((button("One", 100.0, 48.0), button("Two", 100.0, 48.0)))
            .vertical_direction(VerticalDirection::Up)
            .boxed()
    };
    let nested = || {
        RawButton::new(Column::new((
            Text::new("Outer"),
            button("Inner", 100.0, 48.0),
        )))
        .on_pressed(|_| {})
        .boxed()
    };
    let cases = [
        ("as declared", two(), None),
        ("back to front", backwards(two()), Some("\"One\"")),
        ("out to the holder", backwards(nested()), None),
        ("a column laid out upwards", upwards(), None),
        (
            "a selectable one",
            SelectionArea::new(upwards()).boxed(),
            None,
        ),
    ];
    for (name, screen, expected) in cases {
        let found = findings(name, screen, &[AuditRule::FocusOrder]);
        match (&found[..], expected) {
            ([], None) => {}
            ([(_, detail)], Some(part)) => assert!(
                detail.contains(part) && detail.contains("Semantics::reading_rank"),
                "{name}: {detail}"
            ),
            _ => panic!("{name}: expected {expected:?}, found {found:#?}"),
        }
    }
}

/// A label a fixed height leaves a little above or below the middle of its control is found, with how far
/// and by whose doing. One in the middle to the eye, by its lines or by its letters, one far off on
/// purpose, one off to a side, one in no box of its own, one turned and one that no press reaches are not.
#[test]
fn a_label_off_the_middle_of_its_control_is_found() {
    let save = || Text::new("Save");
    let kept = |top: f64, bottom: f64| Padding::only(0.0, top, 0.0, bottom).child(save());
    let pressed = |face: BoxedView| {
        let face = ColoredBox::new(Color::rgb(0, 0, 80)).child(face);
        let button = RawButton::new(face).on_pressed(|_| {});
        Center::new().child(button).boxed()
    };
    let bare = |label: Padding| RawButton::new(label).on_pressed(|_| {});
    let cases: [(&str, BoxedView, &[&str]); 19] = [
        (
            "at the top of a height it is not centred in",
            pressed(SizedBox::new(80.0, 24.0).child(save()).boxed()),
            &[
                "3.6 px above the middle of the 80 × 24 px box",
                "7.2 px from its bottom",
                "3.6 px up by RenderParagraph",
                "screen_audit.rs:",
            ],
        ),
        (
            "centred in that height",
            pressed(
                SizedBox::new(80.0, 24.0)
                    .child(Center::new().child(save()))
                    .boxed(),
            ),
            &[],
        ),
        (
            "with more room above it",
            pressed(kept(9.0, 4.0).boxed()),
            &[
                "2.5 px below the middle",
                "2.5 px down by RenderPadding (padding=top 9 bottom 4)",
            ],
        ),
        (
            "its lines lower and its letters not",
            pressed(kept(2.2, 0.0).boxed()),
            &[],
        ),
        (
            "its lines higher and its letters too",
            pressed(kept(0.0, 2.2).boxed()),
            &["above"],
        ),
        (
            "at the top of a tall tile",
            pressed(SizedBox::new(80.0, 48.0).child(save()).boxed()),
            &[],
        ),
        (
            "beside room for an icon",
            pressed(Padding::only(24.0, 0.0, 16.0, 0.0).child(save()).boxed()),
            &[],
        ),
        (
            "as far off as a slip goes",
            pressed(kept(7.6, 0.0).boxed()),
            &["3.8 px below the middle"],
        ),
        ("a little further", pressed(kept(8.6, 0.0).boxed()), &[]),
        (
            "in a box drawn by what holds the control",
            Center::new()
                .child(ColoredBox::new(Color::rgb(0, 0, 80)).child(bare(kept(9.0, 4.0))))
                .boxed(),
            &["2.5 px below the middle"],
        ),
        (
            "on a card that holds more than the control",
            Center::new()
                .child(
                    ColoredBox::new(Color::rgb(0, 0, 80)).child(
                        Row::new((bare(kept(9.0, 4.0)), Text::new("Saved")))
                            .main_axis_size(MainAxisSize::Min),
                    ),
                )
                .boxed(),
            &[],
        ),
        (
            "alone on a page that keeps more room above",
            ColoredBox::new(Color::rgb(0, 0, 80))
                .child(
                    Padding::only(0.0, 9.0, 0.0, 4.0)
                        .child(Center::new().child(bare(kept(0.0, 0.0)))),
                )
                .boxed(),
            &[],
        ),
        (
            "beside a second text",
            pressed(
                Padding::only(0.0, 9.0, 0.0, 4.0)
                    .child(Row::new((save(), Text::new("all"))).main_axis_size(MainAxisSize::Min))
                    .boxed(),
            ),
            &[],
        ),
        (
            "turned to its side",
            RotatedBox::new(1)
                .child(pressed(
                    Padding::only(9.0, 0.0, 4.0, 0.0).child(save()).boxed(),
                ))
                .boxed(),
            &[],
        ),
        (
            "mirrored from top to bottom",
            Transform::scale(1.0, -1.0)
                .child(pressed(kept(9.0, 4.0).boxed()))
                .boxed(),
            &[],
        ),
        (
            "shown at half its size",
            Transform::scale(0.5, 0.5)
                .child(pressed(kept(7.0, 4.0).boxed()))
                .boxed(),
            &["0.75 px below the middle"],
        ),
        (
            "shown larger, as near the middle as before",
            Transform::scale(2.0, 2.0)
                .child(pressed(kept(5.6, 4.0).boxed()))
                .boxed(),
            &[],
        ),
        (
            "of a control that is off",
            Center::new()
                .child(RawButton::new(
                    ColoredBox::new(Color::rgb(0, 0, 80)).child(kept(9.0, 4.0)),
                ))
                .boxed(),
            &[],
        ),
        (
            "of no control",
            Center::new()
                .child(ColoredBox::new(Color::rgb(0, 0, 80)).child(kept(9.0, 4.0)))
                .boxed(),
            &[],
        ),
    ];
    for (name, screen, said) in cases {
        let found = findings(name, screen, &[OffCentre]);
        assert_eq!(
            found.len(),
            usize::from(!said.is_empty()),
            "{name}: {found:?}"
        );
        for part in said {
            assert!(found[0].1.contains(part), "{name}: {part}: {found:?}");
        }
    }
}

/// The ring of a focused control is no box of its label: a screen read well before the Tab key is read well
/// after it.
#[test]
fn a_label_is_not_judged_by_the_focus_ring_around_it() {
    let label = Padding::only(0.0, 0.0, 0.0, 6.0).child(Text::new("Terms"));
    let link = RawButton::new(label).on_pressed(|_| {});
    let mut t = Tester::mount(Center::new().child(link));
    t.press_keys(&["Tab"]);
    t.audit(&[OffCentre]);
    t.finish();
}
