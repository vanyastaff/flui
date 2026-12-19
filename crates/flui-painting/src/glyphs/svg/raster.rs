//! A converted SVG glyph drawn on the colour-glyph canvas, its paint
//! resolved now: `currentColor` from the key's foreground, a CPAL variable
//! from the face's first palette (ADR-0476 §3).

use skrifa::color::{ColorPalette, Extend};
use skrifa::{FontRef, MetadataProvider, instance::LocationRef};
use zeno::{Point, Stroke, Style, Transform as ZenoTransform, Vector};

use super::{
    MAX_SVG_RASTER_WORK, SvgColor, SvgGlyph, SvgGradientShape, SvgOp, SvgPaint, SvgPen, SvgShape,
    SvgSpread,
};
use crate::glyphs::colr::{
    Affine2d, CanvasPath, ColorGlyphCanvas, ColrBox, ColrScratch, MAX_COLR_LAYER_PIXELS, PathBrush,
    PathGradient, font_to_pixels, pixel_box,
};
use crate::glyphs::{GlyphContent, GlyphImage};

/// Where an SVG glyph's image lies, and the most pixels a side of it can
/// have: the canvas's axis bound, or less where the glyph's groups need more
/// layers than the canvas's pixels hold at that size, or its passes more
/// pixels than [`MAX_SVG_RASTER_WORK`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::glyphs) struct SvgImageBox {
    pub(in crate::glyphs) bounds: ColrBox,
    pub(in crate::glyphs) max_axis: u32,
}

impl SvgImageBox {
    pub(in crate::glyphs) const fn fits(self) -> bool {
        self.bounds.width <= self.max_axis && self.bounds.height <= self.max_axis
    }
}

/// Glyph space, y down, to pixels, y up, at `size` through `skew` and moved
/// by `offset`.
fn glyph_to_pixels(
    font: &FontRef<'_>,
    size: f32,
    offset: Vector,
    skew: Option<ZenoTransform>,
) -> Option<Affine2d> {
    let flip = Affine2d::scale_translate(1.0, -1.0, 0.0, 0.0);
    Some(font_to_pixels(font, size, offset, skew)?.then(flip))
}

/// The box [`rasterize_svg_glyph`] places `glyph`'s image at, with the same
/// arguments, without drawing it.
pub(in crate::glyphs) fn svg_glyph_box(
    glyph: &SvgGlyph,
    font: &FontRef<'_>,
    size: f32,
    offset: Vector,
    skew: Option<ZenoTransform>,
) -> Option<SvgImageBox> {
    let to_pixels = glyph_to_pixels(font, size, offset, skew)?;
    let bounds = match glyph.ink {
        Some(ink) => {
            let ink = ink.mapped(to_pixels);
            pixel_box([ink.min_x, ink.min_y, ink.max_x, ink.max_y])?
        }
        None => ColrBox {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
        },
    };
    // Each group holds a layer of the image's pixels beside the root's, and
    // each pass of the raster covers the image's pixels once.
    let layers = glyph.groups.saturating_add(1);
    let passes = glyph.passes.max(1);
    let pixels = (MAX_COLR_LAYER_PIXELS / layers).min(MAX_SVG_RASTER_WORK / passes);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the square root of a pixel count is far below u32::MAX"
    )]
    let side = (pixels as f64).sqrt().floor() as u32;
    Some(SvgImageBox {
        bounds,
        max_axis: side.min(ColrBox::MAX_AXIS),
    })
}

/// `glyph` drawn at `size`, through `skew` and moved by `offset`: `None`
/// where its image is larger than [`svg_glyph_box`]'s `max_axis`, or the
/// canvas refuses a clip or a group, and the rasterizer draws the outline.
pub(in crate::glyphs) fn rasterize_svg_glyph(
    glyph: &SvgGlyph,
    font: &FontRef<'_>,
    size: f32,
    offset: Vector,
    skew: Option<ZenoTransform>,
    work: ColrScratch<'_>,
) -> Option<GlyphImage> {
    let image = svg_glyph_box(glyph, font, size, offset, skew)?;
    let bounds = image.bounds;
    if bounds.width == 0 || bounds.height == 0 {
        return GlyphImage::try_new(
            bounds.left,
            bounds.top,
            0,
            0,
            GlyphContent::Color,
            Vec::new(),
        )
        .ok();
    }
    if !image.fits() {
        return None;
    }
    let to_pixels = glyph_to_pixels(font, size, offset, skew)?;
    let foreground = work.foreground;
    let palettes = font.color_palettes();
    let palette = palettes.get(0);
    let outlines = font.outline_glyphs();
    let mut canvas = ColorGlyphCanvas::try_new(
        &outlines,
        LocationRef::default(),
        None,
        work,
        bounds,
        to_pixels,
    )?;
    let mut group_opacities = Vec::new();
    for op in &glyph.ops {
        match op {
            SvgOp::Draw {
                shape,
                paint,
                opacity,
            } => {
                let path = canvas_path(shape, to_pixels);
                let brush = brush(
                    paint,
                    *opacity,
                    foreground,
                    palette.as_ref(),
                    path.to_pixels,
                );
                canvas.draw_path(path, &brush);
            }
            SvgOp::PushClip(shapes) => {
                let paths = shapes.iter().map(|shape| canvas_path(shape, to_pixels));
                if !canvas.push_clip_paths(paths) {
                    return None;
                }
            }
            SvgOp::PopClip => canvas.pop_clip_paths(),
            SvgOp::PushGroup { opacity } => {
                // The conversion bounds the nesting, and the box the pixels;
                // a refusal here is drawn as the outline, never dropped.
                if !canvas.push_group() {
                    return None;
                }
                group_opacities.push(*opacity);
            }
            SvgOp::PopGroup => canvas.pop_group(group_opacities.pop().unwrap_or(1.0)),
        }
    }
    canvas.into_image()
}

fn canvas_path(shape: &SvgShape, to_pixels: Affine2d) -> CanvasPath<'_> {
    let style = match shape.pen {
        SvgPen::Fill(rule) => Style::Fill(rule),
        SvgPen::Stroke {
            width,
            join,
            cap,
            miter_limit,
        } => {
            let mut stroke = Stroke::new(width);
            stroke.join(join).cap(cap).miter_limit(miter_limit);
            Style::Stroke(stroke)
        }
    };
    CanvasPath {
        points: &shape.path.points,
        verbs: &shape.path.verbs,
        style,
        to_pixels: to_pixels.then(shape.to_glyph),
    }
}

/// `color` resolved: `currentColor` is `foreground`, a CPAL variable the
/// palette's entry, else its fallback.
fn resolve(color: SvgColor, foreground: [u8; 4], palette: Option<&ColorPalette<'_>>) -> [u8; 4] {
    match color {
        SvgColor::Rgba(rgba) => rgba,
        SvgColor::CurrentColor => foreground,
        SvgColor::Palette { index, fallback } => palette
            .and_then(|palette| palette.colors().get(usize::from(index)))
            .map_or(fallback, |entry| {
                [entry.red, entry.green, entry.blue, entry.alpha]
            }),
    }
}

/// `rgba` as straight-alpha floats, its alpha scaled by `opacity`.
fn straight(rgba: [u8; 4], opacity: f32) -> [f32; 4] {
    let [r, g, b, a] = rgba.map(|channel| f32::from(channel) / 255.0);
    [r, g, b, (a * opacity).clamp(0.0, 1.0)]
}

/// The canvas brush `paint` draws at `opacity`, for a shape whose space maps
/// to pixels by `shape_to_pixels`.
fn brush(
    paint: &SvgPaint,
    opacity: f32,
    foreground: [u8; 4],
    palette: Option<&ColorPalette<'_>>,
    shape_to_pixels: Affine2d,
) -> PathBrush {
    match paint {
        SvgPaint::Color(color) => {
            let [r, g, b, a] = straight(resolve(*color, foreground, palette), opacity);
            PathBrush::Solid([r * a, g * a, b * a, a])
        }
        SvgPaint::Gradient(gradient) => {
            let stops = gradient
                .stops
                .iter()
                .map(|stop| {
                    let color = resolve(stop.color, foreground, palette);
                    (stop.offset, straight(color, stop.opacity))
                })
                .collect::<Vec<(f32, [f32; 4])>>();
            let geometry = match gradient.shape {
                SvgGradientShape::Linear { x1, y1, x2, y2 } => PathGradient::Linear {
                    p0: Point::new(x1, y1),
                    p1: Point::new(x2, y2),
                },
                SvgGradientShape::Radial {
                    cx,
                    cy,
                    r,
                    fx,
                    fy,
                    fr,
                } => PathGradient::Radial {
                    c0: Point::new(fx, fy),
                    r0: fr,
                    c1: Point::new(cx, cy),
                    r1: r,
                },
            };
            let extend = match gradient.spread {
                SvgSpread::Pad => Extend::Pad,
                SvgSpread::Reflect => Extend::Reflect,
                SvgSpread::Repeat => Extend::Repeat,
            };
            PathBrush::Gradient {
                geometry,
                stops,
                extend,
                from_pixels: shape_to_pixels.then(gradient.to_local).inverse(),
                opacity,
            }
        }
    }
}
