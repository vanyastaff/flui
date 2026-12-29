//! The language of a text (ADR-0574): what it is parsed from, and what it changes of the glyphs.

use flui_foundation::TextDirection;
use flui_foundation::geometry::Offset;
use flui_painting::parley_text::ParagraphSpec;
use flui_painting::testing::text_context_shapings;
use flui_painting::typography::{SharedText, TextLanguage, TextSpan, TextStyle};
use flui_painting::{
    Canvas, DrawOp, FontCollection, Invalidation, LongTextPainter, TextContext, TextMeasurement,
    TextPainter, TextSizing,
};

/// Roboto draws the cedilla of Turkish as a comma in Romanian.
const CEDILLA: &str = "\u{15f}";

const ROBOTO: &[u8] = include_bytes!("../assets/fonts/Roboto-Regular.ttf");

fn language(tag: &str) -> TextLanguage {
    match tag.parse::<TextLanguage>() {
        Ok(language) => language,
        Err(refused) => panic!("{tag}: {refused}"),
    }
}

fn context() -> TextContext {
    let fonts = FontCollection::new();
    fonts.register_font(ROBOTO).expect("the fixture font loads");
    TextContext::new(&fonts)
}

fn glyphs(context: &mut TextContext, paragraph: &ParagraphSpec<'_>) -> Vec<u16> {
    let laid = context.shape(paragraph).expect("the fixture spec shapes");
    let shaped = laid.to_shaped();
    let glyphs = shaped
        .runs()
        .flat_map(|run| run.glyphs())
        .map(|glyph| glyph.id);
    glyphs.collect::<Vec<_>>()
}

/// One letter in a font with `locl`, its language named by nobody, by the span, by the root style
/// and by the paragraph. The nearer one holds.
pub(crate) fn a_language_picks_its_glyph_forms() {
    let mut context = context();
    let roboto = TextStyle::new().with_font_family("Roboto");
    let (romanian, turkish) = (language("ro"), language("tr-TR"));
    let mut draw = |span: Option<TextLanguage>, root: Option<_>, paragraph: Option<_>| {
        let style = span.map(|own| roboto.clone().with_language(own));
        let spans = [(SharedText::from(CEDILLA), style)];
        let root = roboto.clone().with_language(root);
        let spec = ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr)
            .default_style(&root)
            .language(paragraph);
        glyphs(&mut context, &spec)
    };
    let cedilla = draw(None, None, None);
    let comma = draw(Some(romanian), None, None);
    assert_ne!(comma, cedilla, "the Romanian form");
    for (name, drawn, expected) in [
        ("Turkish", draw(Some(turkish), None, None), &cedilla),
        ("the root's", draw(None, Some(romanian), None), &comma),
        ("the paragraph's", draw(None, None, Some(romanian)), &comma),
        (
            "the root's in a paragraph of another",
            draw(None, Some(romanian), Some(turkish)),
            &comma,
        ),
        (
            "the span's under a root of another",
            draw(Some(turkish), Some(romanian), Some(romanian)),
            &cedilla,
        ),
    ] {
        assert_eq!(&drawn, expected, "{name}");
    }
}

/// A kept text answers in its own language alone.
pub(crate) fn a_language_is_part_of_what_a_text_is_found_by() {
    let mut context = context();
    let spans = [(SharedText::from(CEDILLA), None)];
    let spec = ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr);
    let mut shapings_of = |paragraph: &ParagraphSpec<'_>| {
        let before = text_context_shapings(&context);
        glyphs(&mut context, paragraph);
        text_context_shapings(&context) - before
    };
    for tag in [None, Some("ro"), Some("tr")] {
        let paragraph = spec.language(tag.map(language));
        assert_eq!(shapings_of(&paragraph), 1, "{tag:?} is a text of its own");
        shapings_of(&paragraph);
        assert_eq!(shapings_of(&paragraph), 0, "{tag:?} is kept");
    }
}

/// Lines end where they did: Japanese and Chinese loosen no rule FLUI's lines are broken by.
pub(crate) fn a_language_moves_no_line_end() {
    // A small kana, a prolonged sound and an iteration mark, which looser rules let start a line.
    let text = "ウィッシュレット々ーゝあァ〜・・ 〜〜々々ーーァァ".repeat(3);
    let mut context = context();
    let mut ends = |tag: Option<&str>, width: f64| {
        let mut painter = TextPainter::new()
            .with_text(TextSpan::new(text.as_str()))
            .with_text_direction(TextDirection::Ltr)
            .with_language(tag.map(language));
        painter
            .layout(&mut context, 0.0, width)
            .expect("the fixture text lays out");
        let lines = painter.line_metrics();
        lines.iter().map(|line| line.end_index).collect::<Vec<_>>()
    };
    for width in [40.0, 60.0, 90.0, 130.0] {
        let plain = ends(None, width);
        assert!(plain.len() > 3, "{width}: the text is broken");
        for tag in ["ja", "zh-Hant", "zh-Hans", "ko"] {
            assert_eq!(ends(Some(tag), width), plain, "{tag} at {width}");
        }
    }
}

/// A tag reads back as the language, the script and the region it names, however it is written.
pub(crate) fn a_tag_is_parsed_or_refused() {
    for (tag, kept) in [
        ("ja", "ja"),
        ("JA_jp", "ja-JP"),
        ("zh-hant-hk", "zh-Hant-HK"),
        ("sr-Latn", "sr-Latn"),
        ("es-419", "es-419"),
        ("en-001", "en-001"),
        ("fil", "fil"),
        ("zz-Zzzz-ZZ", "zz-Zzzz-ZZ"),
        ("aa-Aaaa-AA", "aa-Aaaa-AA"),
        ("de-DE-1996", "de-DE"),
        ("ar-EG-u-nu-latn", "ar-EG"),
    ] {
        assert_eq!(language(tag).to_string(), kept, "{tag}");
        assert_eq!(language(tag), language(kept), "{tag}");
    }
    assert_ne!(language("zh-Hant"), language("zh-TW"));
    for tag in [
        "",
        "j",
        "Japanese",
        "ja-",
        "--ja",
        "ja__JP",
        "x-private",
        "zh-yue",
        "ja JP",
        "日本",
    ] {
        assert_eq!(tag.parse::<TextLanguage>().ok(), None, "{tag:?}");
    }
}

/// A painter draws the forms of the language it is set, and owes a layout for another alone.
pub(crate) fn a_painter_is_set_a_language() {
    let mut context = context();
    let roboto = TextStyle::new().with_font_family("Roboto");
    let mut painter = TextPainter::new()
        .with_text(TextSpan::styled(CEDILLA, roboto.clone()))
        .with_text_direction(TextDirection::Ltr);
    let mut blocks = LongTextPainter::new(CEDILLA, roboto, TextDirection::Ltr);
    let mut drawn = |to: Option<TextLanguage>, owed: Invalidation| {
        assert_eq!(painter.set_language(to), owed, "{to:?}");
        assert_eq!(blocks.set_language(to), owed, "{to:?} in blocks");
        assert_eq!((painter.language(), blocks.language()), (to, to));
        painter
            .layout(&mut context, 0.0, 100.0)
            .expect("the fixture text lays out");
        let sizing = TextSizing::fixed();
        blocks
            .layout(&mut TextMeasurement::new(&mut context, &sizing), 0.0, 100.0)
            .expect("the fixture text lays out");
        let [one, long] = [
            &(|canvas: &mut Canvas| painter.paint(canvas, Offset::ZERO)) as &dyn Fn(&mut Canvas),
            &|canvas| blocks.paint(canvas, Offset::ZERO, f64::NEG_INFINITY..f64::INFINITY, &[]),
        ]
        .map(|paint| {
            let mut canvas = Canvas::new();
            paint(&mut canvas);
            let list = canvas.finish();
            let paragraphs = list.iter().filter_map(|command| match &command.op {
                DrawOp::Paragraph { paragraph, .. } => Some(paragraph),
                _ => None,
            });
            paragraphs
                .flat_map(|paragraph| paragraph.runs())
                .flat_map(|run| run.glyphs().iter().map(|glyph| glyph.id))
                .collect::<Vec<_>>()
        });
        assert_eq!(one.len(), 1, "{to:?}");
        assert_eq!(one, long, "{to:?}: in blocks and as one");
        one
    };
    let cedilla = drawn(None, Invalidation::None);
    let romanian = drawn(Some(language("ro")), Invalidation::Layout);
    assert_ne!(romanian, cedilla);
    assert_eq!(drawn(Some(language("ro")), Invalidation::None), romanian);
    assert_eq!(drawn(None, Invalidation::Layout), cedilla);
}

/// A style keeps its language as its tag, and one written before styles had any reads as none.
#[cfg(feature = "serde")]
pub(crate) fn a_style_is_written_with_its_language() {
    let style = TextStyle::new().with_language(language("zh-Hant-HK"));
    let mut wire = serde_json::to_value(&style).expect("a style serializes");
    assert_eq!(wire["language"], "zh-Hant-HK");
    let read = serde_json::from_value::<TextStyle>(wire.clone()).expect("a style deserializes");
    assert_eq!(read, style);
    wire["language"] = "no tag".into();
    assert!(serde_json::from_value::<TextStyle>(wire.clone()).is_err());
    wire.as_object_mut()
        .expect("a style is an object")
        .remove("language");
    let read = serde_json::from_value::<TextStyle>(wire).expect("an older style deserializes");
    assert_eq!(read.language(), None);
}
