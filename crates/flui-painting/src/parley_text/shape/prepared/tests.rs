//! A label in a style another was set in against the same text set by Parley: each answers what the
//! other does, bit for bit.

use flui_foundation::TextDirection;

use crate::parley_text::shape::label::tests::answers;
use crate::parley_text::shape::{ParagraphLayout, ParagraphSpec, Purpose};
use crate::text_layout::{FontCollection, TextContext};
use crate::typography::{
    BaselineShift, FontFeature, FontStyle, FontWeight, Hyphens, OpenTypeTag, SharedText, TextAlign,
    TextIndent, TextOverflow, TextStyle, TextWrap, WordBreak,
};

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
        for first in ["Name", "Имя", "Ναι"] {
            assert!(!page.check(first), "{name}: {first} is the first");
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
    for first in ["Name", "Имя", "Ναι"] {
        page.check(first);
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
    let taught = page.check("Bo");
    let known = page.check("Bo Ao");
    assert!(!taught && known);
}

/// What of a paragraph a style does not tell, each in a page where the style is known: it is Parley's.
#[test]
fn what_a_style_does_not_tell_is_parleys() {
    let pages: [(&str, TextStyle, Ask, &str, &str); 12] = [
        (
            "cut",
            roboto(),
            |spec| spec.overflow(TextOverflow::Ellipsis),
            "Name",
            "Delivered",
        ),
        (
            "justified",
            roboto(),
            |spec| spec.text_align(TextAlign::Justify),
            "Name",
            "Delivered",
        ),
        (
            "standing in",
            roboto(),
            |spec| spec.indent(TextIndent::FirstLine(2.0)),
            "Name",
            "Delivered",
        ),
        (
            "hyphenated",
            roboto(),
            |spec| spec.hyphens(Hyphens::Auto),
            "Name",
            "Delivered",
        ),
        (
            "kept whole",
            roboto(),
            |spec| spec.word_break(WordBreak::KeepAll),
            "Name",
            "a — b",
        ),
        (
            "broken by its box",
            roboto(),
            |spec| spec.max_width(60.0),
            "Name",
            "Delivered late",
        ),
        (
            "words set apart",
            roboto().with_word_spacing(3.0),
            |spec| spec,
            "Name",
            "Two words",
        ),
        (
            "raised",
            roboto().with_baseline_shift(BaselineShift::Superscript),
            |spec| spec,
            "2",
            "3",
        ),
        ("of two scripts", roboto(), |spec| spec, "Name", "Name имя"),
        ("with a mark", roboto(), |spec| spec, "Name", "e\u{301}"),
        (
            "with a space at its end",
            roboto(),
            |spec| spec,
            "Name",
            "Name ",
        ),
        (
            // Roboto has no such face: the family before it has neither letter.
            "of a face after the first",
            TextStyle::new()
                .with_font_family("FLUI Probe Edge")
                .with_font_family_fallback(vec!["Roboto".into()]),
            |spec| spec,
            "Name",
            "Other",
        ),
    ];
    for (name, style, ask, first, text) in pages {
        let mut page = Page::new(style, ask);
        assert!(!page.check(first), "{name}");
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
        assert!(!page.check("Name"), "{index}");
        for text in ["Delivered", "Two words", "1"] {
            assert!(page.check(text), "{index}: {text}");
        }
    }
}

/// A style is known by all that shapes its letters, and by the fonts they were looked for in.
#[test]
fn another_style_is_learnt_anew() {
    let mut page = Page::new(roboto(), |spec| spec);
    page.check("Name");
    assert!(page.check("Delivered"));
    for (name, style) in styles().into_iter().skip(1) {
        page.style = Some(style);
        assert!(!page.check("Name of it"), "{name}");
    }
    page.style = Some(roboto());
    assert!(page.check("Shipped"), "the first is still known");

    let color = crate::styling::Color::rgb(255, 0, 0);
    page.style = Some(roboto().with_color(color));
    assert!(page.check("Red"), "a colour shapes nothing");

    page.context
        .fonts()
        .register_font(ROBOTO)
        .expect("a bundled face loads");
    assert!(!page.check("Late"), "other fonts may have other letters");
    page.context
        .reclaim(flui_foundation::memory::MemoryPressureLevel::Critical);
    assert!(!page.check("Later"), "a reclaim lets go of the faces");
    assert!(page.check("Latest"));
}

/// However many styles a page has, the context keeps a few.
#[test]
fn the_styles_kept_are_bounded() {
    let mut page = Page::new(roboto(), |spec| spec);
    for size in 0..3 * super::MOST_STYLES {
        page.style = Some(roboto().with_font_size(10.0 + size as f64));
        page.set("Name");
    }
    assert_eq!(page.context.prepared.styles.len(), super::MOST_STYLES);
}

/// A style whose letters come out otherwise than Parley's is not one of those kept with settings.
#[test]
fn a_style_is_kept_by_what_its_first_label_says() {
    let mut page = Page::new(
        TextStyle::new()
            .with_font_family("FLUI Probe Variable")
            .with_font_weight(FontWeight::W700),
        |spec| spec,
    );
    page.check("A");
    assert!(page.check("AAA"), "on its place on the axis of weights");
}
