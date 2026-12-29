//! `layout.explain` over screens built from widgets (ADR-0582): how far a content stands off the
//! centre of what is drawn around it, which gap is the odd one, and the render object and the line
//! that made either.

use flui_foundation::geometry::{Offset, Point, RRect, Rect};
use flui_foundation::{IdMint, PopupId, TextDirection};
use flui_interaction::focus::FocusNode;
use flui_painting::Alignment;
use flui_painting::paint::Paint;
use flui_painting::styling::{Border, BorderSide, BorderStyle, BoxDecoration, BoxShadow, Color};
use flui_painting::typography::{TextAlign, TextStyle};
use flui_protocol::act::ActionabilityCheck;
use flui_protocol::client::{Connection as _, EndChecks};
use flui_protocol::layout::{Gap, LayoutPart, Spacing};
use flui_protocol::locator::Locator;
use flui_rendering::delegates::{CustomPaintContext, CustomPainter};
use flui_testing::scenario::{TestError, TestWindow, Tester, WindowSpec, find};
use flui_view::Child;
use flui_view::prelude::*;
use flui_widgets::{
    Align, Center, ColoredBox, Column, CustomPaint, DecoratedBox, Directionality, EditableText,
    InlineContentBuilder, ListView, Opacity, Padding, Positioned, RawButton, Row, Scrollbar,
    Semantics, SingleChildScrollView, SizedBox, Stack, Text, TextEditingController, Transform,
    Wrap,
};

use crate::popups::Page;

/// What a reading is off by at most: it is written to a hundredth of a pixel.
const NEAR: f64 = 0.011;

fn is_near(a: f64, b: f64) -> bool {
    (a - b).abs() <= NEAR
}

/// `screen` in a window of 400 × 300, its end not judged: these screens are laid out wrong.
fn on<T>(screen: impl IntoView, read: impl FnOnce(&mut Tester) -> T) -> T {
    let mut t = Tester::mount_in(screen, TestWindow::new(WindowSpec::new(400, 300)));
    let answer = read(&mut t);
    let ended = t.connection_mut().finish(&EndChecks::none());
    assert!(ended.is_empty(), "{ended:?}");
    answer
}

/// A button named `name` whose face, 200 × 60 at the window's corner, holds `face`.
fn button(name: &'static str, face: impl IntoView) -> BoxedView {
    let face = ColoredBox::new(Color::rgb(0, 0, 90)).child(face);
    Align::new(Alignment::TOP_LEFT)
        .child(
            RawButton::new(SizedBox::new(200.0, 60.0).child(face))
                .identifier(name)
                .on_pressed(|_| {}),
        )
        .boxed()
}

/// A drawn square of 40 px that `name` names.
fn square(name: &'static str) -> BoxedView {
    let face = ColoredBox::new(Color::rgb(0, 90, 0));
    RawButton::new(SizedBox::new(40.0, 40.0).child(face))
        .identifier(name)
        .on_pressed(|_| {})
        .boxed()
}

/// `width` px that draw nothing.
fn spacer(width: f64) -> BoxedView {
    SizedBox::new(width, 1.0).boxed()
}

fn made_here(part: &LayoutPart) -> bool {
    part.made_at
        .as_ref()
        .is_some_and(|at| at.file.ends_with("scenario_layout.rs") && at.line > 0)
}

/// A content off the centre is told by how much and by whom, and its twin in the centre by nobody;
/// the terms add up to the distance.
#[test]
fn a_content_off_the_centre_names_what_moved_it() {
    type Case = (
        &'static str,
        BoxedView,
        (f64, f64),
        &'static [(&'static str, &'static str)],
    );
    let save = || Text::new("Save");
    let centred = || Center::new().child(save());
    let cases: Vec<Case> = vec![
        ("a label in the centre", centred().boxed(), (0.0, 0.0), &[]),
        (
            "a padding wider on one side",
            Padding::only(16.0, 0.0, 4.0, 10.0).child(centred()).boxed(),
            (6.0, -5.0),
            &[("RenderPadding", "padding=left 16 right 4 bottom 10")],
        ),
        (
            "two paddings that undo each other",
            Padding::only(16.0, 0.0, 0.0, 0.0)
                .child(Padding::only(0.0, 0.0, 16.0, 0.0).child(centred()))
                .boxed(),
            (0.0, 0.0),
            &[("RenderPadding", "16"), ("RenderPadding", "16")],
        ),
        (
            "a square an alignment puts at the right",
            Align::new(Alignment::CENTER_RIGHT)
                .child(SizedBox::new(40.0, 40.0).child(ColoredBox::new(Color::WHITE)))
                .boxed(),
            (80.0, 0.0),
            &[("RenderAlign", "alignment=")],
        ),
        (
            "a square a stack puts down",
            Stack::new((Positioned::new(
                SizedBox::new(40.0, 20.0).child(ColoredBox::new(Color::WHITE)),
            )
            .left(80.0)
            .top(30.0),))
            .boxed(),
            (0.0, 10.0),
            &[("RenderStack", "")],
        ),
        (
            "a padding under a scale counts as it is seen",
            Transform::scale(0.5, 0.5)
                .child(Padding::only(16.0, 0.0, 4.0, 0.0).child(centred()))
                .boxed(),
            (3.0, 0.0),
            &[("RenderPadding", "padding=left 16 right 4")],
        ),
    ];
    for (name, face, (right, down), by) in cases {
        let reading = on(button("Go", face), |t| t.explain(&find::id("Go")));
        let placed = reading.placed.expect(name);
        assert!(
            is_near(placed.right, right) && is_near(placed.down, down),
            "{name}: {placed:#?}"
        );
        assert_eq!(placed.against.kind, "RenderDecoratedBox", "{name}");
        assert_eq!(placed.shifts.len(), by.len(), "{name}: {placed:#?}");
        for (shift, (kind, set)) in placed.shifts.iter().zip(by) {
            assert_eq!(shift.by.kind, *kind, "{name}");
            assert!(shift.by.set.contains(set), "{name}: {:?}", shift.by);
            assert!(made_here(&shift.by), "{name}: {:?}", shift.by);
        }
        let sum = placed.shifts.iter().fold((0.0, 0.0), |sum, shift| {
            (sum.0 + shift.right, sum.1 + shift.down)
        });
        assert!(
            is_near(sum.0, placed.right) && is_near(sum.1, placed.down),
            "{name}: {sum:?} of {placed:#?}"
        );
    }
}

/// A text laid out wider than its words stands where its alignment puts them, and says no word of
/// what it shows.
#[test]
fn a_wide_text_stands_where_its_letters_are() {
    let placed = |align| {
        let label = Column::new((Text::new("Save").align(align),))
            .cross_axis_alignment(flui_objects::CrossAxisAlignment::Stretch);
        let reading = on(button("Go", label), |t| t.explain(&find::id("Go")));
        let json = serde_json::to_string(&reading).expect("an answer is JSON");
        assert!(!json.contains("Save"), "{json}");
        reading.placed.expect("a drawn label")
    };
    let (start, center, end) = (
        placed(TextAlign::Left),
        placed(TextAlign::Center),
        placed(TextAlign::Right),
    );
    assert!(is_near(start.insets.left, 0.0), "{start:#?}");
    assert!(is_near(center.right, 0.0), "{center:#?}");
    assert!(is_near(end.insets.right, 0.0), "{end:#?}");
    assert!(is_near(start.right, -end.right), "{start:#?}");
    assert!(
        start.rect.width < 60.0,
        "as wide as the word: {:?}",
        start.rect
    );
    let by = &start.shifts[0].by;
    assert_eq!(by.kind, "RenderParagraph");
    assert!(by.set.contains("text_align=Left"), "{by:?}");
    let letters = start.letters_below.expect("a face with capitals");
    // The fallback face keeps a little more room under its baseline than over its capitals.
    assert!(is_near(letters, -0.19), "{letters}");
}

/// Two things in one box are one content, put there by what holds both.
#[test]
fn two_contents_stand_as_one() {
    let icon = SizedBox::new(20.0, 20.0).child(ColoredBox::new(Color::WHITE));
    let face = Row::new((icon, spacer(10.0), Text::new("Save")));
    let reading = on(button("Go", face), |t| t.explain(&find::id("Go")));
    let placed = reading.placed.expect("a drawn face");
    assert_eq!(placed.content.kind, "RenderFlex");
    assert!(is_near(placed.insets.left, 0.0), "{placed:#?}");
    assert_eq!(placed.shifts.len(), 1, "{placed:#?}");
    assert_eq!(placed.shifts[0].by.kind, "RenderFlex");
}

fn sizes(spacing: &Spacing) -> Vec<f64> {
    spacing.gaps.iter().map(|gap| gap.size).collect()
}

fn kinds(gap: &Gap) -> Vec<(&str, f64)> {
    gap.parts
        .iter()
        .map(|part| (part.by.kind.as_str(), part.size))
        .collect()
}

/// The gaps of a row are what is seen between its items, whoever keeps the space, and an odd one
/// says who does.
#[test]
fn an_odd_gap_names_what_keeps_it() {
    let row = Row::new(vec![
        square("a"),
        spacer(8.0),
        square("b"),
        spacer(8.0),
        Padding::only(4.0, 0.0, 0.0, 0.0).child(square("c")).boxed(),
        spacer(8.0),
        square("d"),
    ]);
    let reading = on(row, |t| t.explain(&find::id("b")));
    assert!(reading.column.is_none(), "{reading:#?}");
    let row = reading.row.expect("a row");
    assert_eq!(sizes(&row), [8.0, 12.0, 8.0]);
    assert_eq!((row.at, row.usual), (1, Some(8.0)));
    assert_eq!(row.gaps[0].before, Some(reading.element));
    let odd: Vec<_> = row.odd().collect();
    assert_eq!(odd.len(), 1);
    let (place, gap) = odd[0];
    assert_eq!(place, 1);
    assert_eq!(
        kinds(gap),
        [("RenderConstrainedBox", 8.0), ("RenderPadding", 4.0)]
    );
    assert!(gap.parts.iter().all(|part| made_here(&part.by)), "{gap:#?}");
}

/// Neighbours are what stands beside the element on the screen: of a wrap, its own line and its own
/// column; from right to left, still in the order of the eye; not what lies over it, nor what does
/// not show.
#[test]
fn neighbours_are_those_seen_beside_the_element() {
    let four = || vec![square("a"), square("b"), square("c"), square("d")];
    let corner = |child: BoxedView| Align::new(Alignment::TOP_LEFT).child(child);
    let wrap = SizedBox::new(100.0, 200.0).child(Wrap::new(four()).spacing(6.0).run_spacing(9.0));
    let reading = on(corner(wrap.boxed()), |t| t.explain(&find::id("a")));
    let (row, column) = (reading.row.expect("a line"), reading.column.expect("runs"));
    assert_eq!((sizes(&row), row.at), (vec![6.0], 0));
    assert_eq!((sizes(&column), column.at), (vec![9.0], 0));
    assert_eq!(kinds(&row.gaps[0]), [("RenderWrap", 6.0)]);

    let row = Row::new(four()).spacing(5.0);
    let mirrored = Directionality::new(TextDirection::Rtl, row);
    let row = on(mirrored, |t| t.explain(&find::id("a"))).row;
    let row = row.expect("a row");
    assert_eq!((sizes(&row), row.at), (vec![5.0; 3], 3));

    let badge = Positioned::new(SizedBox::new(10.0, 10.0).child(square("badge")))
        .left(35.0)
        .top(0.0);
    let hidden = Positioned::new(Opacity::new(0.0).child(square("ghost")))
        .left(60.0)
        .top(0.0);
    let stack = Stack::new((
        Positioned::new(square("a")).left(0.0).top(0.0),
        badge,
        hidden,
    ));
    let reading = on(corner(stack.boxed()), |t| t.explain(&find::id("a")));
    assert!(
        reading.row.is_none() && reading.column.is_none(),
        "{reading:#?}"
    );
}

/// Of a long list the eight on either side are told of, and the place among them.
#[test]
fn a_long_row_is_told_of_near_the_element() {
    const NAMES: [&str; 30] = [
        "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29",
    ];
    let small = |name| Transform::scale(0.1, 0.1).child(square(name)).boxed();
    let row = SizedBox::new(400.0, 40.0).child(Stack::new(
        (0..30)
            .map(|at| {
                Positioned::new(small(NAMES[at]))
                    .left(f64::from(u8::try_from(at).expect("few")) * 12.0)
                    .top(0.0)
            })
            .collect::<Vec<_>>(),
    ));
    let row = on(row, |t| t.explain(&find::id("15"))).row;
    let row = row.expect("a row");
    assert_eq!((row.gaps.len(), row.at), (16, 8));
    assert!(
        row.usual.is_some_and(|usual| is_near(usual, 8.0)),
        "{row:#?}"
    );
}

/// Against another element the distance is between the two as they are drawn, whichever holds the
/// other, and says the same from either side.
#[test]
fn an_element_stands_against_another() {
    let row = Row::new((
        square("a"),
        spacer(8.0),
        Column::new((square("b"), spacer(1.0), square("c"))),
    ));
    let (there, back) = on(row, |t| {
        let (a, c) = (find::id("a"), find::id("c"));
        (t.explain_against(&c, &a), t.explain_against(&a, &c))
    });
    let (there, back) = (there.placed.expect("drawn"), back.placed.expect("drawn"));
    assert_eq!((there.right, there.down), (48.0, -89.0));
    assert_eq!((back.right, back.down), (-48.0, 89.0));
    assert_eq!(there.insets.left, 48.0);
    for placed in [&there, &back] {
        let right: f64 = placed.shifts.iter().map(|shift| shift.right).sum();
        let down: f64 = placed.shifts.iter().map(|shift| shift.down).sum();
        assert!(
            is_near(right, placed.right) && is_near(down, placed.down),
            "{placed:#?}"
        );
    }
}

/// Against what holds it, or against a part of itself, an element with no drawing of its own is its
/// laid-out box, not the box of the part.
#[test]
fn an_element_stands_against_what_holds_it() {
    let room = Semantics::new()
        .container(true)
        .identifier("room")
        .label("Room")
        .child(Padding::only(10.0, 0.0, 0.0, 0.0).child(square("a")));
    let screen = Align::new(Alignment::TOP_LEFT).child(room);
    let (inside, around) = on(screen, |t| {
        let (a, room) = (find::id("a"), find::id("room"));
        (t.explain_against(&a, &room), t.explain_against(&room, &a))
    });
    let (inside, around) = (inside.placed.expect("drawn"), around.placed.expect("drawn"));
    assert_eq!((inside.right, inside.insets.left), (5.0, 10.0));
    assert_eq!((around.right, around.insets.left), (-5.0, -10.0));
    assert_eq!(inside.shifts[0].by.kind, "RenderPadding");
}

/// What a render object draws beside what it holds, or for the eye alone, is no box around it: a
/// scroll bar's thumb, a shadow, words with an icon among them.
#[test]
fn only_a_box_drawn_around_a_thing_is_its_box() {
    let list = ListView::new(40.0, (0..20).map(|_| spacer(1.0)).collect::<Vec<_>>());
    let list = Stack::new((list, Positioned::new(square("a")).left(20.0).top(10.0)));
    let barred = ColoredBox::new(Color::BLACK).child(Scrollbar::new(list).thumb_visibility(true));
    let reading = on(barred, |t| t.explain(&find::id("a")));
    let placed = reading.placed.expect("a drawn square");
    assert_eq!(placed.against.kind, "RenderDecoratedBox", "{placed:#?}");
    assert_eq!((placed.insets.left, placed.insets.top), (20.0, 10.0));

    let shadow = BoxShadow::new(Color::BLACK, Offset::new(0.0, 30.0), 8.0, 0.0);
    let card = BoxDecoration::with_color(Color::WHITE).set_box_shadow(Some(vec![shadow]));
    let card = DecoratedBox::new(card).child(Center::new().child(Text::new("Save")));
    let reading = on(button("Go", card), |t| t.explain(&find::id("Go")));
    let placed = reading.placed.expect("a drawn label");
    assert_eq!((placed.around.height, placed.down), (60.0, 0.0));

    let mut words = InlineContentBuilder::new();
    let icon = SizedBox::new(10.0, 10.0).child(ColoredBox::new(Color::WHITE));
    words.widget(icon).text("Save");
    let words = Center::new().child(Text::rich(words.build()));
    let reading = on(button("Go", words), |t| t.explain(&find::id("Go")));
    let placed = reading.placed.expect("a drawn label");
    assert_eq!(placed.content.kind, "RenderParagraph");
    assert!(placed.rect.width > 35.0, "icon and words: {placed:#?}");
    assert!(is_near(placed.right, 0.0), "{placed:#?}");
}

/// A card is the box around what scrolls in it, however long that is, and as high as it is drawn:
/// its neighbours stand beside the card and not beside the last row.
#[test]
fn a_card_is_as_large_as_what_it_shows_of_a_long_list() {
    let rows = ListView::new(
        40.0,
        (0..20)
            .map(|_| {
                ColoredBox::new(Color::rgb(0, 90, 0)).child(Center::new().child(Text::new("row")))
            })
            .collect::<Vec<_>>(),
    );
    let card = ColoredBox::new(Color::WHITE).child(Padding::all(5.0).child(rows));
    let card = SizedBox::new(200.0, 100.0).child(card);
    let card = Semantics::new()
        .container(true)
        .identifier("card")
        .label("Card")
        .child(card);
    let screen = Column::new((card, spacer(1.0), square("b"))).spacing(3.0);
    let reading = on(screen, |t| t.explain(&find::id("card")));
    assert_eq!((reading.rect.width, reading.rect.height), (200.0, 100.0));
    let placed = reading.placed.expect("drawn rows");
    assert_eq!(placed.around.height, 100.0);
    // The words of the rows, up to where the viewport ends.
    assert_eq!(placed.insets.bottom, 5.0, "{placed:#?}");
    assert_eq!(sizes(&reading.column.expect("a column")), [7.0]);
}

/// Of many shares in one distance the largest are told of, wherever they stand among the others.
#[test]
fn the_largest_shares_are_told_of() {
    let one = |child: BoxedView| Padding::only(2.0, 0.0, 0.0, 0.0).child(child).boxed();
    let square = SizedBox::new(10.0, 10.0)
        .child(ColoredBox::new(Color::WHITE))
        .boxed();
    let many = (0..14).fold(square, |child, _| one(child));
    let far = Padding::only(60.0, 0.0, 0.0, 0.0).child(many);
    let reading = on(button("Go", far), |t| t.explain(&find::id("Go")));
    let shifts = reading.placed.expect("a drawn square").shifts;
    assert_eq!(shifts.len(), LayoutPart::MAX_TERMS);
    assert!(
        shifts.iter().any(|shift| is_near(shift.right, 30.0)),
        "{shifts:#?}"
    );
}

/// Draws a line and a ring, both in no colour.
#[derive(Debug)]
struct Unseen;

impl CustomPainter for Unseen {
    fn paint(&self, ctx: &mut CustomPaintContext<'_>) {
        let box_of = |inset: f64| Rect::from_ltrb(inset, inset, 4.0 - inset, 40.0 - inset);
        let ring = |inset: f64| RRect::from_rect(box_of(inset));
        let none = Paint::fill(Color::TRANSPARENT);
        let canvas = ctx.canvas();
        canvas.draw_line(Point::new(0.0, 0.0), Point::new(4.0, 40.0), &none);
        canvas.draw_drrect(ring(0.0), ring(1.0), &none);
    }

    fn should_repaint(&self, _old: &dyn CustomPainter) -> bool {
        false
    }
}

/// A gap is kept by what stands in it: not by a spacer of another line, nor by a layer that lies
/// under all of it and draws nothing. A transparent text is no neighbour.
#[test]
fn a_gap_is_kept_by_what_stands_in_it() {
    let line = || vec![square("a"), spacer(8.0), square("b")];
    let two_lines = line()
        .into_iter()
        .chain(vec![square("c"), spacer(8.0), square("d")]);
    let wrap = SizedBox::new(90.0, 200.0).child(Wrap::new(two_lines.collect::<Vec<_>>()));
    let wrap = Align::new(Alignment::TOP_LEFT).child(wrap);
    let row = on(wrap, |t| t.explain(&find::id("a"))).row.expect("a line");
    assert_eq!(kinds(&row.gaps[0]), [("RenderConstrainedBox", 8.0)]);

    let stack = Stack::new((
        Positioned::new(square("a")).left(0.0).top(0.0),
        Positioned::new(SizedBox::new(300.0, 200.0))
            .left(0.0)
            .top(0.0),
        Positioned::new(square("b")).left(48.0).top(0.0),
    ));
    let row = on(stack, |t| t.explain(&find::id("a")))
        .row
        .expect("a line");
    assert_eq!(kinds(&row.gaps[0]), [("RenderStack", 8.0)]);

    let unseen = Text::new("x").style(TextStyle::new().with_color(Color::TRANSPARENT));
    let row = Row::new((square("a"), unseen, square("b")));
    let row = on(row, |t| t.explain(&find::id("a"))).row.expect("a row");
    assert_eq!(row.gaps.len(), 1, "{row:#?}");
    assert_eq!(row.gaps[0].parts[0].by.kind, "RenderParagraph");

    // What a viewport shows ends where it does, not where its content would.
    let long = ColoredBox::new(Color::WHITE).child(SizedBox::new(40.0, 800.0));
    let view = SizedBox::new(40.0, 100.0).child(SingleChildScrollView::new().child(long));
    let below = Column::new((view, square("b"))).spacing(8.0);
    let column = on(below, |t| t.explain(&find::id("b")))
        .column
        .expect("a column");
    assert_eq!(kinds(&column.gaps[0]), [("RenderFlex", 8.0)]);

    // What is drawn in no colour is no neighbour.
    let side = BorderSide::new(Color::TRANSPARENT, 1.0, BorderStyle::Solid);
    let unseen = BoxDecoration::new().set_border(Some(Border::all(side)));
    let line = CustomPaint::new()
        .painter(Unseen)
        .child(DecoratedBox::new(unseen).child(SizedBox::new(4.0, 40.0)));
    let row = Row::new((square("a"), line, square("b")));
    let row = on(row, |t| t.explain(&find::id("a"))).row.expect("a row");
    assert_eq!(sizes(&row), [4.0], "{row:#?}");
}

/// How a field is configured is told by its measures: where the caret stands in it says how long
/// the password is.
#[test]
fn no_count_of_a_field_is_told() {
    let text = TextEditingController::with_text("hunter2");
    let field = EditableText::new(text, FocusNode::with_debug_label("field"));
    let face = ColoredBox::new(Color::WHITE).child(SizedBox::new(200.0, 40.0).child(field));
    let named = Semantics::new()
        .container(true)
        .identifier("field")
        .child(face);
    let reading = on(Center::new().child(named), |t| {
        t.explain(&find::id("field"))
    });
    let placed = reading.placed.as_ref().expect("a drawn text");
    assert_eq!(placed.content.kind, "RenderEditable", "{placed:#?}");
    assert!(placed.content.set.contains("caret_width"), "{placed:#?}");
    let json = serde_json::to_string(&reading).expect("an answer is JSON");
    assert!(
        !json.contains("offset") && !json.contains("selection"),
        "{json}"
    );
}

/// A popup's content is explained as the window's is, at its own scale whatever scales the window
/// around it, and is no part of what it hangs from; while that fades away it still has a place.
#[test]
fn a_content_on_a_popup_is_explained() {
    let page = || {
        let popup = IdMint::<PopupId>::new().next().expect("an id");
        let face = Padding::only(16.0, 0.0, 4.0, 0.0).child(Center::new().child(Text::new("Go")));
        let child = Child::some(button("Go", face));
        Padding::only(30.0, 20.0, 0.0, 0.0).child(Page { popup, child })
    };
    type Around = fn(BoxedView) -> BoxedView;
    let arounds: [Around; 2] = [
        |page| page,
        |page| {
            Transform::scale(0.5, 0.5)
                .alignment(Alignment::TOP_LEFT)
                .child(page)
                .boxed()
        },
    ];
    for around in arounds {
        let reading = on(around(page().boxed()), |t| t.explain(&find::id("Go")));
        assert_eq!((reading.rect.width, reading.rect.height), (200.0, 60.0));
        let placed = reading.placed.expect("a drawn face");
        assert!(is_near(placed.right, 6.0), "{placed:#?}");
    }

    let faded = Opacity::new(0.0)
        .always_include_semantics(true)
        .child(page());
    let screen = Stack::new((Positioned::new(square("a")).left(0.0).top(0.0), faded));
    let read = on(screen, |t| {
        t.try_explain_against(&find::id("Go"), &find::id("a"))
    });
    match read {
        Ok(reading) => assert_eq!(reading.placed.expect("drawn").insets.left, 30.0),
        // The group may leave the popup out of the paint with it.
        Err(TestError::NotActionable { check, .. }) => {
            assert_eq!(check, Some(ActionabilityCheck::Visible));
        }
        Err(other) => panic!("{other:?}"),
    }
}

/// Whatever is nested in whatever, the terms add up to the distance.
#[test]
fn the_terms_add_up_however_the_wrappers_nest() {
    type Wrapper = fn(BoxedView) -> BoxedView;
    let wrappers: [Wrapper; 6] = [
        |child| Padding::only(3.0, 7.0, 11.0, 1.0).child(child).boxed(),
        |child| Align::new(Alignment::BOTTOM_LEFT).child(child).boxed(),
        |child| Row::new((spacer(5.0), child)).boxed(),
        |child| Transform::scale(0.7, 1.2).child(child).boxed(),
        |child| Stack::new((Positioned::new(child).left(13.0).top(2.0),)).boxed(),
        |child| ColoredBox::new(Color::WHITE).child(child).boxed(),
    ];
    let square = || SizedBox::new(30.0, 10.0).child(ColoredBox::new(Color::BLACK));
    for outer in wrappers {
        for middle in wrappers {
            for inner in wrappers {
                let face = outer(middle(inner(square().boxed())));
                let reading = on(button("Go", face), |t| t.explain(&find::id("Go")));
                let placed = reading.placed.as_ref().expect("a drawn square");
                let right: f64 = placed.shifts.iter().map(|shift| shift.right).sum();
                let down: f64 = placed.shifts.iter().map(|shift| shift.down).sum();
                // Each term is rounded, and one under a twentieth of a pixel is left out.
                assert!(
                    (right - placed.right).abs() < 0.2 && (down - placed.down).abs() < 0.2,
                    "{right}, {down}: {reading:#?}"
                );
            }
        }
    }
}

/// A child far down a list is told of where it is laid out, below what the list shows.
#[test]
fn a_child_scrolled_out_of_a_list_is_told_of_where_it_stands() {
    let list = ListView::new(
        40.0,
        vec![square("a"), square("b"), square("c"), square("d")],
    );
    let list = SizedBox::new(40.0, 40.0).child(list);
    let screen = Align::new(Alignment::TOP_LEFT).child(list);
    let reading = on(screen, |t| t.explain(&find::id("d")));
    assert_eq!(reading.rect.y, 120.0);
    let column = reading.column.expect("a column");
    assert_eq!((sizes(&column), column.at), (vec![0.0; 3], 3));
}

/// An element the frame leaves out is refused by its name, as what is asked about and as what it
/// is held against.
#[test]
fn an_element_the_frame_does_not_show_is_refused() {
    let ghost = Opacity::new(0.0)
        .always_include_semantics(true)
        .child(square("ghost"));
    on(Row::new((square("a"), ghost)), |t| {
        let asked = [
            t.try_explain(&find::id("ghost")),
            t.try_explain_against(&find::id("a"), &find::id("ghost")),
            t.try_explain_against(&find::id("ghost"), &find::id("a")),
        ];
        for read in asked {
            let Err(TestError::NotActionable { find, check, .. }) = read else {
                panic!("{read:?}");
            };
            assert_eq!(*find, Locator::identifier("ghost"));
            assert_eq!(check, Some(ActionabilityCheck::Visible));
        }
    });
}

/// What a test expects of a place holds or fails with the numbers and with whose doing they are.
#[test]
fn a_test_expects_a_label_in_the_centre_and_even_gaps() {
    let pad = |left: f64, top: f64| {
        Padding::only(left, top, 0.0, 0.0).child(Center::new().child(Text::new("Go")))
    };
    let empty = RawButton::new(spacer(8.0))
        .identifier("a")
        .on_pressed(|_| {});
    let empty = Center::new().child(empty);
    let centred: [(BoxedView, &[&str]); 4] = [
        (button("a", pad(0.0, 0.0)), &[]),
        // Its letters are a little above the middle of its lines.
        (button("a", pad(0.0, 1.2)), &[]),
        (
            button("a", pad(12.0, 0.0)),
            &[
                "is not in the centre of the box drawn around it",
                "6 right by RenderPadding",
                "padding=left 12",
                "scenario_layout.rs:",
            ],
        ),
        (empty.boxed(), &["nothing in it is drawn"]),
    ];
    let a = find::id("a");
    for (screen, said) in centred {
        failed_with(
            said,
            &on(screen, |t| t.try_expect_centred(&a).map_err(text)),
        );
    }
    let row = |last: f64| {
        let of = vec![
            square("a"),
            spacer(8.0),
            square("b"),
            spacer(last),
            square("c"),
        ];
        Row::new(of).boxed()
    };
    let even: [(BoxedView, &[&str]); 4] = [
        (row(8.0), &[]),
        (row(8.4), &[]),
        (
            row(12.0),
            &[
                "does not stand among neighbours with even gaps",
                "gaps 8, 12",
                "12 RenderConstrainedBox",
            ],
        ),
        (
            Row::new(vec![square("a"), square("b")]).boxed(),
            &["even gaps"],
        ),
    ];
    for (screen, said) in even {
        failed_with(
            said,
            &on(screen, |t| t.try_expect_even_gaps(&a).map_err(text)),
        );
    }
}

fn text(error: TestError) -> String {
    error.to_string()
}

/// `outcome` failed with every part of `said`, and held where there is none.
fn failed_with(said: &[&str], outcome: &Result<(), String>) {
    assert_eq!(outcome.is_err(), !said.is_empty(), "{said:?}: {outcome:?}");
    for part in said {
        assert!(
            outcome.as_ref().is_err_and(|error| error.contains(part)),
            "{part}: {outcome:?}"
        );
    }
}
