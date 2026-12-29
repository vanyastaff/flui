//! Rows of the places a `RenderParagraph` and a `RenderEditable` publish as leaders (ADR-0553):
//! where each stands against the glyphs that are drawn, and what a repaint costs.

use std::ops::Range;
use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Rect, Size};
use flui_foundation::testing::heap::HeapCounts;
use flui_layer::{Layer, LayerLink, LeaderLayer, LeaderParts};
use flui_objects::{AnchoredText, FieldLines, RenderEditable, RenderParagraph, TextLeader};
use flui_painting::styling::Color;
use flui_painting::typography::{
    InlineSpan, PlaceholderAlignment, PlaceholderSpan, TextBox, TextOverflow, TextPosition,
    TextSpan, TextStyle, TextWrap,
};
use flui_rendering::RenderUpdateImpact;
use flui_rendering::constraints::BoxConstraints;
use flui_rendering::testing::{
    FrameRun, Probe as _, RenderTester, TreeNode, box_node, update_render_object,
};
use flui_rendering::view::{OffsetWriteCause, ScrollPosition};

const LTR: TextDirection = TextDirection::Ltr;
const RTL: TextDirection = TextDirection::Rtl;
const ROOMY: Size = Size::new(10_000.0, 10_000.0);

fn paragraph(text: &str) -> RenderParagraph {
    RenderParagraph::new(TextSpan::new(text), LTR)
}

fn framed(node: TreeNode, most: Size) -> FrameRun {
    RenderTester::mount(node.label("text"))
        .with_constraints(BoxConstraints::new(0.0, most.width, 0.0, most.height))
        .run_frame()
}

/// `paragraph` with `place` published under a link of its own, painted in a box of at most `most`.
fn with_place(
    mut paragraph: RenderParagraph,
    place: AnchoredText,
    most: Size,
) -> (FrameRun, LayerLink) {
    let link = LayerLink::new();
    let _ = paragraph.set_leaders(&[TextLeader::new(link, place)]);
    (framed(box_node(paragraph), most), link)
}

/// The leader the last frame has under `link`; `None` where it has none.
fn leader(run: &FrameRun, link: LayerLink) -> Option<LeaderLayer> {
    let tree = run.layer_tree().expect("the text is painted");
    tree.iter().find_map(|(_, node)| match node.layer() {
        Layer::Leader(leader) if leader.link() == link => Some(leader.clone()),
        _ => None,
    })
}

fn parts(leader: &LeaderLayer) -> &Arc<LeaderParts> {
    leader.parts().expect("a place in a text has its ends")
}

/// `part` of `leader` in the text's own space.
fn placed(leader: &LeaderLayer, part: &TextBox) -> Rect {
    part.rect.translate_offset(leader.offset())
}

fn assert_near(rect: Rect, expected: Rect, what: &str) {
    let near = |a: f64, b: f64| (a - b).abs() < 0.01;
    assert!(
        near(rect.left(), expected.left())
            && near(rect.top(), expected.top())
            && near(rect.right(), expected.right())
            && near(rect.bottom(), expected.bottom()),
        "{what}: {rect:?}, not {expected:?}"
    );
}

/// The boxes the paragraph of `run` draws the glyphs of `range` in.
fn glyphs(run: &FrameRun, range: Range<usize>) -> Vec<TextBox> {
    of_paragraph(run, |paragraph| {
        let painter = paragraph.painter();
        painter.boxes_for_selection(range.start, range.end)
    })
}

fn of_paragraph<R>(run: &FrameRun, read: impl FnOnce(&RenderParagraph) -> R) -> R {
    read(
        run.owner()
            .render_object::<RenderParagraph>(run.id("text"))
            .expect("a paragraph"),
    )
}

fn update<T: 'static>(run: &mut FrameRun, change: impl FnOnce(&mut T) -> RenderUpdateImpact) {
    let text = run.id("text");
    update_render_object::<T>(run.owner_mut(), text, change);
    run.pump();
}

/// How wide `text` is on one line.
fn width(text: &str) -> f64 {
    let run = framed(box_node(paragraph(text)), ROOMY);
    run.box_geometry(run.id("text")).width
}

/// A range has one box per stretch of a line, its rectangle is the least over them, and its ends
/// are the carets before its first glyph and after its last; a caret is both its ends and no box.
///
/// Fails where the parts stand in the text's space and not the leader's, or the end of a wrapped
/// range on the line after it.
pub(super) fn harness_paragraph_publishes_a_range_with_its_parts() {
    let text = "alpha beta gamma";
    let width = width("alpha beta") + 1.0;
    for (range, stretches) in [(6..10, 1), (6..16, 2), (6..11, 1)] {
        let place = AnchoredText::Range(range.clone());
        let (run, link) = with_place(paragraph(text), place, Size::new(width, 200.0));
        let leader = leader(&run, link).expect("the range is drawn");
        let drawn = glyphs(&run, range.clone());
        assert_eq!(drawn.len(), stretches, "{range:?}");
        let fragments: Vec<Rect> = parts(&leader)
            .fragments
            .iter()
            .map(|part| placed(&leader, part))
            .collect();
        assert_eq!(fragments.len(), stretches, "{range:?}");
        for (fragment, drawn) in fragments.iter().zip(&drawn) {
            assert_near(*fragment, drawn.rect, "a box");
        }
        let over = drawn.iter().map(|part| part.rect);
        let over = over.reduce(|over, rect| over.union(&rect));
        assert_near(leader.bounds(), over.expect("a box"), "the rectangle");
        let (first, last) = (drawn[0].rect, drawn[stretches - 1].rect);
        let start = placed(&leader, &parts(&leader).start);
        let end = placed(&leader, &parts(&leader).end);
        let at = |x: f64, line: Rect| Rect::from_ltrb(x, line.top(), x, line.bottom());
        assert_near(start, at(first.left(), first), "the start");
        assert_near(end, at(last.right(), last), "the end");
    }

    // The break after a range is not in it: the end stays on its line, in its run.
    let broken = "\nabc\nשלום";
    let (run, link) = with_place(paragraph(broken), AnchoredText::Range(0..5), ROOMY);
    let abc = leader(&run, link).expect("abc is drawn");
    let line = glyphs(&run, 1..4)[0].rect;
    assert_near(abc.bounds(), line, "between its breaks");
    let ends = parts(&abc);
    assert_eq!(placed(&abc, &ends.start).top(), line.top());
    assert_eq!(placed(&abc, &ends.end).top(), line.top());
    assert_eq!(ends.end.direction, LTR);
    let (run, link) = with_place(paragraph(broken), AnchoredText::Range(4..5), ROOMY);
    assert!(leader(&run, link).is_none(), "a break alone");

    let caret = AnchoredText::Caret(TextPosition::upstream(5));
    let (run, link) = with_place(paragraph(text), caret, Size::new(width, 200.0));
    let leader = leader(&run, link).expect("a caret is always somewhere");
    let word = glyphs(&run, 0..5)[0].rect;
    let expected = Rect::from_ltrb(word.right(), word.top(), word.right(), word.bottom());
    assert_near(leader.bounds(), expected, "the caret");
    let parts = parts(&leader);
    assert_eq!((parts.start, parts.fragments.len()), (parts.end, 0));
}

/// Each end has the direction of the run it stands in, so what hangs on the side that direction
/// leaves free covers no glyph of the range.
///
/// Fails where an end takes the paragraph's direction, or that of the run on its other side.
pub(super) fn harness_paragraph_ends_a_range_by_the_direction_of_its_runs() {
    let arabic = "سعر";
    let hebrew = "שלום";
    let number = format!("{arabic} 100");
    let tail = format!("total {hebrew}");
    for (text, base, range, start, end) in [
        ("alpha beta", LTR, 0..5, LTR, LTR),
        (arabic, RTL, 0..arabic.len(), RTL, RTL),
        (&*number, RTL, 0..number.len(), RTL, LTR),
        (&*number, RTL, 0..arabic.len(), RTL, RTL),
        (&*tail, LTR, 0..tail.len(), LTR, RTL),
        (&*tail, LTR, 0..5, LTR, LTR),
        (&*tail, LTR, 6..tail.len(), RTL, RTL),
    ] {
        let paragraph = RenderParagraph::new(TextSpan::new(text), base);
        let place = AnchoredText::Range(range.clone());
        let (run, link) = with_place(paragraph, place, ROOMY);
        let leader = leader(&run, link).expect("the range is drawn");
        let ends = parts(&leader);
        assert_eq!(
            (ends.start.direction, ends.end.direction),
            (start, end),
            "{range:?} of {text:?}"
        );
        // The run the end stands in lies on the side its direction comes from.
        let caret = placed(&leader, &ends.end).left();
        let from = glyphs(&run, range.clone())
            .into_iter()
            .filter(|part| part.direction == end)
            .map(|part| part.rect)
            .any(|run| match end {
                RTL => (run.left() - caret).abs() < 0.01,
                _ => (run.right() - caret).abs() < 0.01,
            });
        assert!(from, "{range:?} of {text:?} ends at {caret}");
    }

    // Past the last line kept, the end stands behind that line's last character, in its run.
    for (text, base, direction) in [("שלום\nabc", LTR, RTL), ("abc\nשלום", RTL, LTR)] {
        let kept = RenderParagraph::new(TextSpan::new(text), base).with_max_lines(Some(1));
        let place = AnchoredText::Range(0..text.len());
        let (run, link) = with_place(kept, place, ROOMY);
        let leader = leader(&run, link).expect("the first line is drawn");
        let end = parts(&leader).end;
        assert_eq!(end.direction, direction, "{text:?}");
        let line = leader.bounds();
        let side = if direction == RTL {
            line.left()
        } else {
            line.right()
        };
        let at = placed(&leader, &end).left();
        assert!(
            (at - side).abs() < 0.01,
            "{text:?} ends at {at}, not {side}"
        );
    }

    // A caret in a right-to-left text says so with no range beside it, and so does one in no text.
    for (text, at) in [(arabic, 0), (arabic, arabic.len()), ("", 0)] {
        let paragraph = RenderParagraph::new(TextSpan::new(text), RTL);
        let caret = AnchoredText::Caret(TextPosition::upstream(at));
        let (run, link) = with_place(paragraph, caret, ROOMY);
        let leader = leader(&run, link).expect("a caret is always somewhere");
        assert_eq!(parts(&leader).end.direction, RTL, "{at} of {text:?}");
    }
}

/// An end inside a grapheme moves to its start and one past the text to its end, and a range that
/// holds nothing is no place.
///
/// Fails where a range is measured at the bytes it was given.
pub(super) fn harness_paragraph_places_a_range_on_its_graphemes() {
    let family = "👨‍👩‍👧";
    let text = format!("a{family}b");
    let after = 1 + family.len();
    for (given, whole) in [
        (1..after, Some(1..after)),
        (4..after, Some(1..after)),
        (0..5, Some(0..1)),
        (after..1000, Some(after..after + 1)),
        (3..9, None),
        (2..2, None),
        (500..1000, None),
        (after..1, None),
    ] {
        let place = AnchoredText::Range(given.clone());
        let (run, link) = with_place(paragraph(&text), place, ROOMY);
        let bounds = leader(&run, link).map(|leader| leader.bounds());
        match (bounds, whole) {
            (Some(bounds), Some(whole)) => {
                assert_near(bounds, glyphs(&run, whole)[0].rect, &format!("{given:?}"));
            }
            (bounds, whole) => assert_eq!(bounds.is_some(), whole.is_some(), "{given:?}"),
        }
    }
}

/// A range the box cuts is as large as what is shown of it, and one it shows nothing of is no
/// place: not past the last line kept, not behind an ellipsis, not past the side.
///
/// Fails where another overflow keeps the places of the one before, or a hidden range stands at
/// the ellipsis.
pub(super) fn harness_paragraph_publishes_what_its_box_shows_of_a_range() {
    let text = "alpha beta gamma";
    let words = [0..5, 6..10, 11..16];
    let links = [(); 3].map(|()| LayerLink::new());
    let led = |mut paragraph: RenderParagraph, most: Size| {
        let leaders = [0, 1, 2].map(|word| {
            let range = AnchoredText::Range(words[word].clone());
            TextLeader::new(links[word], range)
        });
        let _ = paragraph.set_leaders(&leaders);
        framed(box_node(paragraph), most)
    };
    let widths = |run: &FrameRun| links.map(|link| leader(run, link).map(|at| at.size().width));

    let whole = led(paragraph(text).with_wrap(TextWrap::NoWrap), ROOMY);
    let [Some(alpha), Some(beta), Some(gamma)] = widths(&whole) else {
        panic!("a text in room of its own shows every word");
    };
    let cut = leader(&whole, links[1]).expect("beta").bounds().left() + beta / 2.0;
    let most = Size::new(cut, 200.0);

    let unwrapped = paragraph(text).with_wrap(TextWrap::NoWrap);
    let mut run = led(unwrapped.with_overflow(TextOverflow::Visible), most);
    assert_eq!(widths(&run), [Some(alpha), Some(beta), Some(gamma)]);
    update::<RenderParagraph>(&mut run, |text| text.set_overflow(TextOverflow::Clip));
    let [Some(first), Some(half), None] = widths(&run) else {
        panic!("the box cuts beta and shows no gamma: {:?}", widths(&run));
    };
    assert_eq!(first, alpha);
    assert!((half - beta / 2.0).abs() < 0.01, "{half} of {beta}");
    update::<RenderParagraph>(&mut run, |text| text.set_overflow(TextOverflow::Visible));
    assert_eq!(widths(&run), [Some(alpha), Some(beta), Some(gamma)]);

    let kept = paragraph(text)
        .with_overflow(TextOverflow::Ellipsis)
        .with_max_lines(Some(1));
    let run = led(kept, most);
    let hidden = of_paragraph(&run, |text| text.painter().hidden_text().next());
    let hidden = hidden.expect("the line ends in an ellipsis");
    assert!(hidden.start <= 11, "gamma is behind it: {hidden:?}");
    assert_eq!(widths(&run)[2], None);
    assert_eq!(widths(&run)[0], Some(alpha));

    let within_beta = Size::new(width("alpha be…") + 0.5, 200.0);
    // Of a word partly behind it, the ellipsis is shown whole, however much else it hides.
    for rest in [
        "",
        " and very much more of the text than the line has room for",
    ] {
        let long = format!("{text}{rest}");
        let kept = paragraph(&long)
            .with_wrap(TextWrap::NoWrap)
            .with_overflow(TextOverflow::Ellipsis)
            .with_max_lines(Some(1));
        let run = led(kept, within_beta);
        let hidden = of_paragraph(&run, |text| text.painter().hidden_text().next());
        let hidden = hidden.expect("the line ends in an ellipsis");
        assert!(hidden.start > 6 && hidden.start < 10, "in beta: {hidden:?}");
        let ellipsis = glyphs(&run, hidden)[0].rect;
        let beta = leader(&run, links[1]).expect("some of beta is shown");
        assert!((beta.bounds().right() - ellipsis.right()).abs() < 0.01);
        let end = placed(&beta, &parts(&beta).end).left();
        assert!((end - ellipsis.right()).abs() < 0.01, "{end}, {ellipsis:?}");
    }

    // A line cut before the word: the break after the word is no glyph of it.
    let lines = paragraph("aaaa bbbb\ncccc dddd").with_wrap(TextWrap::NoWrap);
    let most = Size::new(width("aaaa"), 200.0);
    let place = AnchoredText::Range(5..10);
    let (run, link) = with_place(lines.with_overflow(TextOverflow::Ellipsis), place, most);
    assert!(leader(&run, link).is_none(), "bbbb is behind the ellipsis");

    // Blanks past the ellipsis are no glyph either.
    let blank = paragraph("aaaa bbbb\n ").with_wrap(TextWrap::NoWrap);
    let place = AnchoredText::Range(5..11);
    let (run, link) = with_place(blank.with_overflow(TextOverflow::Ellipsis), place, most);
    assert!(leader(&run, link).is_none(), "a blank line is no glyph");

    // A range that starts behind an ellipsis and goes on after it starts before the ellipsis.
    let lines = paragraph("aaaa bbbb\ncc").with_wrap(TextWrap::NoWrap);
    let place = AnchoredText::Range(7..12);
    let (run, link) = with_place(lines.with_overflow(TextOverflow::Ellipsis), place, most);
    let hidden = of_paragraph(&run, |text| text.painter().hidden_text().next());
    let hidden = hidden.expect("the first line ends in an ellipsis");
    assert!(hidden.start < 7, "the range starts in it: {hidden:?}");
    let ellipsis = glyphs(&run, hidden)[0].rect;
    let at = leader(&run, link).expect("cc is shown");
    let start = placed(&at, &parts(&at).start);
    assert!((start.left() - ellipsis.left()).abs() < 0.01, "{start:?}");
    let first = placed(&at, &parts(&at).fragments[0]);
    assert_near(first, ellipsis, "the ellipsis whole");

    // A word the side cuts to a rounding is not shown.
    let sliver = glyphs(&whole, 6..10)[0].rect.left() + 0.001;
    let clipped = paragraph(text)
        .with_wrap(TextWrap::NoWrap)
        .with_overflow(TextOverflow::Clip);
    assert_eq!(widths(&led(clipped, Size::new(sliver, 200.0)))[1], None);

    let first_line = paragraph(text)
        .with_overflow(TextOverflow::Clip)
        .with_max_lines(Some(1));
    let run = led(first_line, Size::new(cut, 200.0));
    assert_eq!(widths(&run)[2], None, "past the last line kept");
}

/// What stands around a place does not decide it: another place that is nowhere, an ellipsis
/// before it or on the line above, the other direction beside its end, a child in the text.
///
/// Fails where a place that is nowhere ends the walk, an ellipsis beside a range counts as in it,
/// or a paragraph that clips a text with a child publishes nothing.
pub(super) fn harness_paragraph_places_a_range_whatever_stands_beside_it() {
    let link = LayerLink::new();
    let mut two = paragraph("alpha beta");
    let _ = two.set_leaders(&[
        TextLeader::new(LayerLink::new(), AnchoredText::Range(3..3)),
        TextLeader::new(link, AnchoredText::Range(6..10)),
    ]);
    let run = framed(box_node(two), ROOMY);
    let beta = leader(&run, link).expect("beta, after a place that is nowhere");
    assert_near(beta.bounds(), glyphs(&run, 6..10)[0].rect, "beta");

    let blank = AnchoredText::Range(5..6);
    let (run, link) = with_place(paragraph("alpha beta"), blank, ROOMY);
    let blank = leader(&run, link).expect("a blank is drawn as wide as it is");
    assert_near(blank.bounds(), glyphs(&run, 5..6)[0].rect, "the blank");

    let text = "alpha beta gamma";
    let cut = || {
        paragraph(text)
            .with_wrap(TextWrap::NoWrap)
            .with_max_lines(Some(1))
            .with_overflow(TextOverflow::StartEllipsis)
    };
    let most = Size::new(width("…ta gamma") + 0.5, 200.0);
    let hidden = of_paragraph(&framed(box_node(cut()), most), |text| {
        text.painter().hidden_text().next()
    });
    let hidden = hidden.expect("the line starts with an ellipsis");
    assert!((1..11).contains(&hidden.end), "{hidden:?}");
    for start in [hidden.end, 11] {
        let (run, link) = with_place(cut(), AnchoredText::Range(start..16), most);
        let rest = leader(&run, link).expect("the end of the line is shown");
        assert_near(rest.bounds(), glyphs(&run, start..16)[0].rect, "the rest");
    }

    let lines = paragraph("aaaa bbbb\ncccc dddd")
        .with_wrap(TextWrap::NoWrap)
        .with_overflow(TextOverflow::Ellipsis);
    let most = Size::new(width("aaaa"), 200.0);
    let (run, link) = with_place(lines, AnchoredText::Range(15..19), most);
    let hidden = of_paragraph(&run, |text| text.painter().hidden_text().count());
    assert_eq!(hidden, 2, "premise: each line ends in an ellipsis");
    assert!(leader(&run, link).is_none(), "dddd is behind the second");

    let (run, link) = with_place(paragraph("abcשלום"), AnchoredText::Range(0..3), ROOMY);
    let abc = leader(&run, link).expect("abc");
    assert_eq!(parts(&abc).end.direction, LTR, "no blank between the runs");

    let of_child = PlaceholderSpan::measured(PlaceholderAlignment::Baseline);
    let spans: Vec<InlineSpan> = vec![
        TextSpan::new("alpha ").into(),
        of_child.into(),
        TextSpan::new(" and more than the box has room for").into(),
    ];
    let mut around = RenderParagraph::new(TextSpan::with_children(spans), LTR)
        .with_wrap(TextWrap::NoWrap)
        .with_overflow(TextOverflow::Clip);
    let link = LayerLink::new();
    let _ = around.set_leaders(&[TextLeader::new(link, AnchoredText::Range(0..5))]);
    let node = box_node(around).child(box_node(paragraph("x")));
    let run = framed(node, Size::new(width("alpha beta"), 200.0));
    let alpha = leader(&run, link).expect("a paragraph clips a text with a child in it");
    assert_near(alpha.bounds(), glyphs(&run, 0..5)[0].rect, "alpha");
}

/// A layout that leaves a place where it was, and a frame that lays out nothing, publish the same
/// parts; a place that moves in the text gets new ones, and one no longer asked for goes.
///
/// Fails where the parts are made anew each time, or a place keeps the ones of another range.
pub(super) fn harness_paragraph_keeps_the_parts_a_layout_leaves_equal() {
    let link = LayerLink::new();
    let place = |range: Range<usize>| TextLeader::new(link, AnchoredText::Range(range));
    let mut text = paragraph("alpha beta");
    let _ = text.set_leaders(&[place(0..5)]);
    let mut run = framed(box_node(text), ROOMY);
    let first = leader(&run, link).expect("alpha");
    let same = |run: &FrameRun, what: &str| {
        let now = leader(run, link).expect("alpha");
        assert!(Arc::ptr_eq(parts(&now), parts(&first)), "{what}");
        assert_eq!(now, first, "{what}");
    };

    update::<RenderParagraph>(&mut run, |text| {
        text.set_text(TextSpan::styled(
            "alpha beta",
            TextStyle::new().with_color(Color::RED),
        ))
    });
    same(&run, "another colour");
    update::<RenderParagraph>(&mut run, |text| {
        text.set_text(TextSpan::new("alpha beta and gamma"))
    });
    same(&run, "a longer text");
    let other = LayerLink::new();
    update::<RenderParagraph>(&mut run, |text| {
        let after = TextLeader::new(other, AnchoredText::Range(6..10));
        text.set_leaders(&[after, place(0..5)])
    });
    same(&run, "another place before it");
    assert!(leader(&run, other).is_some());

    update::<RenderParagraph>(&mut run, |text| text.set_leaders(&[place(0..10)]));
    let longer = leader(&run, link).expect("alpha beta");
    assert_near(
        longer.bounds(),
        glyphs(&run, 0..10)[0].rect,
        "a longer range",
    );
    assert!(leader(&run, other).is_none(), "no longer asked for");
    update::<RenderParagraph>(&mut run, |text| text.set_text(TextSpan::new("al")));
    let shorter = leader(&run, link).expect("al");
    assert_near(
        shorter.bounds(),
        glyphs(&run, 0..2)[0].rect,
        "a shorter text",
    );
    let end = placed(&shorter, &parts(&shorter).end).left();
    assert!(
        (end - shorter.bounds().right()).abs() < 0.01,
        "the parts are of the new layout: {end}"
    );
    update::<RenderParagraph>(&mut run, |text| text.set_text(TextSpan::new("")));
    assert!(leader(&run, link).is_none(), "nothing of it is left");
    update::<RenderParagraph>(&mut run, |text| text.set_leaders(&[]));
    assert!(leader(&run, link).is_none());
}

/// A place in a field stands where the field draws it, less its scroll, and a scroll moves the
/// leader with the parts it has.
///
/// Fails where the scroll is in the parts.
pub(super) fn harness_editable_moves_its_places_with_its_scroll() {
    let text = "one\ntwo\nthree\nfour\nfive";
    let (position, writer) = ScrollPosition::with_writer(0.0);
    let mut field = RenderEditable::new(text, TextStyle::default(), LTR)
        .with_caret_height(None)
        .with_lines(FieldLines::many(2..=2), Some(position));
    let links = [LayerLink::new(), LayerLink::new()];
    let caret = TextPosition::downstream(4);
    let places = [
        TextLeader::new(links[0], AnchoredText::Range(4..7)),
        TextLeader::new(links[1], AnchoredText::Caret(caret)),
    ];
    let _ = field.set_leaders(&places);
    assert_eq!(
        field.set_leaders(&places),
        RenderUpdateImpact::NONE,
        "the same places again"
    );
    let mut run = framed(box_node(field), Size::new(400.0, 400.0));
    let drawn = |run: &FrameRun| {
        let field = run.owner().render_object::<RenderEditable>(run.id("text"));
        field.and_then(|field| field.caret_rect_at(caret))
    };
    let before = links.map(|link| leader(&run, link).expect("two is on the second line"));
    let line = drawn(&run).expect("the field is laid out");
    assert_eq!(before[0].bounds().top(), line.top());
    assert_eq!(before[1].size(), Size::new(0.0, line.height()), "a caret");
    assert!(line.top() > 0.0, "the second line: {line:?}");

    writer.set_pixels(line.top(), OffsetWriteCause::Programmatic);
    run.pump();
    let after = links.map(|link| leader(&run, link).expect("two is on the first line shown"));
    assert_eq!(drawn(&run).expect("still laid out").top(), 0.0);
    for (before, after) in before.iter().zip(&after) {
        assert_eq!(
            after.offset(),
            before.offset() - Offset::new(0.0, line.top())
        );
        assert!(Arc::ptr_eq(parts(before), parts(after)));
    }

    // A field of one line scrolls sideways to its caret.
    let mut field = RenderEditable::new("alpha beta gamma", TextStyle::default(), LTR)
        .with_caret_byte_offset(16);
    let _ = field.set_leaders(&[TextLeader::new(links[0], AnchoredText::Caret(caret))]);
    let run = framed(box_node(field), Size::new(60.0, 400.0));
    let at = leader(&run, links[0]).expect("a caret is always somewhere");
    let line = drawn(&run).expect("the field is laid out");
    assert!(line.left() < 0.0, "it is scrolled out: {line:?}");
    assert_eq!(at.offset().dx, line.left());
}

/// A frame that paints a text again or scrolls it without a layout measures none of its places: a range over a
/// thousand lines asks no more of the heap than a caret does, which is what any leader asks.
///
/// Fails where a repaint computes a box: each box of a range is bytes of a `Vec`.
pub(super) fn harness_text_measures_its_places_once_per_layout() {
    let text = "alpha beta\n".repeat(1000);
    let warm_repaint = |run: &mut FrameRun, repaint: fn(&mut FrameRun)| {
        for _ in 0..4 {
            repaint(run);
        }
        HeapCounts::during(|| repaint(run)).0
    };
    let of_paragraph = |place: &AnchoredText| {
        let (mut run, _) = with_place(paragraph(&text), place.clone(), ROOMY);
        warm_repaint(&mut run, |run| {
            update::<RenderParagraph>(run, |_| RenderUpdateImpact::PAINT);
        })
    };
    let of_field = |place: &AnchoredText| {
        let mut field = RenderEditable::new(&*text, TextStyle::default(), LTR)
            .with_lines(FieldLines::many(2..=2), None);
        let _ = field.set_leaders(&[TextLeader::new(LayerLink::new(), place.clone())]);
        let mut run = framed(box_node(field), ROOMY);
        warm_repaint(&mut run, |run| {
            update::<RenderEditable>(run, |_| RenderUpdateImpact::PAINT);
        })
    };
    let of_scroll = |place: &AnchoredText| {
        let (position, writer) = ScrollPosition::with_writer(0.0);
        let mut field = RenderEditable::new(&*text, TextStyle::default(), LTR)
            .with_lines(FieldLines::many(2..=2), Some(position));
        let _ = field.set_leaders(&[TextLeader::new(LayerLink::new(), place.clone())]);
        let mut run = framed(box_node(field), ROOMY);
        let mut scroll = |pixels: f64| {
            writer.set_pixels(pixels, OffsetWriteCause::Programmatic);
            run.pump();
        };
        for pixels in [10.0, 20.0, 10.0, 20.0] {
            scroll(pixels);
        }
        HeapCounts::during(|| scroll(10.0)).0
    };
    let caret = AnchoredText::Caret(TextPosition::downstream(0));
    let lines = AnchoredText::Range(0..text.len());
    assert_eq!(of_paragraph(&lines), of_paragraph(&caret), "a paragraph");
    assert_eq!(of_field(&lines), of_field(&caret), "a field");
    assert_eq!(of_scroll(&lines), of_scroll(&caret), "a scrolled field");
}
