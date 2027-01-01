//! A text held as a label against the same text in Parley's layout: each answers what the other does,
//! bit for bit.

use flui_foundation::TextDirection;
use flui_foundation::geometry::{Offset, Size};

use crate::display_list::{InkBox, RunData, ShapedParagraph};
use crate::parley_text::shape::{
    ClusterSite, ParagraphLayout, ParagraphSpec, Purpose, ReusableShaping, RewidthOutcome,
};
use crate::styling::Color;
use crate::text_layout::{FontCollection, TextContext};
use crate::typography::{
    FontStyle, FontWeight, SharedText, TextAffinity, TextAlign, TextOverflow, TextPosition,
    TextRange, TextStyle, TextWrap,
};

pub(in crate::parley_text::shape) type Spans = Vec<(SharedText, Option<TextStyle>)>;

/// A text, how it is set, and whether it is held as a label in a box it fits.
struct Case {
    name: &'static str,
    spans: Spans,
    direction: TextDirection,
    is_label: bool,
}

fn fonts() -> FontCollection {
    const FACES: [&[u8]; 3] = [
        include_bytes!("../../../../assets/fonts/Roboto-Regular.ttf"),
        include_bytes!("../../../../assets/fonts/probe-arabic-ligature.ttf"),
        include_bytes!("../../../../assets/fonts/probe-variable-wght.ttf"),
    ];
    let fonts = FontCollection::new();
    for face in FACES {
        fonts.register_font(face).expect("a bundled face loads");
    }
    fonts
}

fn cases() -> Vec<Case> {
    let ltr = |name, text: &str, style: TextStyle, is_label| Case {
        name,
        spans: vec![(text.into(), Some(style))],
        direction: TextDirection::Ltr,
        is_label,
    };
    let style = || TextStyle::new().with_font_family("Roboto");
    let mut cases = vec![
        ltr("a word", "Delivered", style(), true),
        ltr("two words", "AVATAR Tomorrow", style(), true),
        ltr("one letter", "x", style(), true),
        ltr("letters of two bytes", "Привет, мир", style(), true),
        ltr(
            "a small size",
            "$1,204.50",
            style().with_font_size(11.3),
            true,
        ),
        ltr("a tall line", "Tall", style().with_height(2.35), true),
        ltr("a low line", "Low", style().with_height(0.4), true),
        ltr(
            "spaced",
            "S P A C E D",
            style().with_letter_spacing(1.7),
            true,
        ),
        ltr(
            "bold",
            "Total",
            style().with_font_weight(FontWeight::BOLD),
            true,
        ),
        ltr(
            "oblique",
            "Slanted",
            style().with_font_style(FontStyle::Italic),
            true,
        ),
        ltr(
            "on a variation axis",
            "Heavy",
            TextStyle::new()
                .with_font_family("FLUI Probe Variable")
                .with_font_weight(FontWeight::W700),
            true,
        ),
        ltr("nothing", "", style(), false),
        ltr(
            "set closer",
            "Close",
            style().with_letter_spacing(-0.6),
            true,
        ),
        ltr(
            "each letter over the last",
            "Close",
            style().with_letter_spacing(-14.0),
            false,
        ),
        ltr("a space at its end", "Name: ", style(), false),
        ltr("a break at its end", "Name\n", style(), false),
        ltr("two lines", "Name\nAddress", style(), false),
        ltr(
            "a mark over its letter",
            "e\u{301}x\u{323}\u{302}",
            style(),
            false,
        ),
        ltr("right to left", "שלום", style(), false),
        ltr("in both directions", "abc שלום", style(), false),
        ltr(
            "joined",
            "بببب",
            TextStyle::new().with_font_family("FLUI Probe Arabic"),
            false,
        ),
    ];
    cases.push(Case {
        name: "in a paragraph read from the right",
        direction: TextDirection::Rtl,
        ..ltr("", "Delivered", style(), false)
    });
    cases.push(Case {
        name: "two spans",
        spans: vec![
            ("One ".into(), Some(style())),
            ("two".into(), Some(style().with_font_size(20.0))),
        ],
        direction: TextDirection::Ltr,
        is_label: false,
    });
    cases
}

/// The boxes each text is laid out in: the least width and the greatest.
const BOXES: [(f32, Option<f32>); 7] = [
    (0.0, None),
    (0.0, Some(400.0)),
    (400.0, Some(400.0)),
    (171.7, Some(233.3)),
    (0.0, Some(31.0)),
    (31.0, Some(31.0)),
    (0.0, Some(0.0)),
];

/// How many of [`BOXES`], from the first, every text of one line fits.
const WIDE_BOXES: usize = 4;

/// The runs of `painted` as they draw: those Parley parts a line into, where it shaped the letters beside
/// an edge again, draw in one what they do apart.
fn drawn_runs(painted: &ShapedParagraph) -> Vec<String> {
    let mut drawn: Vec<(String, std::ops::Range<u32>)> = Vec::new();
    for run in &painted.runs {
        let coords = &painted.coords[run.coords.start as usize..run.coords.end as usize];
        let RunData {
            face,
            font_size,
            coords: _,
            synthesis,
            fill,
            baseline,
            raised,
            glyphs,
        } = run;
        let like = format!(
            "{face} {font_size:?} {coords:?} {synthesis:?} {fill:?} {baseline:?} {raised:?}"
        );
        match drawn.last_mut() {
            Some((last, until)) if *last == like && until.end == glyphs.start => {
                until.end = glyphs.end;
            }
            _ => drawn.push((like, glyphs.clone())),
        }
    }
    let drawn = drawn.into_iter();
    drawn
        .map(|(like, glyphs)| format!("{like} {glyphs:?}"))
        .collect()
}

/// All that is read of a paragraph, printed: a number's shortest decimal names its bits.
pub(in crate::parley_text::shape) fn answers(paragraph: &ParagraphLayout) -> String {
    use std::fmt::Write as _;

    let mut out = String::new();
    let mut say = |what: &str, answer: &dyn std::fmt::Debug| {
        writeln!(out, "{what}: {answer:?}").expect("a string takes it");
    };
    say("metrics", &paragraph.metrics());
    say("content widths", &paragraph.content_widths());
    say("reach", &paragraph.reach());
    say("ink before painting", &paragraph.ink());
    let painted = paragraph.to_shaped();
    say("painted", &(painted.size, painted.lines, painted.ink));
    let mut faces: Vec<_> = painted.runs().map(|run| run.face().key()).collect();
    faces.dedup();
    say("faces", &faces);
    say("runs", &drawn_runs(&painted));
    say("glyphs", &painted.glyphs);
    say("spans", &painted.spans);
    say("ink", &paragraph.ink());
    say(
        "overhang",
        &paragraph.shaping.glyph_overhang().map(InkBox::rect),
    );
    say("drop", &paragraph.first_glyph_drop());
    say("stands", &paragraph.stands_in(Size::new(40.0, 20.0), true));
    say("text box", &paragraph.box_of_text());
    say("lines", &paragraph.line_metrics());
    say("layouts", &paragraph.line_layouts());
    let red = Color::rgb(255, 0, 0);
    say("backgrounds", &paragraph.backgrounds(&|_| Some(red)));
    let decorated = |site: ClusterSite| (site.text.start != 2).then_some(site.span);
    say("decorated", &paragraph.decorated_stretches(&decorated));
    let len = paragraph.shaping.text.len();
    for offset in 0..=len {
        for affinity in [TextAffinity::Upstream, TextAffinity::Downstream] {
            let position = TextPosition { offset, affinity };
            say("caret", &paragraph.caret(position));
            say("word", &paragraph.word_boundary(position));
        }
        say("boxes", &paragraph.boxes(TextRange::new(0, offset)));
        say("part", &paragraph.box_of_part(&(offset..len)));
    }
    for y in [-4.0, 3.0, 40.0] {
        for x in 0..48 {
            let point = Offset::new(f64::from(x) * 5.3 - 9.0, y);
            say("hit", &paragraph.position_at(point));
        }
    }
    out
}

/// `text` laid out in `width` as a painter does: moved there where it can be, else laid out again.
fn moved(
    context: &mut TextContext,
    mut text: ParagraphLayout,
    spec: &ParagraphSpec<'_>,
) -> ParagraphLayout {
    match text.move_to_box(spec.min_width, spec.max_width, spec.max_height) {
        RewidthOutcome::Nothing | RewidthOutcome::Lines => {
            text.place_read_lines();
            text
        }
        RewidthOutcome::Unknown => context
            .relayout(spec, Some(ReusableShaping::Shaping(text)), Purpose::Commit)
            .expect("the fixture lays out"),
    }
}

#[test]
fn a_label_answers_as_its_lines_do() {
    let fonts = fonts();
    for case in cases() {
        for text_align in [TextAlign::Start, TextAlign::Center, TextAlign::End] {
            for wrap in [TextWrap::Wrap, TextWrap::NoWrap] {
                let spec = |(min_width, max_width)| ParagraphSpec {
                    spans: &case.spans,
                    inline_boxes: &[],
                    default_style: None,
                    font_size: 16.0,
                    font_weight_adjustment: 0,
                    max_width,
                    min_width,
                    text_align,
                    line_height: None,
                    language: None,
                    direction: case.direction,
                    max_lines: None,
                    wrap,
                    overflow: TextOverflow::Visible,
                    hyphens: crate::typography::Hyphens::Manual,
                    word_break: crate::typography::WordBreak::Normal,
                    indent: crate::typography::TextIndent::None,
                    max_height: None,
                };
                let of = |context: &mut TextContext, within, purpose| {
                    context
                        .relayout(&spec(within), None, purpose)
                        .expect("the fixture lays out")
                };
                let said = |within| {
                    let mut context = TextContext::new(&fonts);
                    let lines = of(&mut context, within, Purpose::Measure);
                    assert!(
                        !lines.is_label(),
                        "a measurement holds {} by lines",
                        case.name
                    );
                    answers(&lines)
                };
                for (at, first) in BOXES.into_iter().enumerate() {
                    let mut context = TextContext::new(&fonts);
                    let mut text = of(&mut context, first, Purpose::Commit);
                    let place = format!("{} {text_align:?} {wrap:?}", case.name);
                    if first.1.is_none() {
                        assert_eq!(text.is_label(), case.is_label, "{place}");
                    }
                    assert_eq!(answers(&text), said(first), "{place} in {first:?}");
                    for (to, next) in BOXES.into_iter().enumerate() {
                        text = moved(&mut context, text, &spec(next));
                        // Each label fits the first boxes, and is moved between them as one.
                        if at.max(to) < WIDE_BOXES {
                            assert_eq!(text.is_label(), case.is_label, "{place} to {next:?}");
                        }
                        assert_eq!(
                            answers(&text),
                            said(next),
                            "{place} {first:?} then {next:?}"
                        );
                    }
                    assert!(context.shaped <= 2, "{place} is shaped {}", context.shaped);
                }
            }
        }
    }
}

/// `spans` at the left of a box at most `max_width` wide.
fn on_the_left(spans: &[(SharedText, Option<TextStyle>)], max_width: f32) -> ParagraphSpec<'_> {
    ParagraphSpec {
        spans,
        inline_boxes: &[],
        default_style: None,
        font_size: 16.0,
        font_weight_adjustment: 0,
        max_width: Some(max_width),
        min_width: 0.0,
        text_align: TextAlign::Left,
        line_height: None,
        language: None,
        direction: TextDirection::Ltr,
        max_lines: None,
        wrap: TextWrap::Wrap,
        overflow: TextOverflow::Visible,
        hyphens: crate::typography::Hyphens::Manual,
        word_break: crate::typography::WordBreak::Normal,
        indent: crate::typography::TextIndent::None,
        max_height: None,
    }
}

fn wide(
    context: &mut TextContext,
    text: &str,
    max_width: f32,
    purpose: Purpose,
) -> ParagraphLayout {
    let style = TextStyle::new().with_font_family("Roboto");
    let spans = [(text.into(), Some(style))];
    context
        .relayout(&on_the_left(&spans, max_width), None, purpose)
        .expect("the fixture lays out")
}

/// A line too long for its lines to be kept beside it is no label: past that every painter that breaks
/// it would shape it.
#[test]
fn a_long_line_is_held_by_its_lines() {
    let mut context = TextContext::new(&fonts());
    for (letters, is_label) in [(256, true), (257, false)] {
        let text = "x".repeat(letters);
        let text = wide(&mut context, &text, 1.0e6, Purpose::Commit);
        assert_eq!(text.is_label(), is_label, "{letters} letters");
    }
}

/// A text that a measurement had on two lines is held by its lines from then on, in a box that has it
/// on one too: whether Parley broke it or its lines were counted.
#[test]
fn a_text_counted_on_two_lines_is_no_label() {
    const TEXT: &str = "Margaret Hamilton";
    let measure = Purpose::Measure;
    let mut context = TextContext::new(&fonts());
    // The second is kept, and the last two share it.
    wide(&mut context, TEXT, 400.0, measure);
    let [mut first, mut text] = [(); 2].map(|()| wide(&mut context, TEXT, 400.0, measure));
    assert_eq!(
        first.move_to_box(0.0, Some(80.0), None),
        RewidthOutcome::Unknown,
        "the first width moves its lines by Parley"
    );
    assert_ne!(
        text.move_to_box(0.0, Some(80.0), None),
        RewidthOutcome::Unknown,
        "the next is counted"
    );
    assert_eq!(text.metrics().line_count, 2);
    context.shape_cache.drop_kept();
    drop(first);
    let before = Some(ReusableShaping::Shaping(text));
    let style = TextStyle::new().with_font_family("Roboto");
    let spans = [(TEXT.into(), Some(style))];
    let text = context
        .relayout(&on_the_left(&spans, 400.0), before, Purpose::Commit)
        .expect("the fixture lays out");
    assert_eq!(text.metrics().line_count, 1);
    assert!(!text.is_label());
}

/// A text counted in boxes it has one line in is a label once it is laid out.
#[test]
fn a_text_counted_on_one_line_is_a_label() {
    let style = TextStyle::new().with_font_family("Roboto");
    let spans = [("Margaret Hamilton".into(), Some(style))];
    let at_the_right = |width| ParagraphSpec {
        text_align: TextAlign::Right,
        min_width: width,
        ..on_the_left(&spans, width)
    };
    let mut context = TextContext::new(&fonts());
    let mut laid_out = |text: Option<ParagraphLayout>, width, purpose| {
        context
            .relayout(
                &at_the_right(width),
                text.map(ReusableShaping::Shaping),
                purpose,
            )
            .expect("the fixture lays out")
    };
    let mut text = laid_out(None, 400.0, Purpose::Measure);
    let first = text.move_to_box(300.0, Some(300.0), None);
    assert_eq!(
        first,
        RewidthOutcome::Unknown,
        "Parley moves its lines first"
    );
    let mut text = laid_out(Some(text), 300.0, Purpose::Measure);
    assert_ne!(
        text.move_to_box(250.0, Some(250.0), None),
        RewidthOutcome::Unknown,
        "its lines are counted"
    );
    assert!(laid_out(Some(text), 200.0, Purpose::Commit).is_label());
}

/// Letters are the label's own only where each is, and none is more or less.
#[test]
fn letters_that_differ_from_a_labels_are_told_apart() {
    let spans = [(SharedText::from("ab"), None)];
    let layout = TextContext::new(&fonts())
        .relayout(&on_the_left(&spans, 400.0), None, Purpose::Commit)
        .expect("the fixture lays out");
    let label = layout.shaping.label().expect("a text on one line");
    assert!(label.has_the_letters(&label.letters));
    assert!(!label.has_the_letters(&label.letters[..1]));
    let change = |letter: &super::Letter, advance: f32, glyph: u32, len: usize| {
        super::Letter::alone(
            letter.advance() + advance,
            letter.glyph() + glyph,
            letter.len() + len,
        )
        .expect("a letter")
    };
    for (index, (advance, glyph, len)) in [(0.5, 0, 0), (0.0, 1, 0), (0.0, 0, 1)]
        .into_iter()
        .enumerate()
    {
        let mut letters = label.letters.clone();
        letters[1] = change(&letters[1], advance, glyph, len);
        assert!(!label.has_the_letters(&letters), "{index}");
    }
    let mut joined = label.letters.clone();
    joined[1] =
        super::Letter::first_of(2, joined[1].step(), joined[1].glyph(), 1).expect("a letter");
    assert!(!label.has_the_letters(&joined), "a ligature");
}
