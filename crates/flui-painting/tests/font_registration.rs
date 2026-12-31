//! A face registered on the app's collection reaches a laid-out
//! `TextPainter`'s measurement, paint and carets together.
//!
//! The collection is fed from a scan of the host's fonts, as the app's is.

use std::sync::Arc;

use flui_foundation::geometry::Offset;

use flui_foundation::TextDirection;
use flui_painting::glyphs::FaceKey;
use flui_painting::typography::{FontWeight, TextBaseline, TextSpan, TextStyle};
use flui_painting::{
    Canvas, DrawOp, FaceRef, FontCollection, HostFonts, ShapedParagraph, SystemFallback,
    TextContext, TextPainter,
};

/// Wide enough for the probe text on one line, and finite: the painter
/// keeps its cached layout only for a finite width it was laid out at.
const WIDTH: f64 = 400.0;

const PROBE_MONO: &[u8] = include_bytes!("../assets/fonts/probe-mono-100.ttf");

/// The same text styled with the probe family: before the face is registered
/// it resolves to sans-serif, after it to the monospace probe.
fn probe_painter(text: &str) -> TextPainter {
    // The probe ships a single face at weight 100.
    let style = TextStyle::new()
        .with_font_family("FLUI Probe Mono")
        .with_font_weight(FontWeight::W100);
    TextPainter::new()
        .with_text(TextSpan::new(text).with_style(style))
        .with_text_direction(TextDirection::Ltr)
}

/// The paragraph `paint` records for `painter`.
fn painted_paragraph(painter: &TextPainter) -> Arc<ShapedParagraph> {
    let mut canvas = Canvas::new();
    painter.paint(&mut canvas, Offset::ZERO);
    let list = canvas.finish();
    list.iter()
        .find_map(|command| match &command.op {
            DrawOp::Paragraph { paragraph, .. } => Some(Arc::clone(paragraph)),
            _ => None,
        })
        .expect("a laid-out painter records a paragraph")
}

/// The width of the first line the caret queries read.
fn caret_line_width(painter: &TextPainter) -> f64 {
    painter
        .line_metrics()
        .first()
        .expect("a laid-out painter has a line")
        .width
}

/// The face every run of the painted paragraph names.
fn painted_faces(paragraph: &ShapedParagraph) -> Vec<FaceKey> {
    paragraph.runs().map(|run| run.face().key()).collect()
}

/// A face registered through the one door, the app's collection, reaches
/// measurement, paint and carets together at the next `layout()`, which
/// shapes the one layout all three read. Before that `layout()` the painter
/// keeps what it had, carets included.
///
/// Fails if caret queries read another layout than the one that measured
/// and painted (the carets stay on the fallback), or if a registration misses
/// the collection (measurement and paint stay on the fallback).
#[test]
fn a_face_registered_on_the_collection_reaches_measurement_paint_and_carets() {
    let fonts = FontCollection::with_host_fonts(&HostFonts::scan());
    let mut text_ctx = TextContext::new(&fonts);
    let mut painter = probe_painter("iiii wwww");
    painter
        .layout(&mut text_ctx, 0.0, WIDTH)
        .expect("valid fixture lays out");
    let measured = painter.size();
    let painted = painted_paragraph(&painter);
    let caret_width = caret_line_width(&painter);

    fonts
        .register_font(PROBE_MONO)
        .expect("the probe face loads");
    // Until the next `layout()` the cursor queries read the layout the
    // painter measured and painted: a query never shapes.
    for query in 0..2 {
        assert_eq!(
            caret_line_width(&painter),
            caret_width,
            "caret query {query} after the registration and before `layout()` reads the \
             layout it already had"
        );
    }
    painter
        .layout(&mut text_ctx, 0.0, WIDTH)
        .expect("valid fixture lays out");

    // In the proportional fallback 'iiii' and 'wwww' differ in width, in the
    // monospace probe they do not, so each side moves by more than rounding.
    assert!(
        (painter.size().width - measured.width).abs() > 1.0,
        "measurement moves to the probe ({} vs {})",
        measured.width,
        painter.size().width
    );
    let repainted = painted_paragraph(&painter);
    assert_ne!(
        painted_faces(&repainted),
        painted_faces(&painted),
        "paint draws the probe face"
    );
    assert_eq!(
        repainted.size(),
        painter.size(),
        "paint draws the layout that measured"
    );
    assert!(
        (caret_line_width(&painter) - caret_width).abs() > 1.0,
        "the carets move to the probe ({caret_width} vs {})",
        caret_line_width(&painter)
    );
}

const PROBE_SANS: &[u8] = include_bytes!("../assets/fonts/probe-sans-400.ttf");
/// "FLUI Probe Mono" at weight 600: a second face of the probe family.
const PROBE_MONO_600: &[u8] = include_bytes!("../assets/fonts/probe-mono-600.ttf");

/// A paragraph names each face its text is set in, and a face it comes back to is the one it
/// named before.
#[test]
fn every_run_names_the_face_its_text_is_set_in() {
    let fonts = FontCollection::new();
    for face in [PROBE_MONO, PROBE_SANS] {
        fonts.register_font(face).expect("the probe face loads");
    }
    let set_in = |family: &'static str, weight: FontWeight| {
        TextSpan::new("AAAA ").with_style(
            TextStyle::new()
                .with_font_family(family)
                .with_font_weight(weight),
        )
    };
    let mono = || set_in("FLUI Probe Mono", FontWeight::W100);
    let text = TextSpan::new("")
        .with_child(mono())
        .with_child(set_in("FLUI Probe Sans", FontWeight::W400))
        .with_child(mono());
    let mut painter = TextPainter::new()
        .with_text(text)
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(&fonts), 0.0, WIDTH)
        .expect("valid fixture lays out");
    let paragraph = painted_paragraph(&painter);
    let bytes: Vec<&[u8]> = paragraph
        .runs()
        .map(|run| run.face().blob().bytes().as_ref().as_ref())
        .collect();
    assert!(
        bytes == [PROBE_MONO, PROBE_SANS, PROBE_MONO],
        "{:?}",
        painted_faces(&paragraph)
    );
    let faces = painted_faces(&paragraph);
    assert_eq!(faces[0], faces[2]);
}

/// Each letter is set in the first family of its style that has it: a listed family supplies what
/// those before it lack, a word space stays with the letters' family, and a family the collection
/// lacks is passed over. So with a span that names none of its own, and a style that lists a
/// family and names none.
#[test]
fn a_listed_family_supplies_the_letters_those_before_it_lack() {
    let fonts = FontCollection::new();
    for face in [PROBE_MONO, PROBE_ARABIC] {
        fonts.register_font(face).expect("the probe face loads");
    }
    let style = |family: Option<&'static str>, listed: &[&'static str]| {
        TextStyle::new()
            .with_font_family_or_inherit(family.map(Into::into))
            .with_font_family_fallback(listed)
    };
    let faces = |text: TextSpan| {
        let mut painter = TextPainter::new()
            .with_text(text)
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut TextContext::new(&fonts), 0.0, WIDTH)
            .expect("valid fixture lays out");
        let paragraph = painted_paragraph(&painter);
        let mut set: Vec<(&str, usize)> = Vec::new();
        for run in paragraph.runs() {
            assert!(run.glyphs().iter().all(|glyph| glyph.id != 0), "{run:?}");
            let bytes: &[u8] = run.face().blob().bytes().as_ref().as_ref();
            let face = match bytes {
                PROBE_MONO => "mono",
                PROBE_ARABIC => "arabic",
                _ => "the default",
            };
            let glyphs = run.glyphs().len();
            match set.last_mut() {
                Some(last) if last.0 == face => last.1 += glyphs,
                _ => set.push((face, glyphs)),
            }
        }
        set
    };
    let text = format!("AA {ARABIC} A");
    let mono = Some("FLUI Probe Mono");
    let listed = ["Nothing Holds This", "FLUI Probe Arabic"];
    // The lam and the alef are one glyph.
    let expected = [("mono", 3), ("arabic", 3), ("mono", 2)];
    let alone = TextSpan::new(text.as_str()).with_style(style(mono, &listed));
    assert_eq!(faces(alone), expected);
    let nested = TextSpan::new("")
        .with_style(style(mono, &listed))
        .with_child(TextSpan::new(text.as_str()).with_style(TextStyle::new().with_font_size(20.0)));
    assert_eq!(faces(nested), expected);

    let unnamed = faces(TextSpan::new(text.as_str()).with_style(style(None, &listed)));
    assert_eq!(
        unnamed,
        [("the default", 3), ("arabic", 3), ("the default", 2)]
    );
}

/// A line is the first family's, with its height and its baseline, whichever face draws the text;
/// a painter says how much lower a line of that face has its glyphs.
#[test]
fn the_first_family_gives_the_line_of_a_listed_face() {
    let fonts = FontCollection::new();
    fonts
        .register_font(PROBE_ARABIC)
        .expect("the probe face loads");
    let line = |family: &'static str, listed: &[&'static str], text: &str| {
        let style = TextStyle::new()
            .with_font_family(family)
            .with_font_family_fallback(listed)
            .with_font_size(100.0);
        let mut painter = TextPainter::new()
            .with_text(TextSpan::new(text).with_style(style))
            .with_text_direction(TextDirection::Ltr);
        painter
            .layout(&mut TextContext::new(&fonts), 0.0, WIDTH)
            .expect("valid fixture lays out");
        let baseline = painter.compute_distance_to_actual_baseline(TextBaseline::Alphabetic);
        (painter.height(), baseline, painter.first_glyph_drop())
    };
    let arabic = "FLUI Probe Arabic";
    let (height, own, still) = line(arabic, &[], ARABIC);
    assert_eq!(still, 0.0, "the first family draws the text");
    let (latin_height, latin, _) = line("Roboto", &[arabic], "A");
    let (listed_height, listed, drop) = line("Roboto", &[arabic], ARABIC);
    assert_eq!((listed_height, listed), (latin_height, latin));
    assert_eq!(listed_height, height, "the line height is the style's");
    assert!(latin - own > 1.0, "premise: the faces have two baselines");
    assert!(
        (listed + drop - own).abs() < 0.01,
        "{listed} + {drop}, {own}"
    );
    // The digit is seen left of the Arabic before it.
    let (_, _, mixed) = line("Roboto", &[arabic], &format!("{ARABIC} 1"));
    assert_eq!(mixed, drop, "the first character gives the drop");
}

/// Families that add no face to those before them cost a shaping nothing: names the collection
/// lacks, a name given twice and generics bound to the family of the text.
#[test]
fn families_that_add_no_face_ask_the_heap_for_nothing() {
    use flui_foundation::testing::heap::HeapCounts;

    let fonts = FontCollection::new();
    fonts
        .register_font(PROBE_MONO)
        .expect("the probe face loads");
    let mut context = TextContext::new(&fonts);
    let mut asked = |listed: &[&'static str]| {
        let style = TextStyle::new()
            .with_font_family("sans-serif")
            .with_font_family_fallback(listed);
        let mut least = u64::MAX;
        for text in ["cab", "bag", "fab"] {
            let mut painter = TextPainter::new()
                .with_text(TextSpan::new(text).with_style(style.clone()))
                .with_text_direction(TextDirection::Ltr);
            let (heap, laid_out) = HeapCounts::during(|| painter.layout(&mut context, 0.0, WIDTH));
            laid_out.expect("valid fixture lays out");
            least = least.min(heap.allocations);
        }
        least
    };
    let alone = asked(&[]);
    let same = ["Nothing Holds This", "sans-serif", "serif", "monospace"];
    assert_eq!(asked(&same), alone);
    let other = ["FLUI Probe Mono"];
    assert!(asked(&other) > alone, "premise: another face takes a list");
}

/// The faces `fonts` paints `AAAA` in, styled `FLUI Probe Mono` at `weight`.
fn probe_faces(fonts: &FontCollection, weight: FontWeight) -> Vec<FaceKey> {
    let style = TextStyle::new()
        .with_font_family("FLUI Probe Mono")
        .with_font_weight(weight);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new("AAAA").with_style(style))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut TextContext::new(fonts), 0.0, WIDTH)
        .expect("valid fixture lays out");
    painted_faces(&painted_paragraph(&painter))
}

/// A host feed adds the host's faces and then raises the collection's
/// generation exactly once, however many sources it added, so each
/// pipeline lays its text out once more when the feed lands. Before it
/// runs the collection holds the bundled faces alone. Fails if the feed
/// announces each file (the generation rises twice here) or nothing.
fn a_host_feed_raises_the_generation_once() {
    use flui_painting::testing::{collection_holds, feed_with_host, host_fed, host_fonts_from};

    let (fonts, feed) = FontCollection::with_host_feed();
    let before = fonts.generation();
    assert!(!host_fed(&fonts));
    assert!(!collection_holds(&fonts, "FLUI Probe Mono"));

    feed_with_host(feed, host_fonts_from(&[PROBE_MONO, PROBE_SANS])).run();

    assert!(collection_holds(&fonts, "FLUI Probe Mono"));
    assert!(collection_holds(&fonts, "FLUI Probe Sans"));
    assert!(host_fed(&fonts));
    assert_eq!(
        fonts.generation(),
        before + 1,
        "two sources fed, one announcement"
    );
}

/// A family the collection holds when the feed starts (here registered by
/// the app) is not fed again: the host's weight-600 face of it stays out,
/// so a weight-600 style keeps painting in the registered face. Fails if
/// the feed adds a host copy to a family the app already has.
fn a_family_held_before_the_feed_is_not_fed_again() {
    use flui_painting::testing::{feed_with_host, host_fonts_from};

    let (fonts, feed) = FontCollection::with_host_feed();
    fonts
        .register_font(PROBE_MONO)
        .expect("the probe face loads");
    let registered = probe_faces(&fonts, FontWeight::W600);

    feed_with_host(feed, host_fonts_from(&[PROBE_MONO_600])).run();

    assert_eq!(
        probe_faces(&fonts, FontWeight::W600),
        registered,
        "the family keeps only the face the app registered"
    );
}

/// A collection built from the cache after the feed landed holds the
/// host's faces without a scan, and none of what was registered on the
/// collection before it; its fallback order writes it. Fails if the fresh
/// collection is the earlier one, scans nothing in, or keeps a face the
/// earlier one registered.
fn a_collection_from_the_cache_holds_the_hosts_faces_alone() {
    use flui_painting::testing::{collection_holds, feed_with_host, host_fed, host_fonts_from};

    let (earlier, feed) = FontCollection::with_host_feed();
    let cache = feed.cache();
    feed_with_host(feed, host_fonts_from(&[PROBE_SANS])).run();
    earlier
        .register_font(PROBE_MONO)
        .expect("the probe face loads");

    let (fresh, order) = cache.collection();
    let order = order.expect("a cache the feed delivered hands its order on");
    assert!(FontCollection::ptr_eq(order.fonts(), &fresh));
    assert!(!FontCollection::ptr_eq(&fresh, &earlier));
    assert!(host_fed(&fresh));
    assert!(collection_holds(&fresh, "FLUI Probe Sans"));
    assert!(
        !collection_holds(&fresh, "FLUI Probe Mono"),
        "a face registered on the earlier collection stays there"
    );
}

/// A collection built from the cache before the feed landed is the one
/// the feed feeds, and the order the feed returns writes it; the
/// collection the feed was built with gets no host face. Fails if the feed
/// keeps feeding the collection it was built with.
fn a_collection_from_a_waiting_cache_is_the_one_fed() {
    use flui_painting::testing::{collection_holds, feed_with_host, host_fed, host_fonts_from};

    let (earlier, feed) = FontCollection::with_host_feed();
    let (fresh, order) = feed.cache().collection();
    assert!(order.is_none(), "the feed's own run hands the order on");

    let order = feed_with_host(feed, host_fonts_from(&[PROBE_SANS])).run();

    assert!(FontCollection::ptr_eq(order.fonts(), &fresh));
    assert!(host_fed(&fresh));
    assert!(collection_holds(&fresh, "FLUI Probe Sans"));
    assert!(!collection_holds(&earlier, "FLUI Probe Sans"));
}

/// A feed that changes nothing leaves the generation alone, so no
/// pipeline lays its text out again for it: a host with no fonts (as on
/// wasm32), and a host whose only family the collection already holds.
/// Fails if the feed announces every landing whatever it added.
fn a_feed_that_adds_nothing_leaves_the_generation_alone() {
    use flui_painting::testing::{feed_with_host, host_fed, host_fonts_from};

    let (fonts, feed) = FontCollection::with_host_feed();
    let before = fonts.generation();
    feed_with_host(feed, host_fonts_from(&[])).run();
    assert!(host_fed(&fonts), "the feed ran");
    assert_eq!(fonts.generation(), before, "an empty host adds nothing");

    let (fonts, feed) = FontCollection::with_host_feed();
    fonts
        .register_font(PROBE_MONO)
        .expect("the probe face loads");
    let registered = fonts.generation();
    feed_with_host(feed, host_fonts_from(&[PROBE_MONO_600])).run();
    assert_eq!(
        fonts.generation(),
        registered,
        "a host holding only a family the app registered adds nothing"
    );
}

const PROBE_ARABIC: &[u8] = include_bytes!("../assets/fonts/probe-arabic-ligature.ttf");

/// Arabic the probe face covers (sin, lam, alef, mim) and FLUI's tables
/// never name it for.
const ARABIC: &str = "\u{0633}\u{0644}\u{0627}\u{0645}";

/// The host's answer naming the probe face for Arabic.
fn arabic_answer(locale: &str) -> flui_painting::SystemFallback {
    use flui_painting::{FaceRef, ScriptCode, SystemFallback};

    SystemFallback::none(locale).with_script(
        ScriptCode::from_bytes(*b"Arab"),
        vec![FaceRef::Family("FLUI Probe Arabic".to_owned())],
    )
}

/// How many glyphs of `text`, laid out on `fonts` in a style naming no
/// family, painted as `.notdef`.
fn notdef_glyphs(fonts: &FontCollection, text: &str) -> usize {
    let mut context = TextContext::new(fonts);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new(text))
        .with_text_direction(TextDirection::Rtl);
    painter
        .layout(&mut context, 0.0, WIDTH)
        .expect("valid fixture lays out");
    painted_paragraph(&painter)
        .runs()
        .flat_map(|run| run.glyphs().iter())
        .filter(|glyph| glyph.id == 0)
        .count()
}

/// A face an application registers for a script draws it in a text that names no family, one laid
/// out before included.
#[test]
fn a_registered_face_draws_its_script_in_a_text_that_names_no_family() {
    let fonts = FontCollection::new();
    assert_eq!(
        notdef_glyphs(&fonts, ARABIC),
        4,
        "premise: no bundled face has it"
    );
    let mut context = TextContext::new(&fonts);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new(ARABIC))
        .with_text_direction(TextDirection::Rtl);
    painter.layout(&mut context, 0.0, WIDTH).expect("lays out");
    let without = painted_faces(&painted_paragraph(&painter));

    fonts
        .register_font(PROBE_ARABIC)
        .expect("the probe face loads");
    assert_eq!(notdef_glyphs(&fonts, ARABIC), 0);
    painter.layout(&mut context, 0.0, WIDTH).expect("lays out");
    assert_ne!(painted_faces(&painted_paragraph(&painter)), without);
}

/// A face the host names for a script reaches text in that script, though
/// FLUI's tables name it nowhere: with the host's answer the Arabic shapes
/// in the probe face, without it every letter is `.notdef`. Fails if the
/// feed drops the host's answer.
fn a_host_fallback_face_draws_a_script_the_tables_miss() {
    use flui_painting::testing::{feed_with_host, host_fonts_from};

    let (plain, feed) = FontCollection::with_host_feed();
    feed_with_host(feed, host_fonts_from(&[PROBE_ARABIC])).run();
    assert_eq!(
        notdef_glyphs(&plain, ARABIC),
        4,
        "FLUI's tables alone never reach the probe face"
    );

    let (fonts, feed) = FontCollection::with_host_feed();
    feed_with_host(feed, host_fonts_from(&[PROBE_ARABIC]))
        .with_system_fallback(arabic_answer)
        .run();
    assert_eq!(notdef_glyphs(&fonts, ARABIC), 0);
}

/// `FallbackOrder::set_system_fallback`, the rescan entry point the feed
/// hands on, replaces the order between frames: each change
/// raises the generation once, so text laid out before measures again in
/// the new order, and an answer equal to the installed one changes nothing.
/// Fails if a rescan leaves the old order, or announces nothing (text then
/// keeps its old measurement).
fn a_rescan_swaps_the_fallback_order_between_frames() {
    use flui_painting::SystemFallback;
    use flui_painting::testing::{feed_with_host, host_fonts_from};

    let (fonts, feed) = FontCollection::with_host_feed();
    let mut order = feed_with_host(feed, host_fonts_from(&[PROBE_ARABIC]))
        .with_system_fallback(arabic_answer)
        .run();
    let fed = fonts.generation();
    assert_eq!(notdef_glyphs(&fonts, ARABIC), 0);

    assert!(order.set_system_fallback(&SystemFallback::none("en-US")));
    assert_eq!(fonts.generation(), fed + 1, "one announcement per swap");
    assert_eq!(notdef_glyphs(&fonts, ARABIC), 4, "the host's face is gone");

    assert!(!order.set_system_fallback(&SystemFallback::none("en-US")));
    assert_eq!(
        fonts.generation(),
        fed + 1,
        "an equal answer changes nothing"
    );

    assert!(order.set_system_fallback(&arabic_answer("en-US")));
    assert_eq!(fonts.generation(), fed + 2);
    assert_eq!(notdef_glyphs(&fonts, ARABIC), 0, "the host's face is back");
    assert_eq!(order.locale(), "en-US");

    assert!(order.set_system_fallback(&SystemFallback::none("ja-JP")));
    assert_eq!(
        order.locale(),
        "ja-JP",
        "the order is for the locale installed last"
    );
}

/// A rescan replaces the whole order, the emoji generic included, even when
/// the replacement leaves it empty: on a collection that holds none of
/// FLUI's tables' faces, an answer that named an emoji face and then one
/// that names none must withdraw that face and say so. Fails if an empty
/// replacement keeps the withdrawn face.
fn a_rescan_withdraws_the_hosts_emoji_faces() {
    use flui_painting::testing::{feed_with_host, host_fonts_from};
    use flui_painting::{FaceRef, SystemFallback};

    let (fonts, feed) = FontCollection::with_host_feed();
    let emoji = |locale: &str| {
        SystemFallback::none(locale)
            .with_emoji(vec![FaceRef::Family("FLUI Probe Arabic".to_owned())])
    };
    let mut order = feed_with_host(feed, host_fonts_from(&[PROBE_ARABIC]))
        .with_system_fallback(emoji)
        .run();
    let fed = fonts.generation();
    assert!(
        order.set_system_fallback(&SystemFallback::none("en-US")),
        "withdrawing the host's emoji face is a change"
    );
    assert_eq!(fonts.generation(), fed + 1);
    assert!(
        order.set_system_fallback(&emoji("en-US")),
        "naming it again is a change"
    );
}

/// A fallback query that panics leaves no answer, not a lost feed: the
/// host's faces still arrive and FLUI's tables still install. Fails if the
/// panic escapes the feed (the faces are then never fed).
fn a_fallback_query_that_panics_leaves_the_faces_fed() {
    use flui_painting::testing::{feed_with_host, host_fed, host_fonts_from};

    let (fonts, feed) = FontCollection::with_host_feed();
    let before = fonts.generation();
    feed_with_host(feed, host_fonts_from(&[PROBE_ARABIC]))
        .with_system_fallback(|_: &str| -> flui_painting::SystemFallback {
            panic!("the platform's query failed")
        })
        .run();
    assert!(host_fed(&fonts), "the feed ran to the end");
    assert_eq!(
        fonts.generation(),
        before + 1,
        "the host's faces arrived, announced once"
    );
}

#[test]
fn host_feed_contract() {
    crate::cases::run_cases(
        "host_feed_contract",
        &[
            (
                "a_host_feed_raises_the_generation_once",
                a_host_feed_raises_the_generation_once,
            ),
            (
                "a_family_held_before_the_feed_is_not_fed_again",
                a_family_held_before_the_feed_is_not_fed_again,
            ),
            (
                "a_feed_that_adds_nothing_leaves_the_generation_alone",
                a_feed_that_adds_nothing_leaves_the_generation_alone,
            ),
            (
                "a_collection_from_the_cache_holds_the_hosts_faces_alone",
                a_collection_from_the_cache_holds_the_hosts_faces_alone,
            ),
            (
                "a_collection_from_a_waiting_cache_is_the_one_fed",
                a_collection_from_a_waiting_cache_is_the_one_fed,
            ),
            (
                "a_host_fallback_face_draws_a_script_the_tables_miss",
                a_host_fallback_face_draws_a_script_the_tables_miss,
            ),
            (
                "a_rescan_swaps_the_fallback_order_between_frames",
                a_rescan_swaps_the_fallback_order_between_frames,
            ),
            (
                "a_rescan_withdraws_the_hosts_emoji_faces",
                a_rescan_withdraws_the_hosts_emoji_faces,
            ),
            (
                "a_fallback_query_that_panics_leaves_the_faces_fed",
                a_fallback_query_that_panics_leaves_the_faces_fed,
            ),
        ],
    );
}

/// Records the `feature` field of every warning a subscriber hears.
#[expect(
    clippy::disallowed_types,
    reason = "a tracing subscriber is `Sync`, so the test's record of what it hears is locked; no text path code runs under it"
)]
struct FeatureReports(flui_foundation::sync::CrossThreadMutex<Vec<String>>);

impl tracing::Subscriber for FeatureReports {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() <= tracing::Level::WARN
    }

    fn new_span(&self, _span: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _span: &tracing::span::Id, _values: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _span: &tracing::span::Id, _follows: &tracing::span::Id) {}

    fn event(&self, event: &tracing::Event<'_>) {
        struct Feature(Option<String>);
        impl tracing::field::Visit for Feature {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "feature" {
                    self.0 = Some(value.to_owned());
                }
            }

            fn record_debug(
                &mut self,
                _field: &tracing::field::Field,
                _value: &dyn std::fmt::Debug,
            ) {
            }
        }
        let mut feature = Feature(None);
        event.record(&mut feature);
        if let Some(feature) = feature.0 {
            self.0.lock().push(feature);
        }
    }

    fn enter(&self, _span: &tracing::span::Id) {}

    fn exit(&self, _span: &tracing::span::Id) {}
}

/// Lays out `text` in a style of `families`, in order, on a context of its own over `fonts`.
fn lay_out_in_families(fonts: &FontCollection, families: &[&'static str], text: &str) {
    let (first, listed) = families.split_first().expect("a style names a family");
    let mut context = TextContext::new(fonts);
    let mut painter = TextPainter::new()
        .with_text(
            TextSpan::new(text).with_style(
                TextStyle::new()
                    .with_font_family(*first)
                    .with_font_family_fallback(listed),
            ),
        )
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut context, 0.0, WIDTH)
        .expect("valid fixture lays out");
}

/// Shaping a style that names an icon family the collection lacks, first or in its list, reports it
/// once per collection and family, naming the feature that brings the face (ADR-0397);
/// a collection that holds the face reports nothing. Fails if a family is
/// reported twice, never, or under the wrong feature.
#[test]
fn a_missing_icon_face_is_reported_once_per_collection_and_family() {
    use flui_painting::testing::collection_holds;

    let families = [
        ("Material Icons", "material-icons"),
        ("CupertinoIcons", "cupertino-icons"),
    ];
    #[expect(
        clippy::disallowed_types,
        reason = "a tracing subscriber is `Sync`, so the test's record of what it hears is locked; no text path code runs under it"
    )]
    let reports = Arc::new(FeatureReports(
        flui_foundation::sync::CrossThreadMutex::new(Vec::new()),
    ));
    let (first, second) = (FontCollection::new(), FontCollection::new());
    tracing::subscriber::with_default(Arc::clone(&reports), || {
        // Interest cached by an earlier dispatcher would hide this one.
        tracing::callsite::rebuild_interest_cache();
        for (fonts, before) in [(&first, None), (&second, Some("Roboto"))] {
            for _ in 0..3 {
                for (family, _) in families {
                    let named: Vec<_> = before.into_iter().chain([family]).collect();
                    lay_out_in_families(fonts, &named, "\u{e000}");
                    lay_out_in_families(fonts, &named, "\u{e001}");
                }
                lay_out_in_families(fonts, &["Roboto"], "text");
            }
        }
    });
    let mut expected = Vec::new();
    for _collection in 0..2 {
        for (family, feature) in families {
            if !collection_holds(&first, family) {
                expected.push(feature.to_owned());
            }
        }
    }
    let mut heard = reports.0.lock().clone();
    heard.sort();
    expected.sort();
    assert_eq!(
        heard, expected,
        "one report per collection and absent icon family, naming its feature"
    );
}

/// A font file the host names as a fallback is there to be drawn with, though
/// no font directory of the host holds it: as Android's own answer names an
/// emoji font it updated outside them.
#[test]
fn a_file_the_host_names_draws_as_a_registered_face_does() {
    let width = |fonts: &FontCollection| {
        let mut painter = probe_painter("iiWW");
        painter
            .layout(&mut TextContext::new(fonts), 0.0, WIDTH)
            .expect("lays out");
        caret_line_width(&painter)
    };
    let scanned = FontCollection::with_host_fonts(&HostFonts::scan());
    let named = FontCollection::with_host_fonts(&HostFonts::scan_with(|locale| {
        SystemFallback::none(locale).with_emoji(vec![FaceRef::File {
            path: concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/assets/fonts/probe-mono-100.ttf"
            )
            .into(),
            index: 0,
        }])
    }));
    assert_ne!(width(&named), width(&scanned));
    scanned
        .register_font(PROBE_MONO)
        .expect("the probe face loads");
    assert_eq!(width(&named), width(&scanned));
}
