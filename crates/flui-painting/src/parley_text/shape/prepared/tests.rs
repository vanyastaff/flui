//! A label in a style another was set in against the same text set by Parley: each answers what the
//! other does, bit for bit.

use std::sync::LazyLock;

use flui_foundation::TextDirection;

use crate::parley_text::shape::label::tests::answers;
use crate::parley_text::shape::{ParagraphLayout, ParagraphSpec, Purpose, ReusableShaping};
use crate::text_layout::{FontCollection, TextContext};
use crate::typography::{
    BaselineShift, FontFeature, FontStyle, FontWeight, Hyphens, OpenTypeTag, SharedText, TextAlign,
    TextIndent, TextLanguage, TextOverflow, TextStyle, TextWrap, WordBreak,
};

mod paragraphs;

const ROBOTO: &[u8] = include_bytes!("../../../../assets/fonts/Roboto-Regular.ttf");

fn fonts() -> FontCollection {
    const FACES: [&[u8]; 4] = [
        ROBOTO,
        include_bytes!("../../../../assets/fonts/probe-kern-past-space.ttf"),
        include_bytes!("../../../../assets/fonts/probe-variable-wght.ttf"),
        include_bytes!("../../../../assets/fonts/probe-mono-100.ttf"),
    ];
    let fonts = FontCollection::new();
    for face in FACES {
        fonts.register_font(face).expect("a bundled face loads");
    }
    fonts
}

fn roboto() -> TextStyle {
    TextStyle::new().with_font_family("Roboto")
}

type Ask = for<'s> fn(ParagraphSpec<'s>) -> ParagraphSpec<'s>;

/// Where the texts of a test are set, one after another, and what of the paragraph differs from
/// [`ParagraphSpec::new`].
struct Page {
    context: TextContext,
    style: Option<TextStyle>,
    ask: Ask,
}

impl Page {
    fn new(style: TextStyle, ask: Ask) -> Self {
        Self {
            context: TextContext::new(&fonts()),
            style: Some(style),
            ask,
        }
    }

    /// `text` as a painter of this page has it, and whether its style gave all but its letters.
    fn set(&mut self, text: &str) -> (ParagraphLayout, bool) {
        let before = self.context.prepared.set;
        let layout = lay_out(
            &mut self.context,
            (text, self.style.clone()),
            self.ask,
            Purpose::Commit,
        );
        (layout, self.context.prepared.set > before)
    }

    /// Sets `text` and holds it against Parley's. Whether its style gave all but its letters.
    fn check(&mut self, text: &str) -> bool {
        let (layout, in_a_known_style) = self.set(text);
        // A measurement is Parley's own, and holds its lines.
        let parley = lay_out(
            &mut TextContext::new(self.context.fonts()),
            (text, self.style.clone()),
            self.ask,
            Purpose::Measure,
        );
        assert!(!parley.is_label());
        assert_eq!(answers(&layout), answers(&parley), "{text:?}");
        in_a_known_style
    }

    /// Sets two texts in the style of this page, which Parley sets and the style is learnt from.
    fn teach(&mut self, texts: [&str; 2]) {
        for text in texts {
            assert!(!self.check(text), "{text:?} is one of the first");
        }
    }
}

fn lay_out(
    context: &mut TextContext,
    (text, style): (&str, Option<TextStyle>),
    ask: Ask,
    purpose: Purpose,
) -> ParagraphLayout {
    let spans = [(SharedText::from(text), style)];
    let spec = ask(ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr));
    context
        .relayout(&spec, None, purpose)
        .expect("the fixture lays out")
}

/// What a page says: words, sums, dates, names, and what stands between them.
const TEXTS: [&str; 22] = [
    "Delivered",
    "AVATAR Tomorrow, To. Ty",
    "x",
    " two  spaces and one before",
    "$1,204.50",
    "12:30",
    "(a) [b] {c} <d> #1 *2 & 3 % @me",
    "state-of-the-art e-mail/URL?",
    "https://example.com/a/b?c=d",
    "Order #1024 · shipped – late",
    "“Quoted” ‘text’… №5 €12",
    "Ærøskøbing Łódź Škoda ÿ",
    "Привет, мир",
    "Заказ №12 доставлен",
    "12 заказов",
    "«Ёлка» — объявление…",
    "Київ, Їжак і ґудзик",
    "Ελλάδα, Άθήνα",
    "+7 (900) 123-45-67",
    "—",
    "12 – 15",
    "WAWA Te Yo LT",
];

/// The styles texts are set in, and a letter each is learnt from in Roboto.
fn styles() -> Vec<(&'static str, TextStyle)> {
    vec![
        ("plain", roboto()),
        ("small", roboto().with_font_size(11.3)),
        ("spaced", roboto().with_letter_spacing(0.5)),
        ("set closer", roboto().with_letter_spacing(-0.25)),
        ("hardly spaced", roboto().with_letter_spacing(1.0e-8)),
        ("bold", roboto().with_font_weight(FontWeight::BOLD)),
        (
            "bold and spaced",
            roboto()
                .with_font_weight(FontWeight::W700)
                .with_letter_spacing(0.1),
        ),
        ("oblique", roboto().with_font_style(FontStyle::Italic)),
        ("high", roboto().with_height(1.7)),
        (
            "with features",
            roboto()
                .with_font_feature(FontFeature::enable(OpenTypeTag::new(*b"tnum")))
                .with_font_feature(FontFeature::disable(OpenTypeTag::new(*b"kern")))
                .with_font_feature(FontFeature::enable(OpenTypeTag::new(*b"smcp"))),
        ),
    ]
}

#[test]
fn a_label_in_a_known_style_answers_as_parleys_does() {
    for (name, style) in styles() {
        let mut page = Page::new(style, |spec| spec);
        // The first text of each script is Parley's, and what its style is learnt from.
        for texts in [["Name", "Known"], ["Имя", "Дом"], ["Ναι", "Μία"]] {
            page.teach(texts);
        }
        for text in TEXTS {
            assert!(page.check(text), "{name}: {text:?} is set by Parley");
        }
    }
}

/// Every character a label may have in a known style is a cluster of its own to Parley, in the face of
/// the letters beside it: alone, twice, and between letters and figures.
#[test]
fn every_character_taken_for_plain_is_plain_to_parley() {
    let mut page = Page::new(roboto(), |spec| spec);
    for texts in [["Name", "Known"], ["Имя", "Дом"], ["Ναι", "Μία"]] {
        page.teach(texts);
    }
    let mut set = 0;
    let plain =
        ('\0'..=char::MAX).filter(|&c| super::script_of(c.encode_utf8(&mut [0; 4])).is_some());
    for c in plain {
        for text in [
            format!("{c}"),
            format!("{c}{c}1"),
            format!("a{c}b"),
            format!("1 {c}2"),
            format!("я{c}б"),
            format!("λ{c}β"),
        ] {
            set += u32::from(page.check(&text));
        }
    }
    // A letter Roboto lacks, and one between those of another script, are Parley's.
    assert!(set > 1500, "{set} were set in a known style");
}

#[test]
fn a_kern_past_a_space_is_kept() {
    let style = TextStyle::new().with_font_family("FLUI Probe Edge");
    let mut page = Page::new(style, |spec| spec);
    page.teach(["Bo", "Ao"]);
    assert!(page.check("Bo Ao"));
}

/// What a style does not tell of a paragraph in it is Parley's, on a page that knows the style.
#[test]
fn what_a_style_does_not_tell_is_parleys() {
    let long = "one more and another, ".repeat(100) + "last";
    let texts: [(&str, Ask, &str); 11] = [
        (
            "cut",
            |spec| spec.overflow(TextOverflow::Ellipsis),
            "Delivered",
        ),
        (
            "justified",
            |spec| spec.text_align(TextAlign::Justify),
            "Delivered",
        ),
        (
            "standing in",
            |spec| spec.indent(TextIndent::FirstLine(2.0)),
            "Delivered",
        ),
        (
            "hyphenated",
            |spec| spec.hyphens(Hyphens::Auto),
            "Delivered",
        ),
        (
            "kept whole",
            |spec| spec.word_break(WordBreak::KeepAll),
            "a — b",
        ),
        (
            "broken inside a word",
            |spec| spec.max_width(40.0),
            "Delivered late",
        ),
        (
            "ended where its next line shapes the space again",
            |spec| spec.max_width(26.0),
            "T T T",
        ),
        ("of two scripts", |spec| spec, "Name имя"),
        ("with a mark", |spec| spec, "e\u{301}"),
        ("with a space at its end", |spec| spec, "Name "),
        ("long", |spec| spec, &long),
    ];
    let mut page = Page::new(roboto(), |spec| spec);
    page.teach(["Name", "Known"]);
    for (number, (name, ask, text)) in texts.into_iter().enumerate() {
        page.ask = ask;
        assert!(!page.check(text), "{name}");
        page.ask = |spec| spec;
        assert!(page.check(&format!("Known {number}")), "premise: {name}");
    }
}

/// A style whose letters move the pen back tells nothing by any text, and is not asked for ever.
#[test]
fn a_style_no_text_tells_of_is_given_up() {
    let mut page = Page::new(roboto().with_letter_spacing(-12.0), |spec| spec);
    for text in ["Name", "Known", "Third", "Fourth", "Fifth"] {
        assert!(!page.check(text), "{text:?}");
    }
    let styles = &page.context.prepared.styles;
    assert!(
        styles
            .iter()
            .all(|style| matches!(style.taught, super::Taught::Nothing))
    );
}

/// Letters set closer than `i` is wide move the pen back after it and not after `W`: a text of the one tells
/// nothing of the style, and one of the other does, as long as it is among the first four.
#[test]
fn a_style_is_learnt_from_the_first_text_that_tells_of_it() {
    for (untold, is_learnt) in [(1, true), (3, true), (4, false)] {
        let mut page = Page::new(roboto().with_letter_spacing(-6.0), |spec| spec);
        for text in &["iii", "iiii", "iiiii", "iiiiii"][..untold] {
            assert!(!page.check(text), "{text}");
        }
        assert!(!page.check("WWW"), "the one that tells");
        if untold == 1 {
            page.check("WW");
        }
        assert_eq!(page.check("WMW"), is_learnt, "after {untold}");
    }
}

/// A character the face of the style lacks is drawn from the next one, which the letters alone do not tell.
#[test]
fn a_character_the_face_lacks_is_parleys() {
    let style = TextStyle::new()
        .with_font_family("FLUI Probe Edge")
        .with_font_family_fallback(vec!["Roboto".into()]);
    let mut page = Page::new(style, |spec| spec);
    page.teach(["Bo", "Ao"]);
    assert!(page.check("Bo Ao"), "premise");
    assert!(!page.check("Bo x"));
}

/// Styles that tell nothing of their next label: each is Parley's.
#[test]
fn some_styles_stay_parleys() {
    let styles = [
        (
            "words set apart",
            roboto().with_word_spacing(3.0),
            ["Name", "Two words", "Three more words"],
        ),
        (
            "raised",
            roboto().with_baseline_shift(BaselineShift::Superscript),
            ["2", "3", "4"],
        ),
        (
            // The family before Roboto has none of the letters.
            "of a face after the first",
            TextStyle::new()
                .with_font_family("FLUI Probe Edge")
                .with_font_family_fallback(vec!["Roboto".into()]),
            ["Name", "Other", "Thing"],
        ),
    ];
    for (name, style, [first, second, text]) in styles {
        let mut page = Page::new(style, |spec| spec);
        page.teach([first, second]);
        assert!(!page.check(text), "{name}");
    }
}

/// A box places the line, and a text that does not wrap leaves it.
#[test]
fn a_label_in_a_known_style_stands_in_its_box() {
    let asks: [Ask; 6] = [
        |spec| spec.max_width(400.0),
        |spec| {
            spec.max_width(400.0)
                .min_width(400.0)
                .text_align(TextAlign::Center)
        },
        |spec| {
            spec.max_width(400.0)
                .min_width(120.0)
                .text_align(TextAlign::End)
        },
        |spec| spec.max_width(20.0).wrap(TextWrap::NoWrap),
        |spec| {
            spec.max_width(20.0)
                .wrap(TextWrap::NoWrap)
                .text_align(TextAlign::End)
        },
        |spec| {
            spec.max_width(400.0)
                .max_lines(1)
                .wrap(TextWrap::Balance)
                .line_height(31.0)
        },
    ];
    for (index, ask) in asks.into_iter().enumerate() {
        let mut page = Page::new(roboto(), ask);
        page.teach(["Name", "Known"]);
        for text in ["Delivered", "Two words", "1"] {
            assert!(page.check(text), "{index}: {text}");
        }
    }
}

/// A label set in a known style breaks in a narrower box as one Parley set does, and is the same
/// label in a wide one: from what its painter holds, and from what the context keeps of a text set
/// before.
#[test]
fn a_label_in_a_known_style_moves_to_other_boxes() {
    const TEXT: &str = "Delivered late at night";
    let asks: [Ask; 4] = [
        |spec| spec.max_width(400.0),
        |spec| spec.max_width(60.0),
        |spec| spec.max_width(60.0).overflow(TextOverflow::Ellipsis),
        |spec| spec.max_width(300.0),
    ];
    let mut page = Page::new(roboto(), |spec| spec);
    page.teach(["Name", "Known"]);
    for (index, ask) in asks.into_iter().enumerate() {
        page.ask = |spec| spec;
        let (held, _) = page.set(TEXT);
        let spans = [(SharedText::from(TEXT), page.style.clone())];
        let spec = ask(ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr));
        let moved = page
            .context
            .relayout(&spec, Some(ReusableShaping::Shaping(held)), Purpose::Commit)
            .expect("the fixture lays out");
        let parley = TextContext::new(page.context.fonts())
            .relayout(&spec, None, Purpose::Measure)
            .expect("the fixture lays out");
        assert_eq!(answers(&moved), answers(&parley), "{index}");
        page.ask = ask;
        page.check(TEXT);
    }
}

/// A style is known by all that shapes its letters, and by the fonts they were looked for in.
#[test]
fn another_style_is_learnt_anew() {
    static SPACED: LazyLock<TextStyle> =
        LazyLock::new(|| TextStyle::new().with_letter_spacing(2.0));

    let mut page = Page::new(roboto(), |spec| spec);
    page.teach(["Name", "Known"]);
    for (name, style) in styles().into_iter().skip(1) {
        page.style = Some(style);
        page.teach(["Name of it", "Other"]);
        assert!(page.check("Third"), "{name}");
    }
    page.style = Some(roboto());
    assert!(page.check("Shipped"), "the first is still known");

    let asks: [(&str, Ask); 5] = [
        ("size", |mut spec| {
            spec.font_size = 21.0;
            spec
        }),
        ("weight", |spec| spec.font_weight_adjustment(300)),
        ("line height", |spec| spec.line_height(40.0)),
        ("language", |spec| spec.language(language("tr"))),
        ("default style", |spec| spec.default_style(&*SPACED)),
    ];
    for (name, ask) in asks {
        page.ask = ask;
        for text in ["Taught once", "Taught twice"] {
            assert!(!page.check(text), "the paragraph's {name}");
        }
        assert!(page.check("Known then"), "{name}");
    }
    page.ask = |spec| spec;

    let color = crate::styling::Color::rgb(255, 0, 0);
    page.style = Some(roboto().with_color(color));
    assert!(page.check("Red"), "a colour shapes nothing");

    page.context
        .fonts()
        .register_font(ROBOTO)
        .expect("a bundled face loads");
    page.teach(["Late", "Later"]);
    assert!(page.check("Latest"));
    page.context
        .reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    page.teach(["Last", "Lasting"]);
}

fn language(tag: &str) -> TextLanguage {
    tag.parse().expect("a language tag")
}

/// Letters are shaped in the language of their style: Roboto keeps the dot of a Turkish `fi`, and has
/// another `ş` in Romanian.
#[test]
fn the_letters_are_those_of_their_language() {
    let set = |tag: &str| {
        let mut page = Page::new(roboto().with_language(language(tag)), |spec| spec);
        page.teach(["Name", "Known"]);
        let text = "ş Ţ";
        assert!(page.check(text), "{tag}");
        answers(&page.set(text).0)
    };
    assert_ne!(set("ro"), set("en"), "premise: the face has forms for one");
}

/// However many styles a page has, the context keeps those it asked for lately: a page that alternates
/// between two new ones learns both.
#[test]
fn the_styles_kept_are_those_asked_for_lately() {
    let sized = |size: usize| Some(roboto().with_font_size(10.0 + size as f64));
    let mut page = Page::new(roboto(), |spec| spec);
    for size in 0..3 * super::MOST_STYLES {
        page.style = sized(size);
        page.teach(["Name", "Known"]);
    }
    assert_eq!(page.context.prepared.styles.len(), super::MOST_STYLES);
    for (text, known) in [("One", false), ("Two", false), ("Three", true)] {
        for size in [200, 201] {
            page.style = sized(size);
            assert_eq!(page.check(text), known, "{text} at {size}");
        }
    }
}

#[test]
fn a_variable_face_is_shaped_at_its_weight() {
    let mut page = Page::new(
        TextStyle::new()
            .with_font_family("FLUI Probe Variable")
            .with_font_weight(FontWeight::W700),
        |spec| spec,
    );
    page.teach(["A", "AA"]);
    assert!(page.check("AAA"));
}
