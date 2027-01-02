//! Text that no face of the page has, drawn by the host (ADR-0644): what it is laid out as, and which
//! glyphs the host is asked for.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use flui_foundation::TextDirection;
#[expect(
    clippy::disallowed_types,
    reason = "a host is asked from any thread, and the test reads what it was asked for"
)]
use flui_foundation::sync::CrossThreadMutex;
use flui_painting::glyphs::{
    FontRasterizer, GlyphContent, GlyphImage, GlyphKey, GlyphRasterizer, HostGlyph,
    HostGlyphMetrics, HostGlyphStyle, HostGlyphs, SubpixelBin,
};
use flui_painting::typography::{FontWeight, TextPosition, TextSpan, TextStyle};
use flui_painting::{FontCollection, TextContext, TextPainter};

/// A host whose every glyph is as wide as it has bytes, in tenths of an em, and which draws a filled
/// square of half an em. It keeps what it was asked for.
#[expect(clippy::disallowed_types, reason = "kept for the test to read")]
#[derive(Default)]
struct Host {
    measured: CrossThreadMutex<Vec<String>>,
    drawn: CrossThreadMutex<Vec<String>>,
    /// Whether it panics, as it is asked next.
    fails: AtomicBool,
}

fn told(glyph: &HostGlyph<'_>) -> String {
    let style = match glyph.style {
        HostGlyphStyle::Text => "",
        HostGlyphStyle::BoldText => " bold",
        _ => " emoji",
    };
    let (before, after) = (glyph.joins_before, glyph.joins_after);
    let join = |joins| if joins { "-" } else { "" };
    format!("{}{}{}{style}", join(before), glyph.cluster, join(after))
}

/// The host has a picture for every emoji but the flags, as Windows does.
fn is_coloured(glyph: &HostGlyph<'_>) -> bool {
    glyph.style == HostGlyphStyle::Emoji && !glyph.cluster.starts_with('🇩')
}

impl HostGlyphs for Host {
    fn measure(&self, glyph: &HostGlyph<'_>) -> Option<HostGlyphMetrics> {
        self.measured.lock().push(told(glyph));
        assert!(!self.fails.swap(false, Ordering::Relaxed), "the host fails");
        if glyph.cluster == "\u{10a00}" {
            return None;
        }
        let advance = glyph.cluster.len() as f32 / 10.0;
        Some(HostGlyphMetrics::new(advance, is_coloured(glyph)))
    }

    fn draw(&self, glyph: &HostGlyph<'_>, size: f32, _: f32, _: i8) -> Option<GlyphImage> {
        self.drawn.lock().push(told(glyph));
        let side = (size / 2.0) as u32;
        let content = if is_coloured(glyph) {
            GlyphContent::Color
        } else {
            GlyphContent::Mask
        };
        let bytes = vec![255; (side * side * content.bytes_per_texel()) as usize];
        GlyphImage::try_new(0, side as i32, side, side, content, bytes).ok()
    }
}

struct Page {
    host: Arc<Host>,

    context: TextContext,
    /// A second context of the same collection.
    other: TextContext,
}

impl Page {
    fn new() -> Self {
        let fonts = FontCollection::new();
        let host = Arc::new(Host::default());
        fonts.set_host_glyphs(host.clone());
        let context = TextContext::new(&fonts);
        let other = TextContext::new(&fonts);
        Self {
            host,
            context,
            other,
        }
    }

    /// `text` at 10 px, laid out on one line, and what the host draws for its glyphs.
    fn glyphs(&mut self, text: &str, style: TextStyle) -> (f64, Vec<String>) {
        let painter = self.laid_out(text, style, f64::INFINITY);
        let paragraph = painter.shaped();
        let mut rasterizer = FontRasterizer::new();
        rasterizer.set_host_glyphs(Some(self.host.clone()));
        self.host.drawn.lock().clear();
        for run in paragraph.runs() {
            let key = rasterizer.fonts_mut().prepare_run(&run).expect("a face");
            for glyph in run.glyphs() {
                assert_ne!(glyph.id, 0, "{text:?} has a box");
                let key = GlyphKey::new(key.face(), glyph.id, 20.0, SubpixelBin::Zero);
                let _ = rasterizer.rasterize(key);
            }
        }
        let drawn = std::mem::take(&mut *self.host.drawn.lock());
        (painter.width(), drawn)
    }

    fn laid_out(&mut self, text: &str, style: TextStyle, width: f64) -> TextPainter {
        let span = TextSpan::new(text).with_style(style.with_font_size(10.0));
        let mut painter = TextPainter::new()
            .with_text(span)
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut self.context, 0.0, width)
            .expect("it lays out");
        painter
    }
}

/// Each cluster is one glyph, as wide as the host says, in the order the text is read across.
#[test]
fn every_cluster_is_a_glyph_of_the_host() {
    for (text, glyphs) in [
        ("蓝色", vec!["蓝", "色"]),
        ("파란", vec!["파", "란"]),
        ("やかん", vec!["や", "か", "ん"]),
        ("नीली", vec!["नी", "ली"]),
        ("क्षमा", vec!["क्ष", "मा"]),
        // A conjunct Unicode has as two clusters.
        ("ಅಕ್ಷಿ", vec!["ಅ", "ಕ್ಷಿ"]),
        ("ක්‍රම", vec!["ක්‍ර", "ම"]),
        ("பக்ஷி", vec!["ப", "க்ஷி"]),
        // The dot of Tamil makes none.
        ("பக்கம்", vec!["ப", "க்", "க", "ம்"]),
        ("น้ำ", vec!["น้ำ"]),
        ("👍🏽👍", vec!["👍🏽 emoji", "👍 emoji"]),
        ("👨‍👩‍👧", vec!["👨‍👩‍👧 emoji"]),
        ("🇫🇷🇩🇪", vec!["🇫🇷 emoji", "🇩🇪 emoji"]),
        ("1️⃣", vec!["1️⃣ emoji"]),
        ("❤❤️", vec!["❤", "❤️ emoji"]),
        // Right to left.
        ("קום", vec!["ם", "ו", "ק"]),
    ] {
        let mut page = Page::new();
        let (width, drawn) = page.glyphs(text, TextStyle::new());
        assert_eq!(drawn, glyphs, "{text:?}");
        assert!(
            (width - text.len() as f64).abs() < 0.05,
            "{text:?}: {width}"
        );
    }
}

/// A letter of Arabic is asked for in the form its neighbours give it, and a lam with its alef is one
/// glyph, as the shaper of any Arabic face has it.
#[test]
fn arabic_letters_join_their_neighbours() {
    for (text, glyphs) in [
        ("بيت", vec!["-ت", "-ي-", "ب-"]),
        // An alef joins nothing after it.
        ("باب", vec!["ب", "-ا", "ب-"]),
        ("لا", vec!["لا"]),
        ("سلام", vec!["م", "-لا", "س-"]),
        // A vowel mark belongs to its letter.
        ("بَت", vec!["-ت", "بَ-"]),
        ("ء", vec!["ء"]),
    ] {
        let (_, drawn) = Page::new().glyphs(text, TextStyle::new());
        assert_eq!(drawn, glyphs, "{text:?}");
    }
}

/// Bold text is the host's bold, measured as such, and not the regular glyph made thicker.
#[test]
fn bold_text_is_drawn_with_the_bold_face() {
    let bold = TextStyle::new().with_font_weight(FontWeight::BOLD);
    let (width, drawn) = Page::new().glyphs("蓝か", bold);
    assert_eq!(drawn, ["蓝 bold", "か bold"]);
    assert!((width - 6.0).abs() < 0.05, "{width}");
}

/// What the page has a face for is its own: a Latin text asks the host nothing, and neither does the
/// Latin part of a mixed one.
#[test]
fn the_host_is_not_asked_for_what_the_page_has() {
    let mut page = Page::new();
    let (_, drawn) = page.glyphs("Fish – “чай” €5", TextStyle::new());
    assert_eq!(drawn, [""; 0]);
    assert_eq!(*page.host.measured.lock(), [""; 0]);
    let (_, drawn) = page.glyphs("Tea 茶", TextStyle::new());
    assert_eq!(drawn, ["茶"]);
}

/// A whole script is written from one measurement at each weight, and no character of it is measured
/// again; a cluster of another script is measured once however often it is met.
#[test]
fn a_character_is_measured_once() {
    let mut page = Page::new();
    for text in ["蓝色水壶", "水", "か", "かか", "👍", "👍👍"] {
        page.glyphs(text, TextStyle::new());
    }
    let measured = page.host.measured.lock();
    let times = |what: &str| measured.iter().filter(|asked| *asked == what).count();
    assert_eq!(times("一"), 1);
    assert_eq!(times("水"), 0);
    assert_eq!(times("か"), 1);
    assert_eq!(times("👍 emoji"), 1);
}

/// A line of Chinese breaks between any two characters, and the caret goes from one cluster to the next.
#[test]
fn lines_and_carets_are_those_of_any_face() {
    let mut page = Page::new();
    let painter = page.laid_out("蓝色水壶", TextStyle::new(), 6.5);
    assert!(
        (painter.height() - 24.0).abs() < 0.05,
        "two lines: {}",
        painter.height()
    );

    let painter = page.laid_out("नी👍🏽", TextStyle::new(), f64::INFINITY);
    let at = |offset| {
        painter
            .offset_for_caret(TextPosition::downstream(offset))
            .dx
    };
    assert!((at("नी".len()) - 6.0).abs() < 0.05);
    assert!((at("नी👍🏽".len()) - 14.0).abs() < 0.05);
}

/// What a text holds stays together where earlier ones had its characters in other company.
#[test]
fn a_cluster_is_one_glyph_whatever_was_met_before() {
    for (before, text, glyphs) in [
        (vec!["👍🏽"], "👍🏿", vec!["👍🏿 emoji"]),
        (vec!["👍", "🏿"], "👍🏿", vec!["👍🏿 emoji"]),
        (vec!["की न"], "नी", vec!["नी"]),
        (vec!["ಕ್ಕ", "ಷ"], "ಕ್ಷ", vec!["ಕ್ಷ"]),
        (vec!["ل", "اب"], "لا", vec!["لا"]),
        // What the shaper puts a cluster together to changes as its face takes in the vowel.
        (
            vec!["ক\u{9c7}\u{9be}", "ো"],
            "ক\u{9c7}\u{9be}",
            vec!["ক\u{9c7}\u{9be}"],
        ),
    ] {
        let mut page = Page::new();
        for one in before {
            page.glyphs(one, TextStyle::new());
        }
        let (_, drawn) = page.glyphs(text, TextStyle::new());
        assert_eq!(drawn, glyphs);
    }
}

/// A face that took in more characters is the same face to who draws: a glyph drawn before it grew is
/// drawn no second time.
#[test]
fn a_glyph_keeps_its_key_as_its_face_grows() {
    let mut page = Page::new();
    let mut rasterizer = FontRasterizer::new();
    let mut last = |text: &str| {
        let painter = page.laid_out(text, TextStyle::new(), f64::INFINITY);
        let paragraph = painter.shaped();
        let run = paragraph.runs().last().expect("a run");
        let face = rasterizer.fonts_mut().prepare_run(&run).expect("a face");
        (face.face(), run.glyphs().last().expect("a glyph").id)
    };
    let first = last("か");
    for text in ["あか", "いうえおか", "が゙か"] {
        assert_eq!(last(text), first, "{text}");
    }
    assert_eq!(rasterizer.fonts().face_count(), 1);
}

/// One text may hold more clusters than the offsets of one table of a font reach, and a cluster more
/// marks than a face has room for.
#[test]
fn a_text_of_any_clusters_is_laid_out() {
    // Without those that are another way to write one of the rest.
    let marks = || {
        (0x300..0x340)
            .chain(0x345..=0x34e)
            .filter_map(char::from_u32)
    };
    let letters = || (0xe01..=0xe2e).filter_map(char::from_u32);
    let all: Vec<String> = letters()
        .flat_map(|letter| marks().map(move |mark| format!("{letter}{mark}\u{301}")))
        .collect();
    assert!(all.len() > 3400);
    let (_, drawn) = Page::new().glyphs(&all.concat(), TextStyle::new());
    let drawn: rustc_hash::FxHashSet<&str> = drawn.iter().map(|one| &**one).collect();
    let apart: Vec<&String> = (all.iter())
        .filter(|one| !drawn.contains(&***one))
        .collect();
    assert!(
        apart.is_empty(),
        "{} of {} fell apart",
        apart.len(),
        all.len()
    );

    let tall = format!("ก{}", "\u{301}".repeat(60));
    let (_, drawn) = Page::new().glyphs(&tall, TextStyle::new());
    assert_eq!(drawn.len(), 61);
}

/// An emoji the host has no picture for comes in the colour of the text.
#[test]
fn an_emoji_is_in_colour_where_the_host_draws_it_so() {
    let mut page = Page::new();
    for (text, in_colour) in [("👍", true), ("🇩🇪", false)] {
        let painter = page.laid_out(text, TextStyle::new(), f64::INFINITY);
        let paragraph = painter.shaped();
        let run = paragraph.runs().next().expect("a run");
        let mut rasterizer = FontRasterizer::new();
        rasterizer.set_host_glyphs(Some(page.host.clone()));
        let face = rasterizer.fonts_mut().prepare_run(&run).expect("a face");
        let glyph = run.glyphs()[0].id;
        let is_picture = rasterizer.fonts_mut().is_color_glyph(face.face(), glyph);
        assert_eq!(is_picture, in_colour, "{text}");
        let key = GlyphKey::new(face.face(), glyph, 20.0, SubpixelBin::Zero);
        let image = rasterizer.rasterize(key).expect("an image");
        assert_eq!(image.content() == GlyphContent::Color, in_colour, "{text}");
    }
}

/// A sign that is only seen to take a vowel away joins no letters: where a line ends after it, its letter is
/// drawn with it.
#[test]
fn a_line_ends_between_the_syllables_of_a_word() {
    let mut page = Page::new();
    let (_, drawn) = page.glyphs("မြန်မာ", TextStyle::new());
    assert_eq!(drawn, ["မြ", "န်", "မာ"]);
    let (_, drawn) = page.glyphs("မား ကာ", TextStyle::new());
    assert_eq!(drawn, ["မား", "ကာ"]);
    // One that joins has its parts too.
    let (_, drawn) = page.glyphs("က္", TextStyle::new());
    assert_eq!(drawn, ["က္"]);
    let (_, drawn) = page.glyphs("က္က", TextStyle::new());
    assert_eq!(drawn, ["က္က"]);
    let (_, drawn) = page.glyphs("ක්ක ක්\u{200d}ක", TextStyle::new());
    assert_eq!(drawn, ["ක්", "ක", "ක්\u{200d}ක"]);
}

/// Two contexts of one collection write one face: each has what the other met.
#[test]
fn contexts_of_one_collection_share_a_face() {
    let mut page = Page::new();
    for text in ["水か", "水あ", "あか水", "かあ"] {
        let (_, drawn) = page.glyphs(text, TextStyle::new());
        let each: Vec<String> = text.chars().map(String::from).collect();
        assert_eq!(drawn, each);
        std::mem::swap(&mut page.context, &mut page.other);
    }
}

/// A host that fails is asked again by the next text, and one that has no answer is not.
#[test]
fn a_host_that_fails_is_asked_again() {
    let mut page = Page::new();
    page.host.fails.store(true, Ordering::Relaxed);
    let failed =
        flui_foundation::panic::catch(|| page.laid_out("か", TextStyle::new(), f64::INFINITY));
    assert!(failed.is_err());
    let (_, drawn) = page.glyphs("か", TextStyle::new());
    assert_eq!(drawn, ["か"]);

    page.host.measured.lock().clear();
    for _ in 0..2 {
        page.laid_out("\u{10a00}", TextStyle::new(), f64::INFINITY);
    }
    page.laid_out("\u{10a00} ", TextStyle::new(), f64::INFINITY);
    assert_eq!(page.host.measured.lock().len(), 1);
}
