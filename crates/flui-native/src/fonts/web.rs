//! The browser's own faces, asked through a canvas (ADR-0644): a page gets no list of them and no files.

use std::cell::RefCell;

use flui_painting::glyphs::{
    GlyphContent, GlyphImage, HostGlyph, HostGlyphMetrics, HostGlyphStyle, HostGlyphs,
};
use wasm_bindgen::JsCast;
use web_sys::{ContextAttributes2d, OffscreenCanvas, OffscreenCanvasRenderingContext2d};

/// The size glyphs are measured at, in pixels: large enough that a width rounded to a part of a pixel is
/// right at any size.
const MEASURED_AT: f32 = 256.0;

/// The largest size asked for, and the longest side of an image.
const MAX_SIDE: u32 = 2048;

/// The stroke that joins two Arabic letters, which has no other ink: a letter beside it takes the form it
/// has beside a letter.
const TATWEEL: char = '\u{640}';

/// How far the ink of a joined letter goes into the one beside it, in pixels: what each leaves of the
/// pixel they share would show as a gap.
const OVERLAP: f64 = 1.0;

/// The browser, drawing one glyph at a time into a canvas that no one sees.
#[derive(Clone, Copy, Debug, Default)]
pub struct BrowserGlyphs(());

impl BrowserGlyphs {
    /// The browser's faces. Nothing is asked of it until a text needs one.
    #[must_use]
    pub const fn new() -> Self {
        Self(())
    }
}

thread_local! {
    /// The canvas, made for the first glyph; `None` inside where the browser gives none that can be read.
    static CANVAS: RefCell<Option<GlyphCanvas>> = RefCell::new(GlyphCanvas::new());
}

fn with_canvas<T>(ask: impl FnOnce(&mut GlyphCanvas) -> Option<T>) -> Option<T> {
    CANVAS.with(|canvas| canvas.try_borrow_mut().ok()?.as_mut().and_then(ask))
}

impl HostGlyphs for BrowserGlyphs {
    fn measure(&self, glyph: &HostGlyph<'_>) -> Option<HostGlyphMetrics> {
        with_canvas(|canvas| {
            let in_colour = may_be_in_colour(glyph) && canvas.is_in_colour(glyph)?;
            canvas.choose(glyph.style, MEASURED_AT);
            let glyph_context = canvas.place(glyph)?;
            #[expect(clippy::cast_possible_truncation, reason = "a few hundred pixels")]
            let width = glyph_context.advance as f32;
            Some(HostGlyphMetrics::new(width / MEASURED_AT, in_colour))
        })
    }

    fn draw(
        &self,
        glyph: &HostGlyph<'_>,
        size: f32,
        offset: f32,
        skew_degrees: i8,
    ) -> Option<GlyphImage> {
        with_canvas(|canvas| canvas.draw(glyph, size, f64::from(offset), skew_degrees))
    }
}

struct GlyphCanvas {
    canvas: OffscreenCanvas,
    context: OffscreenCanvasRenderingContext2d,
    /// What [`Self::choose`] chose last: the canvas reads the text of a font anew each time.
    chosen: Option<(HostGlyphStyle, u32)>,
}

/// A glyph's string, and where the glyph is in it.
struct GlyphContext {
    /// The glyph's characters, between the strokes that join it to its neighbours.
    text: String,
    /// The width of the stroke left of the glyph, and of the glyph.
    before: f64,
    advance: f64,
}

/// A glyph as the canvas has it: its place from the pen on the line, and its pixels, red, green, blue and
/// alpha.
struct GlyphBitmap {
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// Whether the browser may have a picture for `glyph`. A face of text may have one for an arrow, a heart or
/// a sign, which are asked for as text and may still come in colour.
fn may_be_in_colour(glyph: &HostGlyph<'_>) -> bool {
    glyph.style == HostGlyphStyle::Emoji || glyph.cluster.chars().next().is_some_and(is_a_symbol)
}

/// The blocks that hold the characters with an emoji form, but digits and letters.
fn is_a_symbol(character: char) -> bool {
    matches!(u32::from(character), 0x203c | 0x2049 | 0x2100..=0x2bff | 0x3030 | 0x303d | 0x3297 | 0x3299 | 0x1f000..=0x1faff)
}

impl GlyphCanvas {
    const FIRST_SIDE: u32 = 64;

    fn new() -> Option<Self> {
        let canvas = OffscreenCanvas::new(Self::FIRST_SIDE, Self::FIRST_SIDE).ok()?;
        let attributes = ContextAttributes2d::new();
        // The pixels are read after every glyph, so they are kept where reading is quick.
        attributes.set_will_read_frequently(true);
        let context = canvas.get_context_with_context_options("2d", &attributes);
        let context = context.ok()??.dyn_into().ok()?;
        let mut canvas = Self {
            canvas,
            context,
            chosen: None,
        };
        canvas.start_anew();
        if !canvas.can_be_read() {
            tracing::warn!(
                "the browser hides what a page draws into a canvas; characters no face of the page has \
                 stay boxes"
            );
            return None;
        }
        Some(canvas)
    }

    /// What the canvas is told once it is made or emptied: a text starts at the pen and goes right, whatever
    /// the direction of the page.
    fn start_anew(&mut self) {
        self.context.set_text_align("left");
        // web-sys has no setter of it; an old browser has none either, and goes by the page.
        let _ = js_sys::Reflect::set(&self.context, &"direction".into(), &"ltr".into());
        self.chosen = None;
    }

    /// Whether what is drawn comes back: a browser that guards against fingerprints may answer noise.
    fn can_be_read(&self) -> bool {
        self.context.fill_rect(0.0, 0.0, 1.0, 1.0);
        let drawn = self.pixels(2, 1);
        self.context.clear_rect(0.0, 0.0, 1.0, 1.0);
        // One that blurs the lowest bits is read well enough.
        drawn.is_some_and(|drawn| matches!(drawn[..], [_, _, _, 250..=255, _, _, _, 0..=5]))
    }

    fn pixels(&self, width: u32, height: u32) -> Option<Vec<u8>> {
        let (width, height) = (f64::from(width), f64::from(height));
        let image = (self.context)
            .get_image_data(0.0, 0.0, width, height)
            .ok()?;
        Some(image.data().0)
    }

    /// Draws with the face of `style` at `size` from now on.
    fn choose(&mut self, style: HostGlyphStyle, size: f32) {
        let chosen = Some((style, size.to_bits()));
        if self.chosen == chosen {
            return;
        }
        let (weight, families) = match style {
            HostGlyphStyle::BoldText => ("bold", "sans-serif"),
            HostGlyphStyle::Emoji => (
                "normal",
                "'Apple Color Emoji','Segoe UI Emoji','Noto Color Emoji',sans-serif",
            ),
            _ => ("normal", "sans-serif"),
        };
        self.context
            .set_font(&format!("{weight} {size}px {families}"));
        self.chosen = chosen;
    }

    fn width(&self, text: &str) -> Option<f64> {
        let width = self.context.measure_text(text).ok()?.width();
        width.is_finite().then_some(width)
    }

    /// `glyph` as the canvas is given it, in the face chosen.
    fn place(&self, glyph: &HostGlyph<'_>) -> Option<GlyphContext> {
        let HostGlyph {
            cluster,
            style,
            joins_before,
            joins_after,
            ..
        } = *glyph;
        if !joins_before && !joins_after {
            let mut text = cluster.to_owned();
            if style != HostGlyphStyle::Emoji && cluster.chars().all(is_a_symbol) {
                // As a letter, where the face has it as one and as a picture.
                text.push('\u{fe0e}');
            }
            return Some(GlyphContext {
                before: 0.0,
                advance: self.width(&text)?,
                text,
            });
        }
        let stroke = self.width("\u{640}")?;
        let mut text = String::new();
        text.extend(joins_before.then_some(TATWEEL));
        text.push_str(cluster);
        text.extend(joins_after.then_some(TATWEEL));
        let strokes = f64::from(u8::from(joins_before) + u8::from(joins_after));
        let advance = self.width(&text)? - strokes * stroke;
        Some(GlyphContext {
            text,
            // Such letters are written from right to left: what comes after one is left of it.
            before: if joins_after { stroke } else { 0.0 },
            advance: advance.max(0.0),
        })
    }

    /// Whether the browser draws `glyph` in colours of its own.
    fn is_in_colour(&mut self, glyph: &HostGlyph<'_>) -> Option<bool> {
        const ASKED_AT: f32 = 32.0;
        let glyph_bitmap = self.pixels_of(glyph, "#f0f", ASKED_AT, 0.0, 0);
        let glyph_bitmap = glyph_bitmap?;
        let (texels, _) = glyph_bitmap.pixels.as_chunks::<4>();
        let is_another = |[red, green, blue, alpha]: &[u8; 4]| {
            *alpha > 200 && (*red < 200 || *green > 55 || *blue < 200)
        };
        Some(texels.iter().any(is_another))
    }

    fn draw(
        &mut self,
        glyph: &HostGlyph<'_>,
        size: f32,
        offset: f64,
        skew_degrees: i8,
    ) -> Option<GlyphImage> {
        let GlyphBitmap {
            left,
            top,
            width,
            height,
            pixels,
        } = self.pixels_of(glyph, "#000", size, offset, skew_degrees)?;
        let (content, texels) = if glyph.in_colour {
            (GlyphContent::Color, pixels)
        } else {
            let (texels, _) = pixels.as_chunks::<4>();
            let coverage = texels.iter().map(|[_, _, _, alpha]| *alpha).collect();
            (GlyphContent::Mask, coverage)
        };
        GlyphImage::try_new(left, top, width, height, content, texels).ok()
    }

    fn pixels_of(
        &mut self,
        glyph: &HostGlyph<'_>,
        colour: &str,
        size: f32,
        offset: f64,
        skew_degrees: i8,
    ) -> Option<GlyphBitmap> {
        self.choose(glyph.style, size);
        let glyph_context = self.place(glyph)?;
        let around = self.context.measure_text(&glyph_context.text).ok()?;
        // From the pen of the glyph: the ink reaches left and right of it, and above and below the line.
        let mut left = -around.actual_bounding_box_left() - glyph_context.before;
        let mut right = around.actual_bounding_box_right() - glyph_context.before;
        let above = around.actual_bounding_box_ascent().ceil() + 1.0;
        let below = around.actual_bounding_box_descent().ceil() + 1.0;
        let joins = (glyph.joins_before || glyph.joins_after)
            .then(|| self.context.measure_text(TATWEEL.encode_utf8(&mut [0; 2])))
            .and_then(Result::ok);
        // A mark or a stroke of the letter may reach past its room, so the image holds as much as the
        // letter has on that side, and at least where the joining stroke is cut.
        if glyph.joins_after {
            left = left.max(-f64::from(size)).min(-OVERLAP);
        }
        if glyph.joins_before {
            let end = glyph_context.advance;
            right = right.min(end + f64::from(size)).max(end + OVERLAP);
        }
        let slant = f64::from(skew_degrees).to_radians().tan();
        let (lean, back) = (slant * above, slant * below);
        let left = (left + offset + lean.min(0.0) - back.max(0.0)).floor() - 1.0;
        let right = (right + offset + lean.max(0.0) - back.min(0.0)).ceil() + 1.0;
        let (width, height) = (whole(right - left)?, whole(above + below)?);
        let (bearing, top) = (signed(left)?, signed(above)?);
        self.grow_to(width, height);
        // Grown, the canvas has forgotten its font and its colour.
        self.context.set_fill_style_str(colour);
        self.choose(glyph.style, size);
        let context = &self.context;
        context.clear_rect(0.0, 0.0, f64::from(width), f64::from(height));
        context.save();
        let placing = context.transform(1.0, 0.0, -slant, 1.0, offset - left, above);
        let drawn = placing
            .and_then(|()| context.fill_text(&glyph_context.text, -glyph_context.before, 0.0));
        if let Some(stroke) = joins {
            // The strokes beside the letter are no part of it. Only the band they lie in is emptied: the
            // marks over and under the letter may be wider than it is.
            let over = stroke.actual_bounding_box_ascent().ceil() + 1.0;
            let under = stroke.actual_bounding_box_descent().ceil() + 1.0;
            let far = 4.0 * f64::from(size) + glyph_context.before;
            if glyph.joins_after {
                context.clear_rect(-far, -over, far - OVERLAP, over + under);
            }
            if glyph.joins_before {
                context.clear_rect(glyph_context.advance + OVERLAP, -over, far, over + under);
            }
        }
        context.restore();
        drawn.ok()?;
        Some(GlyphBitmap {
            left: bearing,
            top,
            width,
            height,
            pixels: self.pixels(width, height)?,
        })
    }

    /// Makes the canvas hold an image of `width` and `height`.
    fn grow_to(&mut self, width: u32, height: u32) {
        let (has_width, has_height) = (self.canvas.width(), self.canvas.height());
        if has_width >= width && has_height >= height {
            return;
        }
        // A side set is a canvas emptied, with the state of its context.
        self.canvas
            .set_width(has_width.max(width.next_power_of_two()));
        self.canvas
            .set_height(has_height.max(height.next_power_of_two()));
        self.start_anew();
    }
}

/// `side` as a count of pixels; `None` past [`MAX_SIDE`].
fn whole(side: f64) -> Option<u32> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a whole number between the two bounds"
    )]
    let pixels = side as u32;
    (0.0..=f64::from(MAX_SIDE))
        .contains(&side)
        .then_some(pixels)
}

fn signed(place: f64) -> Option<i32> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "a whole number between the two bounds"
    )]
    let pixels = place as i32;
    (place.abs() <= f64::from(4 * MAX_SIDE)).then_some(pixels)
}
