//! The bounds an `SVG ` glyph's document, walk and raster keep (ADR-0476
//! §2): each draws at its limit and refuses one past it, before the work it
//! limits, and the glyph refused draws its outline.

use std::fmt::Write as _;

use flui_foundation::testing::heap::peak_live_bytes_during;
use flui_painting::glyphs::{ColorImage, GlyphContent, GlyphKey, GlyphRasterizer, SubpixelBin};
use flui_painting::testing::{SvgDocument, gzip_member, svg_glyph_font};

use crate::svg_glyph::{
    FACE, SQUARE, centre, document, draw, nested_clips, rasterizer, reference_chain,
};

/// The red square the rows draw beside what they test.
fn red() -> String {
    format!(r##"<rect {SQUARE} fill="#f00"/>"##)
}

/// A document whose glyph 1 is a group of the red square, then `inner`.
fn glyph(inner: &str) -> String {
    document(&format!(r#"<g id="glyph1">{}{inner}</g>"#, red()))
}

/// [`glyph`] of an empty comment padded with spaces to `bytes` bytes.
fn padded(bytes: usize) -> String {
    let bare = glyph("<!---->").len();
    glyph(&format!("<!--{}-->", " ".repeat(bytes - bare)))
}

/// [`glyph`] of a comment of `mark`s, the document holding exactly `total`
/// of them.
fn marked(mark: char, total: usize) -> String {
    let bare = glyph("<!---->").matches(mark).count();
    glyph(&format!("<!--{}-->", mark.to_string().repeat(total - bare)))
}

/// `inner` inside `depth` plain groups.
fn nested_groups(depth: usize, inner: &str) -> String {
    format!("{}{inner}{}", "<g>".repeat(depth), "</g>".repeat(depth))
}

/// The red square as a path of exactly `verbs` verbs: its move, three lines,
/// `verbs - 5` empty lines and its close.
fn path_of(verbs: usize) -> String {
    document(&format!(
        r##"<path id="glyph1" fill="#f00" d="M50 -800 h800 v800 h-800 {}z"/>"##,
        "h0 ".repeat(verbs - 5)
    ))
}

/// A glyph whose walk visits `65_025 + last` nodes: the glyph's group, 127
/// uses of a group of 255 uses of an empty group (512 visits each: the use,
/// its target, and each inner use and its target), then `last - 1` empty
/// groups and the red square.
fn visits(last: usize) -> String {
    let leaves = r##"<use href="#leaf"/>"##.repeat(255);
    let fans = r##"<use href="#fan"/>"##.repeat(127);
    document(&format!(
        r#"<defs><g id="leaf"/><g id="fan">{leaves}</g></defs><g id="glyph1">{fans}{}{}</g>"#,
        "<g/>".repeat(last - 1),
        red()
    ))
}

/// A glyph of the red square drawn inside a clip of `shapes` copies of the
/// em square.
fn clip_of(shapes: usize) -> String {
    let square = r#"<rect x="0" y="-1000" width="1000" height="1000"/>"#.repeat(shapes);
    document(&format!(
        r#"<clipPath id="c">{square}</clipPath><g id="glyph1" clip-path="url(#c)">{}</g>"#,
        red()
    ))
}

/// A glyph of the red square inside a clip whose one rect, `width` units
/// wide, is scaled 32 times along x by its transform.
fn clip_scaled(width: u32) -> String {
    document(&format!(
        r#"<clipPath id="wide"><rect x="0" y="-1000" width="{width}" height="1000" transform="scale(32 1)"/></clipPath><g id="glyph1" clip-path="url(#wide)">{}</g>"#,
        red()
    ))
}

/// `use` elements `fan` wide, `levels` deep, under empty groups: a fan-out
/// of `fan` to the power `levels + 1` that draws nothing.
fn fan_out(fan: usize, levels: usize) -> String {
    let mut defs = String::from(r#"<g id="f0"/>"#);
    for level in 1..=levels {
        write!(
            defs,
            r#"<g id="f{level}">{}</g>"#,
            format!(r##"<use href="#f{}"/>"##, level - 1).repeat(fan)
        )
        .expect("BUG: a String takes every write");
    }
    let top = format!(r##"<use href="#f{levels}"/>"##).repeat(fan);
    document(&format!(
        r#"<defs>{defs}</defs><g id="glyph1">{}{top}</g>"#,
        red()
    ))
}

/// What drawing glyph 1 of a face holding `document` showed: its image's
/// centre where it drew in colour, the refusals counted, whether the face
/// names it a colour glyph, and the most bytes the draw held at once.
struct GlyphRender {
    centre: Option<[u8; 4]>,
    outline: bool,
    refused: u64,
    colour: bool,
    peak: u64,
}

fn glyph_render(document: SvgDocument) -> GlyphRender {
    let mut raster = rasterizer(svg_glyph_font(&[document], &[]));
    let (peak, image) = peak_live_bytes_during(|| draw(&mut raster, 1, 32.0));
    GlyphRender {
        centre: centre(&image),
        outline: image.content() == GlyphContent::Mask && image.width() > 0,
        refused: raster.take_svg_glyphs_drawn_as_fallback(),
        colour: raster.fonts_mut().is_color_glyph(FACE, 1),
        peak,
    }
}

/// Whether `glyph_render` is the red square in colour, read once.
fn draws_red(glyph_render: &GlyphRender) -> bool {
    glyph_render.centre == Some([255, 0, 0, 255])
        && glyph_render.refused == 0
        && glyph_render.colour
}

/// Whether `glyph_render` is the outline of a glyph refused once, the face naming
/// it no colour glyph.
fn refused(glyph_render: &GlyphRender) -> bool {
    glyph_render.outline && glyph_render.refused == 1 && !glyph_render.colour
}

/// Each bound draws the glyph at its limit and refuses it one past: the
/// `<` and `=` the parser reserves for, the stored and inflated bytes, the
/// nodes, the operations, the segments, a
/// coordinate and a transformed coordinate, the depth of plain groups, the
/// nodes the walk visits across references, the clip shapes, and the nested
/// groups, clips and references.
#[test]
pub(crate) fn each_bound_draws_at_its_limit_and_refuses_past_it() {
    let red = red();
    let at_coordinate = |x: u32| glyph(&format!(r#"<path d="M0 0 L{x} 0" fill="none"/>"#));
    let groups = |depth: usize| {
        glyph(&format!(
            "{}{red}{}",
            r#"<g opacity="0.5">"#.repeat(depth),
            "</g>".repeat(depth)
        ))
    };
    let uses = |depth: usize| {
        document(&format!(
            r#"<g id="glyph1">{}</g>"#,
            reference_chain(depth, &format!(r##"{SQUARE} fill="#f00""##))
        ))
    };
    // (bound, at its limit, one past it)
    let rows: [(&str, SvgDocument, SvgDocument); 15] = [
        (
            "tag openers, 40 000",
            SvgDocument::plain(1..=1, &marked('<', 40_000)),
            SvgDocument::plain(1..=1, &marked('<', 40_001)),
        ),
        (
            "attribute marks, 2^17",
            SvgDocument::plain(1..=1, &marked('=', 1 << 17)),
            SvgDocument::plain(1..=1, &marked('=', (1 << 17) + 1)),
        ),
        (
            "stored bytes, 1 MiB",
            SvgDocument::plain(1..=1, &padded(1 << 20)),
            SvgDocument::plain(1..=1, &padded((1 << 20) + 1)),
        ),
        (
            "inflated bytes, 4 MiB",
            SvgDocument::gzip(1..=1, &padded(4 << 20)),
            SvgDocument::gzip(1..=1, &padded((4 << 20) + 1)),
        ),
        (
            // The document node, the root, the glyph's group and the red
            // square, then the empty groups.
            "nodes, 20 000",
            SvgDocument::plain(1..=1, &glyph(&"<g/>".repeat(19_996))),
            SvgDocument::plain(1..=1, &glyph(&"<g/>".repeat(19_997))),
        ),
        (
            "operations, 2 048",
            SvgDocument::plain(
                1..=1,
                &glyph(&r#"<rect x="0" y="-10" width="10" height="10"/>"#.repeat(2_047)),
            ),
            SvgDocument::plain(
                1..=1,
                &glyph(&r#"<rect x="0" y="-10" width="10" height="10"/>"#.repeat(2_048)),
            ),
        ),
        (
            "segments, 2^18",
            SvgDocument::plain(1..=1, &path_of(1 << 18)),
            SvgDocument::plain(1..=1, &path_of((1 << 18) + 1)),
        ),
        (
            "a coordinate, 32 768 units",
            SvgDocument::plain(1..=1, &at_coordinate(32_768)),
            SvgDocument::plain(1..=1, &at_coordinate(32_769)),
        ),
        (
            "a coordinate a transform scales, 32 768 units",
            SvgDocument::plain(1..=1, &clip_scaled(1_024)),
            SvgDocument::plain(1..=1, &clip_scaled(1_025)),
        ),
        (
            // The glyph's group is depth 1 and the red square one below the
            // innermost group.
            "the depth of plain groups, 64",
            SvgDocument::plain(1..=1, &glyph(&nested_groups(62, &red))),
            SvgDocument::plain(1..=1, &glyph(&nested_groups(63, &red))),
        ),
        (
            "nodes visited across references, 65 536",
            SvgDocument::plain(1..=1, &visits(511)),
            SvgDocument::plain(1..=1, &visits(512)),
        ),
        (
            "clip shapes, 1 024",
            SvgDocument::plain(1..=1, &clip_of(1_024)),
            SvgDocument::plain(1..=1, &clip_of(1_025)),
        ),
        (
            "nested groups, 7",
            SvgDocument::plain(1..=1, &groups(7)),
            SvgDocument::plain(1..=1, &groups(8)),
        ),
        (
            "nested clips, 16",
            SvgDocument::plain(1..=1, &glyph(&nested_clips(16, &red))),
            SvgDocument::plain(1..=1, &glyph(&nested_clips(17, &red))),
        ),
        (
            "references, 8 deep",
            SvgDocument::plain(1..=1, &uses(8)),
            SvgDocument::plain(1..=1, &uses(9)),
        ),
    ];
    let mut failed = Vec::new();
    for (bound, at, past) in rows {
        let at = glyph_render(at);
        if !draws_red(&at) {
            failed.push(format!(
                "{bound}, at the limit: centre {:?}, refusals {}, colour {}",
                at.centre, at.refused, at.colour
            ));
        }
        let past = glyph_render(past);
        if !refused(&past) {
            failed.push(format!(
                "{bound}, one past: outline {}, refusals {}, colour {}",
                past.outline, past.refused, past.colour
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A document or glyph far past a bound is refused before the work the bound
/// limits, and the glyph draws its outline. The gzip bomb inflates to
/// 16 MiB, so a refusal after the inflate would hold more than the 12 MiB a
/// row may, as would a parse that reserves a node for each of 200 000 `<`
/// or an attribute for each of 4 million `=`; 100 000 nested groups are
/// past the node bound and 10 000 inside it, past the depth bound, which a
/// walk without it would overflow the stack on; a fan-out of references
/// draws nothing the operations count. A path whose curves were laid down whole before one was
/// looked at would hold 84 MB of 1 500 000 segments.
#[test]
pub(crate) fn svg_bounds_refuse_before_their_work() {
    let rows: [(&str, SvgDocument); 16] = [
        (
            "4 million attribute marks inflated from gzip",
            SvgDocument::gzip(1..=1, &marked('=', 4_000_000)),
        ),
        (
            "a document of 2 MiB",
            SvgDocument::plain(1..=1, &padded(2 << 20)),
        ),
        (
            "a gzip bomb inflating to 16 MiB",
            SvgDocument::gzip(1..=1, &glyph(&" ".repeat(16 << 20))),
        ),
        (
            "a document of 30 000 nodes",
            SvgDocument::plain(1..=1, &glyph(&"<g/>".repeat(30_000))),
        ),
        (
            "100 000 nested groups",
            SvgDocument::plain(1..=1, &glyph(&nested_groups(100_000, ""))),
        ),
        (
            "10 000 nested groups",
            SvgDocument::plain(1..=1, &glyph(&nested_groups(10_000, ""))),
        ),
        (
            "a fan-out of 16 references to the sixth",
            SvgDocument::plain(1..=1, &fan_out(16, 5)),
        ),
        (
            "a clip of 4 000 shapes",
            SvgDocument::plain(1..=1, &clip_of(4_000)),
        ),
        (
            "a reference cycle",
            SvgDocument::plain(
                1..=1,
                &glyph(
                    r##"<defs><use id="a" href="#b"/><use id="b" href="#a"/></defs><use href="#a"/>"##,
                ),
            ),
        ),
        (
            "a coordinate past f32",
            SvgDocument::plain(1..=1, &glyph(r#"<path d="M0 0 L1e39 0 L0 -100 Z"/>"#)),
        ),
        (
            "a path of 1 500 000 segments from a point out of range",
            SvgDocument::gzip(
                1..=1,
                &glyph(&format!(r#"<path d="M99999 0{}"/>"#, "zh1".repeat(500_000))),
            ),
        ),
        (
            "a path of 1 500 000 segments",
            SvgDocument::gzip(
                1..=1,
                &glyph(&format!(r#"<path d="M0 0{}"/>"#, "zh1".repeat(500_000))),
            ),
        ),
        (
            "a filter",
            SvgDocument::plain(1..=1, &glyph(r#"<filter id="f"/>"#)),
        ),
        (
            "an image",
            SvgDocument::plain(
                1..=1,
                &glyph(r#"<image href="glyph.png" width="10" height="10"/>"#),
            ),
        ),
        (
            "a style sheet",
            SvgDocument::plain(1..=1, &glyph("<style>rect { fill: blue }</style>")),
        ),
        (
            "a reference outside the document",
            SvgDocument::plain(1..=1, &glyph(r#"<use href="other.svg#shape"/>"#)),
        ),
    ];
    let mut failed = Vec::new();
    for (row, document) in rows {
        let glyph_render = glyph_render(document);
        if !refused(&glyph_render) {
            failed.push(format!(
                "{row}: outline {}, refusals {}, colour {}",
                glyph_render.outline, glyph_render.refused, glyph_render.colour
            ));
        }
        if glyph_render.peak > 12 << 20 {
            failed.push(format!("{row}: held {} bytes at once", glyph_render.peak));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A gzip document is read by its header (RFC 1952): each optional field is
/// skipped and the glyph draws; a reserved flag, another method, a size that
/// disagrees, a member or header cut short, an extra field past the end and
/// text that is not UTF-8 are refused, and the glyph draws its outline.
#[test]
pub(crate) fn a_gzip_document_is_read_by_its_header() {
    const FHCRC: u8 = 1 << 1;
    const FEXTRA: u8 = 1 << 2;
    const FNAME: u8 = 1 << 3;
    const FCOMMENT: u8 = 1 << 4;
    let member = gzip_member(glyph("").as_bytes());
    let with = |flags: u8, fields: &[u8]| {
        let mut member = member.clone();
        member[3] |= flags;
        member.splice(10..10, fields.iter().copied());
        member
    };
    let edited = |edit: &dyn Fn(&mut Vec<u8>)| {
        let mut member = member.clone();
        edit(&mut member);
        member
    };
    let mut every_field = vec![4, 0, 1, 2, 3, 4];
    every_field.extend_from_slice(b"glyphs.svg\0a comment\0");
    every_field.extend_from_slice(&[0xAB, 0xCD]);
    let mut not_utf8 = glyph("").into_bytes();
    not_utf8.splice(5..5, [0xFF]);
    // (row, the stored bytes, whether the glyph draws)
    let rows: [(&str, Vec<u8>, bool); 13] = [
        ("no optional field", member.clone(), true),
        ("an extra field", with(FEXTRA, &[4, 0, 1, 2, 3, 4]), true),
        ("a file name", with(FNAME, b"glyphs.svg\0"), true),
        ("a comment", with(FCOMMENT, b"a comment\0"), true),
        ("a header CRC", with(FHCRC, &[0xAB, 0xCD]), true),
        (
            "every optional field",
            with(FEXTRA | FNAME | FCOMMENT | FHCRC, &every_field),
            true,
        ),
        ("a reserved flag", with(1 << 5, &[]), false),
        ("a method other than deflate", edited(&|m| m[2] = 7), false),
        (
            "a size one short",
            edited(&|m| {
                let at = m.len() - 4;
                m[at] = m[at].wrapping_sub(1);
            }),
            false,
        ),
        (
            "a member cut short",
            edited(&|m| m.truncate(m.len() - 3)),
            false,
        ),
        ("a header cut short", member[..9].to_vec(), false),
        (
            "an extra field past the end",
            with(FEXTRA, &[0xFF, 0xFF]),
            false,
        ),
        ("text that is not UTF-8", gzip_member(&not_utf8), false),
    ];
    let mut failed = Vec::new();
    for (row, stored, draws) in rows {
        let glyph_render = glyph_render(SvgDocument::stored(1..=1, stored));
        let as_wanted = if draws {
            draws_red(&glyph_render)
        } else {
            refused(&glyph_render)
        };
        if !as_wanted {
            failed.push(format!(
                "{row}: centre {:?}, outline {}, refusals {}, want drawn {draws}",
                glyph_render.centre, glyph_render.outline, glyph_render.refused
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

/// A glyph whose raster makes more passes has a smaller image side: one of
/// 2 048 draws may have 2^26 / 2 048 pixels, a side of 181, so at 256 px
/// per em its 218 × 205 image is oversized and drawn from its outline,
/// where the same square of one draw fits; a glyph of seven nested groups
/// holds eight layers of 2^20 / 8 pixels, a side of 362, so at 512 px its
/// 410 pixel square is oversized. Each fits a size down.
#[test]
pub(crate) fn a_glyph_of_more_passes_has_a_smaller_image_side() {
    let draws = glyph(&r#"<rect x="0" y="-10" width="10" height="10"/>"#.repeat(2_047));
    let one = glyph("");
    let layers = glyph(&format!(
        "{}{}{}",
        r#"<g opacity="0.5">"#.repeat(7),
        red(),
        "</g>".repeat(7)
    ));
    // (row, glyph 1's document, size, the side it may have where it is
    // oversized)
    let rows: [(&str, &str, f32, Option<u32>); 5] = [
        ("2 048 draws at 256 px", &draws, 256.0, Some(181)),
        ("2 048 draws at 128 px", &draws, 128.0, None),
        ("one draw at 256 px", &one, 256.0, None),
        ("eight layers at 512 px", &layers, 512.0, Some(362)),
        ("eight layers at 400 px", &layers, 400.0, None),
    ];
    let mut failed = Vec::new();
    for (row, text, size, oversized) in rows {
        let mut raster = rasterizer(svg_glyph_font(&[SvgDocument::plain(1..=1, text)], &[]));
        let key = GlyphKey::new(FACE, 1, size, SubpixelBin::Zero);
        let found = raster.color_image(key);
        let content = raster.rasterize(key).map(|image| image.content());
        let as_wanted = match (oversized, found) {
            (Some(side), Some(ColorImage::Oversized { max_axis, .. })) => {
                max_axis == side && content == Some(GlyphContent::Mask)
            }
            (None, Some(ColorImage::Image { .. })) => content == Some(GlyphContent::Color),
            _ => false,
        };
        if !as_wanted {
            failed.push(format!("{row}: found {found:?}, drew {content:?}"));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
