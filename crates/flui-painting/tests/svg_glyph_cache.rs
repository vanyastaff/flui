//! What the registry keeps of an `SVG ` glyph (ADR-0476 §3): converted
//! glyphs within an entry count and a byte bound, each document inflated
//! once for the glyphs it holds and keyed by the bytes its record names,
//! and a refusal kept before anything it runs afterwards can panic.

use std::fmt::Write as _;

use flui_foundation::testing::heap::peak_live_bytes_during;
use flui_painting::glyphs::GlyphContent;
use flui_painting::testing::{SvgDocument, svg_glyph_font};

use crate::svg_glyph::{FACE, SQUARE, centre, document, draw, rasterizer};

/// The red square.
fn red() -> String {
    format!(r##"<rect {SQUARE} fill="#f00"/>"##)
}

/// The glyph cache keeps 512 entries, the least recently used out first: a
/// refused glyph read before 511 others is still kept, so drawing it again
/// counts no second refusal; read before 512 others it is dropped, read
/// again and counted again.
#[test]
pub(crate) fn the_glyph_cache_keeps_512_entries() {
    let mut body = format!(r#"<g id="glyph1"><filter id="f"/>{}</g>"#, red());
    for glyph in 2..=513 {
        write!(
            body,
            r##"<rect id="glyph{glyph}" x="0" y="-10" width="10" height="10" fill="#00f"/>"##
        )
        .expect("BUG: a String takes every write");
    }
    let font = svg_glyph_font(&[SvgDocument::plain(1..=513, &document(&body))], &[]);
    let mut failed = Vec::new();
    // (others read after the refused glyph, the refusals counted again)
    for (others, again) in [(511, 0), (512, 1)] {
        let mut raster = rasterizer(font.clone());
        let colour = raster.fonts_mut().is_color_glyph(FACE, 1);
        let first = raster.take_svg_glyphs_drawn_as_fallback();
        for glyph in 2..=1 + others {
            let _ = raster.fonts_mut().is_color_glyph(FACE, glyph);
        }
        let image = draw(&mut raster, 1, 32.0);
        let counted = raster.take_svg_glyphs_drawn_as_fallback();
        if colour || first != 1 || image.content() != GlyphContent::Mask || counted != again {
            failed.push(format!(
                "{others} others: colour {colour}, first {first}, drew {:?}, counted again {counted}, want {again}",
                image.content()
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// The glyph cache holds at most 8 MiB, the least recently used out first:
/// a small glyph read before four glyphs of about 1.8 MB each is kept, and
/// drawing it again parses nothing; read before five it is dropped, and
/// drawing it parses its document of 19 000 nodes again, which holds more
/// than 1 MiB at once.
#[test]
pub(crate) fn the_glyph_cache_drops_the_least_recent_past_its_bytes() {
    let small = document(&format!(
        r#"<g id="glyph1">{}{}</g>"#,
        "<g/>".repeat(19_000),
        red()
    ));
    let mut documents = vec![SvgDocument::plain(1..=1, &small)];
    for glyph in 2..=6_u16 {
        // 200 000 verbs, each a byte and a point of 8.
        let large = document(&format!(
            r##"<path id="glyph{glyph}" fill="#f00" d="M0 0 v-10 h10 {}z"/>"##,
            "h0 ".repeat(199_996)
        ));
        documents.push(SvgDocument::plain(glyph..=glyph, &large));
    }
    let font = svg_glyph_font(&documents, &[]);
    let mut failed = Vec::new();
    // (large glyphs read after the small one, whether it is dropped)
    for (large, dropped) in [(4, false), (5, true)] {
        let mut raster = rasterizer(font.clone());
        let mut read = vec![raster.fonts_mut().is_color_glyph(FACE, 1)];
        for glyph in 2..=1 + large {
            read.push(raster.fonts_mut().is_color_glyph(FACE, glyph));
        }
        let (peak, image) = peak_live_bytes_during(|| draw(&mut raster, 1, 32.0));
        let parsed = peak > 1 << 20;
        if read.contains(&false) || centre(&image) != Some([255, 0, 0, 255]) || parsed != dropped {
            failed.push(format!(
                "{large} large glyphs: read {read:?}, centre {:?}, held {peak} bytes drawing it again, want dropped {dropped}",
                centre(&image)
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// Two glyphs of one gzip document inflating to 3 MiB: the second glyph's
/// conversion reads the document the first inflated, and holds well under
/// 1 MiB at once.
#[test]
pub(crate) fn a_document_is_inflated_once_for_its_glyphs() {
    let text = document(&format!(
        r##"<rect id="glyph1" {SQUARE} fill="#f00"/><rect id="glyph2" {SQUARE} fill="#00f"/><!--{}-->"##,
        " ".repeat(3 << 20)
    ));
    let mut raster = rasterizer(svg_glyph_font(&[SvgDocument::gzip(1..=2, &text)], &[]));
    let first = raster.fonts_mut().is_color_glyph(FACE, 1);
    let (peak, second) = peak_live_bytes_during(|| raster.fonts_mut().is_color_glyph(FACE, 2));
    assert!(first && second, "both glyphs convert: {first}, {second}");
    assert!(
        peak < 1 << 20,
        "the second glyph held {peak} bytes at once, as an inflate does"
    );
}

/// Two records at one offset name two lengths, so two texts: the whole
/// text, which does not parse, and its prefix, a document of its own.
/// Glyph 1 of the whole text draws its outline and glyph 2 of the prefix
/// draws blue, whichever is read first.
#[test]
pub(crate) fn records_at_one_offset_read_the_bytes_their_lengths_name() {
    let prefix = document(&format!(
        r##"<rect id="glyph1" {SQUARE} fill="#f00"/><rect id="glyph2" {SQUARE} fill="#00f"/>"##
    ));
    let whole = format!("{prefix}<unclosed");
    let length = u32::try_from(prefix.len()).expect("BUG: a short document");
    let font = svg_glyph_font(
        &[
            SvgDocument::plain(1..=1, &whole),
            SvgDocument::prefix_of_previous(2..=2, length),
        ],
        &[],
    );
    let mut failed = Vec::new();
    for order in [[1, 2], [2, 1]] {
        let mut raster = rasterizer(font.clone());
        for glyph in order {
            let image = draw(&mut raster, glyph, 32.0);
            let as_wanted = match glyph {
                1 => image.content() == GlyphContent::Mask,
                _ => centre(&image) == Some([0, 0, 255, 255]),
            };
            if !as_wanted {
                failed.push(format!(
                    "glyph {glyph}, read in the order {order:?}: drew {:?}, centre {:?}",
                    image.content(),
                    centre(&image)
                ));
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A `tracing` subscriber that panics on every event.
struct PanickingSubscriber;

impl tracing::Subscriber for PanickingSubscriber {
    fn enabled(&self, _: &tracing::Metadata<'_>) -> bool {
        true
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }

    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}

    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}

    fn event(&self, _: &tracing::Event<'_>) {
        panic!("a subscriber that panics on every event");
    }

    fn enter(&self, _: &tracing::span::Id) {}

    fn exit(&self, _: &tracing::span::Id) {}
}

/// A refusal is kept before the event that reports it: where the subscriber
/// panics on that event, the next draw of the glyph reads the kept refusal,
/// converts nothing and counts none.
#[test]
pub(crate) fn a_refusal_is_kept_before_its_event() {
    let text = document(&format!(r#"<g id="glyph1"><filter id="f"/>{}</g>"#, red()));
    let mut raster = rasterizer(svg_glyph_font(&[SvgDocument::plain(1..=1, &text)], &[]));
    let first = flui_foundation::panic::catch(|| {
        tracing::subscriber::with_default(PanickingSubscriber, || {
            raster.fonts_mut().is_color_glyph(FACE, 1)
        })
    });
    assert!(first.is_err(), "the event reached the subscriber");
    let image = draw(&mut raster, 1, 32.0);
    assert_eq!(image.content(), GlyphContent::Mask);
    assert_eq!(
        raster.take_svg_glyphs_drawn_as_fallback(),
        1,
        "the refusal is counted once, by the first read"
    );
}
