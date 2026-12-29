//! `audit.screen`'s rules of layout over screens built from widgets (ADR-0238 §10): content with
//! no room, a cut text and a control nobody can reach are found on the element that has them, and
//! a screen that only looks like one of these is spared.

use flui_foundation::geometry::Axis;
use flui_objects::TrackSize;
use flui_painting::Alignment;
use flui_painting::paint::Clip;
use flui_painting::typography::TextOverflow;
use flui_protocol::audit::AuditRule::{self, ContentOverflow, TextCut, Unreachable};
use flui_protocol::client::{Connection as _, EndChecks};
use flui_testing::scenario::{TestError, TestWindow, Tester, WindowSpec};
use flui_view::prelude::*;
use flui_widgets::{
    Align, ClipRect, Column, Expanded, Grid, Offstage, Opacity, OverflowBar, OverflowBox,
    Positioned, RawButton, Row, ScrollView as _, SingleChildScrollView, SizedBox, Stack, Table,
    TableRow, Text, UnconstrainedBox, Wrap,
};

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
                    Expanded::new(Text::new("Lost").wrap(false)),
                )),
            ),
            Some((ContentOverflow, &["Lost", "painted past it"])),
        ),
        (
            "a text that loses its second line and paints the first past its box",
            within(
                40.0,
                48.0,
                Text::new("A wide first line\ntwo").wrap(false).max_lines(1),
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
            within(40.0, 48.0, Text::new("Incomprehensibilities").wrap(false)),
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
        let mut t = Tester::mount_in(screen, TestWindow::new(WindowSpec::new(400, 300)));
        let found = match t.try_audit(&rules) {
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
        let ended = t.connection_mut().finish(&EndChecks::none());
        assert!(ended.is_empty(), "{name}: {ended:?}");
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
