//! What a [`Text`] does with a text its box cannot show (ADR-0503): the part each
//! [`TextOverflow`] shows, the lines an ellipsis keeps in a low box, and the links that are left.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::Size;
use flui_objects::RenderParagraph;
use flui_painting::typography::{Hyphens, TextAlign, TextOverflow, TextSpan, TextStyle, TextWrap};
use flui_protocol::audit::AuditRule;
use flui_testing::fixture::Constrain;
use flui_testing::scenario::matcher::exists;
use flui_testing::scenario::{Tester, find};
use flui_view::IntoView;
use flui_widgets::{AnimatedDefaultTextStyle, DefaultTextStyle, RichText, Text};

const NAME: &str = "Quarterly report for the board.pdf";

const EVERY: [TextOverflow; 5] = [
    TextOverflow::Visible,
    TextOverflow::Clip,
    TextOverflow::Ellipsis,
    TextOverflow::StartEllipsis,
    TextOverflow::MiddleEllipsis,
];

/// What the one paragraph of a window shows: its size, its text with a `…` for each range an
/// ellipsis stands for, and how many lines it has.
fn shown(t: &mut Tester) -> (Size, String, usize) {
    let mut all = t.frame().read_all::<RenderParagraph, _>(|paragraph| {
        let painter = paragraph.painter();
        let text = painter.text().expect("a paragraph has a text");
        let mut text = text.to_plain_text().to_string();
        let hidden: Vec<Range<usize>> = painter.hidden_text().collect();
        for range in hidden.into_iter().rev() {
            text.replace_range(range, "…");
        }
        (text, painter.line_metrics().len())
    });
    assert_eq!(all.len(), 1, "one paragraph: {all:?}");
    let (geometry, (text, lines)) = all.remove(0);
    let size = geometry.size.expect("the paragraph is laid out");
    (size, text, lines)
}

/// `text` in a box of at most `width` by `height`.
fn page(text: impl IntoView, width: f64, height: f64) -> Constrain {
    Constrain::loose(Size::new(width, height)).child(text)
}

/// A text of one line shows the part its overflow names and is as wide as its box allows; its
/// label is the whole text under each. Given room, each shows all of it.
#[test]
fn a_text_shows_the_part_its_overflow_names() {
    let name = |overflow| Text::new(NAME).wrap(TextWrap::NoWrap).overflow(overflow);
    for overflow in EVERY {
        let mut t = Tester::mount(page(name(overflow), 1_000.0, 100.0));
        let (whole, text, _) = shown(&mut t);
        assert_eq!(text, NAME, "{overflow:?} with room");

        let narrow = (whole.width * 0.6).floor();
        t.replace_root(page(name(overflow), narrow, 100.0));
        t.settle();
        let (size, text, lines) = shown(&mut t);
        assert_eq!(lines, 1, "{overflow:?}: {text}");
        assert_eq!(size.height, whole.height, "{overflow:?}: {text}");
        assert!(size.width <= narrow, "{overflow:?}: {size:?} in {narrow}");
        let cut = text.split_once('…');
        match overflow {
            TextOverflow::Ellipsis => {
                let (start, end) = cut.expect("an ellipsis");
                assert!(!start.is_empty() && NAME.starts_with(start), "{text}");
                assert_eq!(end, "");
            }
            TextOverflow::StartEllipsis => {
                let (start, end) = cut.expect("an ellipsis");
                assert_eq!(start, "");
                assert!(end.len() >= ".pdf".len() && NAME.ends_with(end), "{text}");
            }
            TextOverflow::MiddleEllipsis => {
                let (start, end) = cut.expect("an ellipsis");
                assert!(!start.is_empty() && NAME.starts_with(start), "{text}");
                assert!(end.len() >= ".pdf".len() && NAME.ends_with(end), "{text}");
            }
            _ => assert_eq!(text, NAME, "{overflow:?} leaves nothing out"),
        }
        t.expect(&find::text(NAME), exists());
        let broken = match overflow {
            TextOverflow::Visible => Some(AuditRule::ContentOverflow),
            TextOverflow::Clip => Some(AuditRule::TextCut),
            _ => None,
        };
        if let Some(rule) = broken {
            t.expect_finding(rule, "the text is wider than its box");
        }
        t.finish();
    }
}

/// A text that wraps in a box high for two lines and a half keeps two under an ellipsis, with no
/// line limit named, and all of them where it is clipped; a limit below what the box holds is
/// kept to.
#[test]
fn an_ellipsis_keeps_the_lines_its_box_is_high_for() {
    let mut t = Tester::mount(page(Text::new(NAME).wrap(TextWrap::NoWrap), 1_000.0, 100.0));
    let (line, ..) = shown(&mut t);
    let (width, height) = (line.width / 4.0, line.height * 2.5);
    let mut lines = |text: Text| {
        t.replace_root(page(text, width, height));
        t.settle();
        let (size, text, lines) = shown(&mut t);
        assert!(size.height <= height, "{size:?} in {height}");
        (lines, text.contains('…'))
    };
    let (all, cut) = lines(Text::new(NAME).overflow(TextOverflow::Clip));
    assert!(all > 3 && !cut, "{all} lines, cut: {cut}");
    let ellipsis = || Text::new(NAME).overflow(TextOverflow::Ellipsis);
    assert_eq!(lines(ellipsis()), (2, true));
    assert_eq!(lines(ellipsis().max_lines(1)), (1, true));
    assert_eq!(lines(ellipsis().max_lines(9)), (2, true));
    t.finish();
}

/// The keyboard stops at the links a text shows: not at one an ellipsis stands for, nor at one
/// the edge of its box cuts off, and at both once the box has room for them.
#[test]
fn the_keyboard_stops_at_the_links_a_cut_text_shows() {
    let opened = Rc::new(RefCell::new(BTreeSet::new()));
    let text = |overflow| {
        let record = Rc::clone(&opened);
        let spans = TextSpan::new("")
            .with_child(TextSpan::new("first").with_link("app://first"))
            .with_child(TextSpan::new(" and a long run of words before the "))
            .with_child(TextSpan::new("last").with_link("app://last"));
        Text::rich(spans)
            .wrap(TextWrap::NoWrap)
            .overflow(overflow)
            .on_link(move |_ctx, link| {
                record.borrow_mut().insert(link.to_string());
            })
    };
    for (overflow, stops) in [
        (TextOverflow::Visible, &["app://first", "app://last"][..]),
        (TextOverflow::Clip, &["app://first"]),
        (TextOverflow::Ellipsis, &["app://first"]),
        (TextOverflow::StartEllipsis, &["app://last"]),
        (TextOverflow::MiddleEllipsis, &["app://first", "app://last"]),
    ] {
        let mut t = Tester::mount(page(text(overflow), 200.0, 100.0));
        t.settle();
        t.press_keys(&["Tab", "Enter", "Tab", "Enter"]);
        assert!(opened.take().iter().eq(stops), "{overflow:?}");

        t.replace_root(page(text(overflow), 1_000.0, 100.0));
        t.settle();
        t.press_keys(&["Tab", "Enter", "Tab", "Enter"]);
        let both = ["app://first", "app://last"];
        assert!(opened.take().iter().eq(&both), "{overflow:?} with room");
        t.finish();
    }
}

/// A text that names no overflow takes the one of the style around it, as it takes the most lines;
/// one that names its own keeps it.
#[test]
fn a_text_takes_the_overflow_of_the_style_around_it() {
    let around = |text: Text| {
        let style = DefaultTextStyle::new(TextStyle::new(), text);
        page(
            style.overflow(TextOverflow::Ellipsis).max_lines(1),
            100.0,
            100.0,
        )
    };
    let text = |view| shown(&mut Tester::mount(view)).1;
    let cut = text(around(Text::new(NAME)));
    assert!(cut.ends_with('…'), "{cut}");
    let own = Text::new(NAME).overflow(TextOverflow::StartEllipsis);
    let cut = text(around(own));
    assert!(cut.starts_with('…'), "{cut}");
    let animated = AnimatedDefaultTextStyle::new(TextStyle::new(), Text::new(NAME));
    let animated = animated.overflow(TextOverflow::Ellipsis).max_lines(1);
    let cut = text(page(animated, 100.0, 100.0));
    assert!(cut.ends_with('…'), "{cut}");
}

/// A text that names no alignment takes the one of the style around it.
#[test]
fn a_text_takes_the_alignment_of_the_style_around_it() {
    let align = |text: Text| {
        let style = DefaultTextStyle::new(TextStyle::new(), text).text_align(TextAlign::End);
        let mut t = Tester::mount(style);
        let read = t
            .frame()
            .read_all::<RenderParagraph, _>(|paragraph| paragraph.painter().text_align());
        t.finish();
        read.into_iter().map(|(_, align)| align).collect::<Vec<_>>()
    };
    assert_eq!(align(Text::new(NAME)), [TextAlign::End]);
    let own = Text::new(NAME).align(TextAlign::Center);
    assert_eq!(align(own), [TextAlign::Center]);
}

/// A text broken at a soft hyphen is narrower by the hyphen where that is hidden, and laid out
/// again when it is shown.
#[test]
fn a_text_shows_or_hides_the_hyphen_it_breaks_at() {
    const WORD: &str = "inter\u{ad}national";
    let of_text = |hyphens| page(Text::new(WORD).hyphens(hyphens), 70.0, 100.0);
    let of_rich = |hyphens| {
        let text = RichText::new(TextSpan::new(WORD)).hyphens(hyphens);
        page(text.direction(TextDirection::Ltr), 70.0, 100.0)
    };
    for of in [&of_text as &dyn Fn(Hyphens) -> Constrain, &of_rich] {
        let mut t = Tester::mount(of(Hyphens::Hidden));
        let mut first_line = |hyphens| {
            t.replace_root(of(hyphens));
            t.settle();
            let mut all = t.frame().read_all::<RenderParagraph, _>(|paragraph| {
                let lines = paragraph.painter().line_metrics();
                assert_eq!(lines.len(), 2);
                lines[0].width
            });
            all.remove(0).1
        };
        let hidden = first_line(Hyphens::Hidden);
        let shown = first_line(Hyphens::Manual);
        assert!(
            shown > hidden + 1.0,
            "{shown} with a hyphen, {hidden} without"
        );
        assert_eq!(first_line(Hyphens::Hidden), hidden);
        t.finish();
    }
}
