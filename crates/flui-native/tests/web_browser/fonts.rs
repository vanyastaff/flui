//! The browser's own faces: what it says a glyph measures and what it draws, against a canvas of the page
//! that is given the whole text (ADR-0644).

use std::sync::Arc;

use flui_foundation::TextDirection;
use flui_native::fonts::BrowserGlyphs;
use flui_painting::glyphs::{
    FontRasterizer, GlyphContent, GlyphImage, GlyphRasterizer, HostGlyph, HostGlyphStyle,
    HostGlyphs, SubpixelBin,
};
use flui_painting::typography::{FontWeight, TextSpan, TextStyle};
use flui_painting::{FontCollection, TextContext, TextPainter};
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen(inline_js = r#"
const canvas = new OffscreenCanvas(600, 120);
const context = canvas.getContext('2d', { willReadFrequently: true });
export function widthOf(font, text) {
    context.font = font;
    return context.measureText(text).width;
}
// The coverage of each pixel of 600 by 120, the text's line starting at (20, 80).
export function drawnWhole(font, text) {
    context.clearRect(0, 0, 600, 120);
    context.font = font;
    context.fillText(text, 20, 80);
    return new Uint8Array(context.getImageData(0, 0, 600, 120).data.filter((_, at) => at % 4 === 3));
}
"#)]
extern "C" {
    #[wasm_bindgen(js_name = widthOf)]
    fn width_of(font: &str, text: &str) -> f64;
    #[wasm_bindgen(js_name = drawnWhole)]
    fn drawn_whole(font: &str, text: &str) -> Vec<u8>;
}

const SIDES: (usize, usize) = (600, 120);

/// `text` at 32 px as FLUI lays it out over the browser's glyphs: its width, and its coverage where
/// [`drawn_whole`] has it.
fn laid_out(text: &str, style: TextStyle) -> (f64, Vec<u8>) {
    let fonts = FontCollection::new();
    fonts.set_host_glyphs(Arc::new(of_a_page_from_right_to_left()));
    let mut context = TextContext::new(&fonts);
    let mut painter = TextPainter::new()
        .with_text(TextSpan::new(text).with_style(style.with_font_size(32.0)))
        .with_text_direction(TextDirection::Ltr);
    painter
        .layout(&mut context, 0.0, f64::INFINITY)
        .expect("it lays out");
    let mut rasterizer = FontRasterizer::new();
    rasterizer.set_host_glyphs(Some(Arc::new(of_a_page_from_right_to_left())));
    let mut pixels = vec![0_u8; SIDES.0 * SIDES.1];
    let paragraph = painter.shaped();
    for run in paragraph.runs() {
        let key = rasterizer.fonts_mut().prepare_run(&run).expect("a face");
        let down = f64::from(80.0 - run.baseline().round());
        for placed in run.placed_glyphs(key, (20.0, down), (0.0, 0.0), 1.0) {
            let image = rasterizer
                .rasterize(placed.key)
                .expect("the browser draws it");
            lay(&image, (placed.x, placed.y), &mut pixels);
        }
    }
    (painter.width(), pixels)
}

fn lay(image: &GlyphImage, (x, y): (i32, i32), pixels: &mut [u8]) {
    let bytes = image.content().bytes_per_texel() as usize;
    let (left, top) = (x + image.left(), y - image.top());
    for (at, texel) in image.data().chunks_exact(bytes).enumerate() {
        let at = i32::try_from(at).expect("a small image");
        let width = i32::try_from(image.width()).expect("a small image");
        let (x, y) = (left + at % width, top + at / width);
        let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
            continue;
        };
        if x < SIDES.0 && y < SIDES.1 {
            let held = &mut pixels[y * SIDES.0 + x];
            *held = (*held).max(texel[bytes - 1]);
        }
    }
}

/// A text drawn a glyph at a time, in the places FLUI gives them, is the text the browser draws whole, as
/// wide and with the same ink: each letter in its form, each emoji one picture.
#[wasm_bindgen_test]
fn a_text_of_any_script_looks_as_the_browser_has_it() {
    let bold = TextStyle::new().with_font_weight(FontWeight::BOLD);
    for (text, style, font) in [
        ("蓝色水壶", TextStyle::new(), "32px sans-serif"),
        ("蓝色水壶", bold, "bold 32px sans-serif"),
        ("青いやかん", TextStyle::new(), "32px sans-serif"),
        ("주전자", TextStyle::new(), "32px sans-serif"),
        ("नीलीकेतली", TextStyle::new(), "32px sans-serif"),
        ("กาน้ำสีฟ้า", TextStyle::new(), "32px sans-serif"),
        ("غلاية", TextStyle::new(), "32px sans-serif"),
        ("السلام", TextStyle::new(), "32px sans-serif"),
        // A mark wider than its letter.
        ("لُّغَةٌ", TextStyle::new(), "32px sans-serif"),
        ("ಕ್ಷೀರ", TextStyle::new(), "32px sans-serif"),
        (
            "👍🏽👨‍👩‍👧🇫🇷",
            TextStyle::new(),
            "32px 'Noto Color Emoji',sans-serif",
        ),
    ] {
        let (width, pixels) = laid_out(text, style);
        // The browser rounds the width of a bitmap emoji to a pixel at each size.
        let rounding = if text.contains('👍') { 0.5 } else { 0.1 };
        let whole = width_of(font, text);
        assert!(
            (width - whole).abs() < rounding,
            "{text}: {width}, not {whole}"
        );
        let whole = drawn_whole(font, text);
        // Chrome rounds the place of a letter in a text, by less than a pixel: thin strokes show it most.
        let percent = if text == "لُّغَةٌ" { 4 } else { 2 };
        let inked: u64 = whole.iter().map(|ink| u64::from(*ink)).sum();
        let apart = pixels.iter().zip(&whole);
        let apart: u64 = apart
            .map(|(ours, its)| u64::from(ours.abs_diff(*its)))
            .sum();
        assert!(
            inked > 0 && apart * 100 < percent * inked,
            "{text}: {apart} of {inked}"
        );
    }
}

/// Text is a mask and an emoji is in colour; both have ink, and reach no further than they say.
#[wasm_bindgen_test]
fn a_glyph_comes_as_what_it_is() {
    let browser = of_a_page_from_right_to_left();
    let draw = |cluster, style| {
        let glyph = HostGlyph::new(cluster, style);
        let glyph = glyph.coloured(browser.measure(&glyph).expect("it is measured").in_colour);
        browser
            .draw(&glyph, 40.0, SubpixelBin::Two.offset(), 0)
            .expect("an image")
    };
    let letter = draw("か", HostGlyphStyle::Text);
    assert_eq!(letter.content(), GlyphContent::Mask);
    assert!(letter.data().contains(&255));
    assert!(letter.width() < 60 && letter.height() < 60);
    // A sign that has a form of its own for text comes in that form.
    for sign in ["☎", "♥", "▶"] {
        assert_eq!(
            draw(sign, HostGlyphStyle::Text).content(),
            GlyphContent::Mask
        );
    }

    let emoji = draw("👍", HostGlyphStyle::Emoji);
    assert_eq!(emoji.content(), GlyphContent::Color);
    let (texels, _) = emoji.data().as_chunks::<4>();
    assert!(
        texels
            .iter()
            .any(|[red, _, blue, alpha]| *alpha == 255 && red.abs_diff(*blue) > 60)
    );
}

/// The glyphs of a page written from right to left. Its canvas is made in that direction, and every test
/// here draws in it: a glyph starts at its pen all the same.
fn of_a_page_from_right_to_left() -> BrowserGlyphs {
    let root = web_sys::window()
        .and_then(|window| window.document())
        .and_then(|document| document.document_element())
        .expect("a page");
    root.set_attribute("dir", "rtl").expect("it is set");
    let browser = BrowserGlyphs::new();
    // Wider than a canvas is at first, in the one colour it is asked for though an emoji is looked for.
    let measured = browser.measure(&HostGlyph::new("かかか", HostGlyphStyle::Emoji));
    root.remove_attribute("dir").expect("it is taken away");
    assert!(!measured.expect("it is measured").in_colour);
    browser
}
