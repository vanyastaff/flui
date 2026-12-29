//! `COLRv1` and `COLRv0` vector colour glyph paint-graph rasterization over
//! `skrifa::color::ColorPainter`.
//!
//! Traverses OpenType `COLR` v0/v1 paint graphs in font units, evaluating nested
//! affine transforms, glyph and box clip stacks, linear / radial (two-circle
//! cone) / sweep gradients with `Pad`, `Repeat`, and `Reflect` extend modes, and
//! premultiplied `CompositeMode` layer blending into a straight-alpha RGBA8
//! [`GlyphImage`].

use flui_foundation::ShortSort as _;
use skrifa::{
    FontRef, GlyphId, MetadataProvider,
    color::{
        Brush, ColorPainter, ColorPalette, ColorStop, CompositeMode, Extend,
        Transform as ColrTransform,
    },
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlineGlyphCollection},
    raw::{
        TableProvider,
        types::{BoundingBox, Point as FontPoint},
    },
};
use zeno::{Format, Mask, Origin, Point, Scratch, Style, Transform as ZenoTransform, Vector};

use super::rasterizer::OutlineBuf;
use super::{GlyphContent, GlyphImage};

/// Maximum colour glyph dimension per axis admitted by the software compositor.
const MAX_COLR_AXIS: u32 = 512;
/// The layers the canvas composites at once, its root included.
pub(super) const MAX_COLR_LAYERS: usize = 8;
/// The clips the canvas holds at once.
pub(super) const MAX_COLR_CLIPS: usize = 16;
/// The pixels the canvas's layers hold at once, together.
pub(super) const MAX_COLR_LAYER_PIXELS: usize = 512 * 512 * 4;

/// OpenType `CPAL` special index meaning "use caller foreground colour".
const FOREGROUND_PALETTE_INDEX: u16 = 0xFFFF;
pub(super) const DEFAULT_FOREGROUND_RGBA: [u8; 4] = [128, 128, 128, 255];

/// 2D affine matrix `[xx, yx, xy, yy, dx, dy]`, mapping Y-up font coordinates
/// into Y-up pixel coordinates for a `COLR` paint, and an SVG glyph's spaces
/// into one another:
/// `x' = xx * x + xy * y + dx`, `y' = yx * x + yy * y + dy`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Affine2d {
    pub(super) xx: f32,
    pub(super) yx: f32,
    pub(super) xy: f32,
    pub(super) yy: f32,
    pub(super) dx: f32,
    pub(super) dy: f32,
}

impl Affine2d {
    pub(super) const IDENTITY: Self = Self::scale_translate(1.0, 1.0, 0.0, 0.0);

    pub(super) const fn scale_translate(sx: f32, sy: f32, dx: f32, dy: f32) -> Self {
        Self {
            xx: sx,
            yx: 0.0,
            xy: 0.0,
            yy: sy,
            dx,
            dy,
        }
    }

    fn then_colr(self, m: ColrTransform) -> Self {
        self.then(Self {
            xx: m.xx,
            yx: m.yx,
            xy: m.xy,
            yy: m.yy,
            dx: m.dx,
            dy: m.dy,
        })
    }

    /// `m` applied first, then `self`.
    pub(super) fn then(self, m: Self) -> Self {
        Self {
            xx: self.xx * m.xx + self.xy * m.yx,
            yx: self.yx * m.xx + self.yy * m.yx,
            xy: self.xx * m.xy + self.xy * m.yy,
            yy: self.yx * m.xy + self.yy * m.yy,
            dx: self.xx * m.dx + self.xy * m.dy + self.dx,
            dy: self.yx * m.dx + self.yy * m.dy + self.dy,
        }
    }

    pub(super) fn apply(self, x: f32, y: f32) -> Point {
        Point::new(
            self.xx * x + self.xy * y + self.dx,
            self.yx * x + self.yy * y + self.dy,
        )
    }

    /// The same map as `zeno` writes it.
    const fn to_zeno(self) -> ZenoTransform {
        ZenoTransform {
            xx: self.xx,
            xy: self.yx,
            yx: self.xy,
            yy: self.yy,
            x: self.dx,
            y: self.dy,
        }
    }

    pub(super) fn inverse(self) -> Option<Self> {
        let det = self.xx * self.yy - self.xy * self.yx;
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        let xx = self.yy * inv;
        let yx = -self.yx * inv;
        let xy = -self.xy * inv;
        let yy = self.xx * inv;
        let dx = -(xx * self.dx + xy * self.dy);
        let dy = -(yx * self.dx + yy * self.dy);
        Some(Self {
            xx,
            yx,
            xy,
            yy,
            dx,
            dy,
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct Aabb {
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

impl Aabb {
    const EMPTY: Self = Self {
        min_x: f32::INFINITY,
        min_y: f32::INFINITY,
        max_x: f32::NEG_INFINITY,
        max_y: f32::NEG_INFINITY,
    };

    const INFINITE: Self = Self {
        min_x: f32::NEG_INFINITY,
        min_y: f32::NEG_INFINITY,
        max_x: f32::INFINITY,
        max_y: f32::INFINITY,
    };

    fn is_valid(self) -> bool {
        self.min_x.is_finite()
            && self.min_y.is_finite()
            && self.max_x.is_finite()
            && self.max_y.is_finite()
            && self.max_x > self.min_x
            && self.max_y > self.min_y
    }

    fn union(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.min(other.min_x),
            min_y: self.min_y.min(other.min_y),
            max_x: self.max_x.max(other.max_x),
            max_y: self.max_y.max(other.max_y),
        }
    }

    fn intersect(self, other: Self) -> Self {
        Self {
            min_x: self.min_x.max(other.min_x),
            min_y: self.min_y.max(other.min_y),
            max_x: self.max_x.min(other.max_x),
            max_y: self.max_y.min(other.max_y),
        }
    }
}

/// Reusable scratch buffers borrowed from [`super::FontRasterizer`] during
/// `COLRv0` / `COLRv1` glyph composition.
pub(super) struct ColrScratch<'a> {
    pub foreground: [u8; 4],
    pub outline: &'a mut OutlineBuf,
    pub scratch: &'a mut Scratch,
    pub mask_buf: &'a mut Vec<u8>,
}

/// The pixels a `COLR` glyph's image covers, as [`rasterize_color_glyph`]
/// places it: `left`, and `top` up from the baseline, of its top-left, and
/// its size. A paint that inks nothing is `0 × 0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ColrBox {
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
}

impl ColrBox {
    /// Whether the compositor draws an image this large: above
    /// [`MAX_COLR_AXIS`] on an axis the glyph is drawn from its outline.
    pub(super) const fn fits(self) -> bool {
        self.width <= MAX_COLR_AXIS && self.height <= MAX_COLR_AXIS
    }

    /// The most pixels a side of the image the compositor draws can have.
    pub(super) const MAX_AXIS: u32 = MAX_COLR_AXIS;
}

/// `glyph_id`'s `COLR` paint and the transform from its font units to
/// pixels at `size`, through `skew` and moved by `offset`; `None` for a glyph
/// without one or a face without a positive `unitsPerEm`.
fn colr_paint<'a>(
    font: &FontRef<'a>,
    glyph_id: GlyphId,
    size: f32,
    offset: Vector,
    skew: Option<ZenoTransform>,
) -> Option<(skrifa::color::ColorGlyph<'a>, Affine2d)> {
    let color_glyph = font.color_glyphs().get(glyph_id)?;
    Some((color_glyph, font_to_pixels(font, size, offset, skew)?))
}

/// The map from `font`'s units, y up, to pixels at `size`, through `skew`
/// and moved by `offset`; `None` for a face without a positive
/// `unitsPerEm`.
pub(super) fn font_to_pixels(
    font: &FontRef<'_>,
    size: f32,
    offset: Vector,
    skew: Option<ZenoTransform>,
) -> Option<Affine2d> {
    let upem = f32::from(font.head().ok()?.units_per_em());
    if upem <= 0.0 {
        return None;
    }
    let scale = size / upem;
    let mut root_ctm = Affine2d::scale_translate(scale, scale, offset.x, offset.y);
    if let Some(skew_tf) = skew {
        let p_x = skew_tf.transform_point(Point::new(1.0, 0.0));
        let p_y = skew_tf.transform_point(Point::new(0.0, 1.0));
        root_ctm = Affine2d {
            xx: p_x.x * scale,
            yx: p_x.y * scale,
            xy: p_y.x * scale,
            yy: p_y.y * scale,
            dx: offset.x,
            dy: offset.y,
        };
    }
    Some(root_ctm)
}

/// The tight pixel box of `color_glyph`'s paint at `location` under
/// `root_ctm`, from its clip box or a dry run of the paint; `None` when the
/// paint fails or its box does not fit `i32`.
fn colr_bounds<'a>(
    color_glyph: &skrifa::color::ColorGlyph<'a>,
    outlines: &OutlineGlyphCollection<'a>,
    location: LocationRef<'a>,
    root_ctm: Affine2d,
    outline: &mut OutlineBuf,
) -> Option<ColrBox> {
    let mut bounds_painter = BoundsPainter {
        outlines,
        location,
        outline,
        ctm_stack: vec![root_ctm],
        clip_stack: vec![Aabb::INFINITE],
        accumulated: Aabb::EMPTY,
    };
    color_glyph.paint(location, &mut bounds_painter).ok()?;
    let aabb = bounds_painter.accumulated;
    pixel_box([aabb.min_x, aabb.min_y, aabb.max_x, aabb.max_y])
}

/// The whole pixels covering `[min_x, min_y, max_x, max_y]`, y up: `0 × 0`
/// for a box without area or not finite, `None` where it does not fit
/// `i32`.
pub(super) fn pixel_box([min_x, min_y, max_x, max_y]: [f32; 4]) -> Option<ColrBox> {
    let aabb = Aabb {
        min_x,
        min_y,
        max_x,
        max_y,
    };
    if !aabb.is_valid() {
        return Some(ColrBox {
            left: 0,
            top: 0,
            width: 0,
            height: 0,
        });
    }

    #[expect(clippy::cast_possible_truncation, reason = "finite pixel bounds")]
    let left = aabb.min_x.floor() as i32;
    #[expect(clippy::cast_possible_truncation, reason = "finite pixel bounds")]
    let bottom = aabb.min_y.floor() as i32;
    #[expect(clippy::cast_possible_truncation, reason = "finite pixel bounds")]
    let right = aabb.max_x.ceil() as i32;
    #[expect(clippy::cast_possible_truncation, reason = "finite pixel bounds")]
    let top = aabb.max_y.ceil() as i32;

    Some(ColrBox {
        left,
        top,
        width: u32::try_from(right.saturating_sub(left)).ok()?,
        height: u32::try_from(top.saturating_sub(bottom)).ok()?,
    })
}

/// The box [`rasterize_color_glyph`] places `glyph_id`'s image at, with the
/// same arguments, without compositing it; `None` where it draws nothing in
/// colour for a reason other than the image's size.
pub(super) fn color_glyph_box(
    font: &FontRef<'_>,
    glyph_id: GlyphId,
    size: f32,
    location: LocationRef<'_>,
    offset: Vector,
    skew: Option<ZenoTransform>,
    outline: &mut OutlineBuf,
) -> Option<ColrBox> {
    let (color_glyph, root_ctm) = colr_paint(font, glyph_id, size, offset, skew)?;
    colr_bounds(
        &color_glyph,
        &font.outline_glyphs(),
        location,
        root_ctm,
        outline,
    )
}

pub(super) fn rasterize_color_glyph(
    font: &FontRef<'_>,
    glyph_id: GlyphId,
    size: f32,
    location: LocationRef<'_>,
    offset: Vector,
    skew: Option<ZenoTransform>,
    work: ColrScratch<'_>,
) -> Option<GlyphImage> {
    let ColrScratch {
        foreground,
        outline,
        scratch,
        mask_buf,
    } = work;
    let (color_glyph, root_ctm) = colr_paint(font, glyph_id, size, offset, skew)?;
    let outlines = font.outline_glyphs();
    let palettes = font.color_palettes();
    let palette = palettes.get(0);

    // 1. Determine tight pixel bounding box via clip-box or dry-run traversal.
    let bounds = colr_bounds(&color_glyph, &outlines, location, root_ctm, outline)?;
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
    if !bounds.fits() {
        return None;
    }

    let mut canvas = ColorGlyphCanvas::try_new(
        &outlines,
        location,
        palette.as_ref(),
        ColrScratch {
            foreground,
            outline,
            scratch,
            mask_buf,
        },
        bounds,
        root_ctm,
    )?;
    color_glyph.paint(location, &mut canvas).ok()?;
    canvas.into_image()
}

struct BoundsPainter<'a, 'b> {
    outlines: &'b OutlineGlyphCollection<'a>,
    location: LocationRef<'a>,
    outline: &'b mut OutlineBuf,
    ctm_stack: Vec<Affine2d>,
    clip_stack: Vec<Aabb>,
    accumulated: Aabb,
}

impl BoundsPainter<'_, '_> {
    fn current_ctm(&self) -> Affine2d {
        self.ctm_stack
            .last()
            .copied()
            .unwrap_or_else(|| Affine2d::scale_translate(1.0, 1.0, 0.0, 0.0))
    }

    fn current_clip(&self) -> Aabb {
        self.clip_stack.last().copied().unwrap_or(Aabb::INFINITE)
    }

    fn glyph_aabb(&mut self, glyph_id: GlyphId) -> Aabb {
        let Some(glyph) = self.outlines.get(glyph_id) else {
            return Aabb::EMPTY;
        };
        self.outline.clear();
        let settings = DrawSettings::unhinted(Size::unscaled(), self.location);
        if glyph.draw(settings, self.outline).is_err() || self.outline.points.is_empty() {
            return Aabb::EMPTY;
        }
        let ctm = self.current_ctm();
        let mut aabb = Aabb::EMPTY;
        for pt in &self.outline.points {
            let p = ctm.apply(pt.x, pt.y);
            aabb.min_x = aabb.min_x.min(p.x);
            aabb.min_y = aabb.min_y.min(p.y);
            aabb.max_x = aabb.max_x.max(p.x);
            aabb.max_y = aabb.max_y.max(p.y);
        }
        aabb
    }
}

impl ColorPainter for BoundsPainter<'_, '_> {
    fn push_transform(&mut self, transform: ColrTransform) {
        let next = self.current_ctm().then_colr(transform);
        self.ctm_stack.push(next);
    }

    fn pop_transform(&mut self) {
        if self.ctm_stack.len() > 1 {
            self.ctm_stack.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        let g = self.glyph_aabb(glyph_id);
        let clipped = self.current_clip().intersect(g);
        self.clip_stack.push(clipped);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        let ctm = self.current_ctm();
        let corners = [
            ctm.apply(clip_box.x_min, clip_box.y_min),
            ctm.apply(clip_box.x_max, clip_box.y_min),
            ctm.apply(clip_box.x_min, clip_box.y_max),
            ctm.apply(clip_box.x_max, clip_box.y_max),
        ];
        let mut box_aabb = Aabb::EMPTY;
        for c in corners {
            box_aabb.min_x = box_aabb.min_x.min(c.x);
            box_aabb.min_y = box_aabb.min_y.min(c.y);
            box_aabb.max_x = box_aabb.max_x.max(c.x);
            box_aabb.max_y = box_aabb.max_y.max(c.y);
        }
        let clipped = self.current_clip().intersect(box_aabb);
        self.clip_stack.push(clipped);
    }

    fn pop_clip(&mut self) {
        if self.clip_stack.len() > 1 {
            self.clip_stack.pop();
        }
    }

    fn fill(&mut self, _brush: Brush<'_>) {
        let clip = self.current_clip();
        if clip.is_valid() {
            self.accumulated = self.accumulated.union(clip);
        }
    }

    fn push_layer(&mut self, _composite_mode: CompositeMode) {}
    fn pop_layer(&mut self) {}
}

/// Whether `glyph_id` has a `COLR` paint in `font`, which the rasterizer
/// draws ahead of any other colour form.
pub(super) fn has_paint(font: &FontRef<'_>, glyph_id: u16) -> bool {
    font.color_glyphs().get(GlyphId::from(glyph_id)).is_some()
}

/// Whether `glyph_id`'s colour paint in `font` reads the foreground: a solid
/// fill or a gradient stop of `CPAL` index `0xFFFF`. `false` for a glyph
/// without a `COLR` entry and for a paint graph that fails to walk, which
/// the rasterizer draws without its colour paint either. Palette indices are
/// not variable, so the default instance answers for every instance.
pub(super) fn paints_foreground(font: &FontRef<'_>, glyph_id: u16) -> bool {
    let Some(color_glyph) = font.color_glyphs().get(GlyphId::from(glyph_id)) else {
        return false;
    };
    let mut probe = ForegroundProbe { reads: false };
    color_glyph
        .paint(LocationRef::default(), &mut probe)
        .is_ok_and(|()| probe.reads)
}

/// A paint-graph walk that records whether a brush names the foreground.
struct ForegroundProbe {
    reads: bool,
}

impl ColorPainter for ForegroundProbe {
    fn push_transform(&mut self, _transform: ColrTransform) {}
    fn pop_transform(&mut self) {}
    fn push_clip_glyph(&mut self, _glyph_id: GlyphId) {}
    fn push_clip_box(&mut self, _clip_box: BoundingBox<f32>) {}
    fn pop_clip(&mut self) {}

    fn fill(&mut self, brush: Brush<'_>) {
        self.reads |= match brush {
            Brush::Solid { palette_index, .. } => palette_index == FOREGROUND_PALETTE_INDEX,
            Brush::LinearGradient { color_stops, .. }
            | Brush::RadialGradient { color_stops, .. }
            | Brush::SweepGradient { color_stops, .. } => color_stops
                .iter()
                .any(|stop| stop.palette_index == FOREGROUND_PALETTE_INDEX),
        };
    }

    fn push_layer(&mut self, _composite_mode: CompositeMode) {}
}

struct LayerBuffer {
    mode: CompositeMode,
    /// Premultiplied linear-ish `[r, g, b, a]` in `[0.0, 1.0]`.
    pixels: Vec<[f32; 4]>,
}

/// The paint [`ColorGlyphCanvas::draw_path`] covers a path with, its colours
/// resolved.
#[derive(Clone, Debug)]
pub(super) enum PathBrush {
    /// One premultiplied colour.
    Solid([f32; 4]),
    /// A gradient whose straight-alpha stops interpolate unpremultiplied,
    /// as SVG specifies, then premultiply; `opacity` scales the result.
    Gradient {
        geometry: PathGradient,
        /// Offsets ascending, colours straight alpha.
        stops: Vec<(f32, [f32; 4])>,
        extend: Extend,
        /// Pixels, y up, to gradient space; `None` for a gradient space
        /// that collapses, which paints nothing.
        from_pixels: Option<Affine2d>,
        opacity: f32,
    },
}

/// Where a [`PathBrush::Gradient`]'s offsets run, in gradient space.
#[derive(Clone, Copy, Debug)]
pub(super) enum PathGradient {
    /// From `p0` at offset 0 to `p1` at offset 1.
    Linear { p0: Point, p1: Point },
    /// From the circle `(c0, r0)` at offset 0 to `(c1, r1)` at offset 1.
    Radial {
        c0: Point,
        r0: f32,
        c1: Point,
        r1: f32,
    },
}

impl PathBrush {
    /// The premultiplied colour at the pixel centre `(px, py)`, y up.
    fn sample(&self, px: f32, py: f32) -> [f32; 4] {
        match self {
            Self::Solid(color) => *color,
            Self::Gradient {
                geometry,
                stops,
                extend,
                from_pixels,
                opacity,
            } => {
                let Some(from_pixels) = from_pixels else {
                    return [0.0; 4];
                };
                let at = from_pixels.apply(px, py);
                let offset = match *geometry {
                    PathGradient::Linear { p0, p1 } => {
                        let (dx, dy) = (p1.x - p0.x, p1.y - p0.y);
                        let length_sq = dx * dx + dy * dy;
                        if length_sq <= 1e-12 {
                            1.0
                        } else {
                            let along = (at.x - p0.x) * dx + (at.y - p0.y) * dy;
                            apply_extend(along / length_sq, *extend)
                        }
                    }
                    PathGradient::Radial { c0, r0, c1, r1 } => {
                        let font_point = |point: Point| FontPoint::new(point.x, point.y);
                        let solved = solve_two_circle_radial(
                            at,
                            font_point(c0),
                            r0,
                            font_point(c1),
                            r1,
                            *extend,
                        );
                        match solved {
                            Some(offset) => offset,
                            None => return [0.0; 4],
                        }
                    }
                };
                if stops.is_empty() {
                    return [0.0; 4];
                }
                let color = eval_stops(offset, stops);
                let alpha = (color[3] * opacity).clamp(0.0, 1.0);
                [color[0] * alpha, color[1] * alpha, color[2] * alpha, alpha]
            }
        }
    }
}

/// The colour-glyph canvas: the layers, clips and transforms a `COLR` paint
/// or an SVG glyph's operations composite into one RGBA image.
pub(super) struct ColorGlyphCanvas<'a, 'b> {
    outlines: &'b OutlineGlyphCollection<'a>,
    location: LocationRef<'a>,
    palette: Option<&'b ColorPalette<'a>>,
    foreground: [u8; 4],
    outline: &'b mut OutlineBuf,
    scratch: &'b mut Scratch,
    mask_buf: &'b mut Vec<u8>,
    left: i32,
    top: i32,
    width: u32,
    height: u32,
    ctm_stack: Vec<Affine2d>,
    clip_stack: Vec<Vec<u8>>,
    layer_stack: Vec<LayerBuffer>,
    overflow_layers: u32,
    overflow_clips: u32,
}

impl ColorGlyphCanvas<'_, '_> {
    fn current_ctm(&self) -> Affine2d {
        self.ctm_stack
            .last()
            .copied()
            .unwrap_or_else(|| Affine2d::scale_translate(1.0, 1.0, 0.0, 0.0))
    }

    fn resolve_palette_color(&self, palette_index: u16, alpha_mul: f32) -> [f32; 4] {
        let [r, g, b, a] = if palette_index == FOREGROUND_PALETTE_INDEX {
            self.foreground
        } else if let Some(rec) = self
            .palette
            .and_then(|pal| pal.colors().get(usize::from(palette_index)))
        {
            [rec.red, rec.green, rec.blue, rec.alpha]
        } else {
            DEFAULT_FOREGROUND_RGBA
        };
        let af = (f32::from(a) / 255.0) * alpha_mul.clamp(0.0, 1.0);
        [
            (f32::from(r) / 255.0) * af,
            (f32::from(g) / 255.0) * af,
            (f32::from(b) / 255.0) * af,
            af,
        ]
    }

    fn rasterize_transformed_outline(&mut self, ctm: Affine2d) -> Vec<u8> {
        let pixel_count = (self.width * self.height) as usize;
        let mut full_mask = vec![0u8; pixel_count];
        if self.outline.is_empty()
            || !transform_outline_within_bounds(&mut self.outline.points, ctm)
        {
            return full_mask;
        }
        self.mask_buf.clear();
        let placement = Mask::with_scratch(self.outline.path(), self.scratch)
            .format(Format::Alpha)
            .origin(Origin::BottomLeft)
            .style(Style::default())
            .inspect(|fmt, w, h| {
                self.mask_buf.resize(fmt.buffer_size(w, h), 0);
            })
            .render_into(&mut self.mask_buf[..], None);

        let dst_x0 = i64::from(placement.left) - i64::from(self.left);
        let dst_y0 = i64::from(self.top) - i64::from(placement.top);
        let target_w = i64::from(self.width);
        let target_h = i64::from(self.height);
        for sy in 0..i64::from(placement.height) {
            let dy = dst_y0 + sy;
            if dy < 0 || dy >= target_h {
                continue;
            }
            for sx in 0..i64::from(placement.width) {
                let dx = dst_x0 + sx;
                if dx < 0 || dx >= target_w {
                    continue;
                }
                let src_idx = (sy as usize) * (placement.width as usize) + (sx as usize);
                let dst_idx = (dy as usize) * (self.width as usize) + (dx as usize);
                full_mask[dst_idx] = self.mask_buf[src_idx];
            }
        }
        full_mask
    }

    fn intersect_with_parent_clip(&self, mut mask: Vec<u8>) -> Vec<u8> {
        if let Some(parent) = self.clip_stack.last() {
            for (m, &p) in mask.iter_mut().zip(parent.iter()) {
                *m = ((u16::from(*m) * u16::from(p) + 127) / 255) as u8;
            }
        }
        mask
    }
}

/// A path the canvas covers: its points and verbs, how it covers, and the
/// map from its space to pixels, y up.
#[derive(Clone, Copy, Debug)]
pub(super) struct CanvasPath<'p> {
    pub(super) points: &'p [Point],
    pub(super) verbs: &'p [zeno::Verb],
    pub(super) style: Style<'static>,
    pub(super) to_pixels: Affine2d,
}

impl<'a, 'b> ColorGlyphCanvas<'a, 'b> {
    /// A transparent canvas over the pixels of `bounds`, a box with area
    /// that [`ColrBox::fits`], whose `COLR` paint maps font units to pixels
    /// by `root_ctm`; `None` where its pixel count does not fit `usize`, and
    /// the glyph draws its outline.
    pub(super) fn try_new(
        outlines: &'b OutlineGlyphCollection<'a>,
        location: LocationRef<'a>,
        palette: Option<&'b ColorPalette<'a>>,
        work: ColrScratch<'b>,
        bounds: ColrBox,
        root_ctm: Affine2d,
    ) -> Option<Self> {
        let pixel_count = (bounds.width as usize).checked_mul(bounds.height as usize)?;
        Some(Self {
            outlines,
            location,
            palette,
            foreground: work.foreground,
            outline: work.outline,
            scratch: work.scratch,
            mask_buf: work.mask_buf,
            left: bounds.left,
            top: bounds.top,
            width: bounds.width,
            height: bounds.height,
            ctm_stack: vec![root_ctm],
            clip_stack: Vec::new(),
            layer_stack: vec![LayerBuffer {
                mode: CompositeMode::SrcOver,
                pixels: vec![[0.0; 4]; pixel_count],
            }],
            overflow_layers: 0,
            overflow_clips: 0,
        })
    }

    /// The root layer as a straight-alpha RGBA8 [`GlyphImage`].
    pub(super) fn into_image(self) -> Option<GlyphImage> {
        let root_pixels = &self.layer_stack.first()?.pixels;
        let mut out = Vec::with_capacity(root_pixels.len() * 4);
        for &[pr, pg, pb, pa] in root_pixels {
            let a = pa.clamp(0.0, 1.0);
            let (r, g, b) = if a > 1e-5 {
                (
                    (pr / a).clamp(0.0, 1.0),
                    (pg / a).clamp(0.0, 1.0),
                    (pb / a).clamp(0.0, 1.0),
                )
            } else {
                (0.0, 0.0, 0.0)
            };
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "clamped [0, 255]"
            )]
            {
                out.push((r * 255.0).round() as u8);
                out.push((g * 255.0).round() as u8);
                out.push((b * 255.0).round() as u8);
                out.push((a * 255.0).round() as u8);
            }
        }
        GlyphImage::try_new(
            self.left,
            self.top,
            self.width,
            self.height,
            GlyphContent::Color,
            out,
        )
        .ok()
    }

    /// `path`'s coverage of the canvas's pixels, row 0 at the top, into
    /// `mask_buf`: rasterized into the canvas's window alone, so a path
    /// that reaches far past it costs no more than the window.
    fn path_coverage(&mut self, path: CanvasPath<'_>) {
        let pixel_count = (self.width * self.height) as usize;
        self.mask_buf.clear();
        self.mask_buf.resize(pixel_count, 0);
        if path.verbs.is_empty() {
            return;
        }
        // Shifts the window's bottom-left pixel to the origin.
        let shift = Vector::new(-(self.left as f32), self.height as f32 - self.top as f32);
        Mask::with_scratch((path.points, path.verbs), self.scratch)
            .format(Format::Alpha)
            .origin(Origin::BottomLeft)
            .style(path.style)
            .transform(Some(path.to_pixels.to_zeno()))
            .size(self.width, self.height)
            .offset(shift)
            .render_into(&mut self.mask_buf[..], None);
    }

    /// Clips what follows to the union of `paths`, inside the clip before;
    /// `false`, with nothing pushed, past [`MAX_COLR_CLIPS`].
    pub(super) fn push_clip_paths<'p>(
        &mut self,
        paths: impl IntoIterator<Item = CanvasPath<'p>>,
    ) -> bool {
        if self.clip_stack.len() >= MAX_COLR_CLIPS {
            return false;
        }
        let mut union = vec![0u8; (self.width * self.height) as usize];
        for path in paths {
            self.path_coverage(path);
            for (u, &m) in union.iter_mut().zip(self.mask_buf.iter()) {
                *u = (*u).max(m);
            }
        }
        let combined = self.intersect_with_parent_clip(union);
        self.clip_stack.push(combined);
        true
    }

    /// Ends the clip [`Self::push_clip_paths`] began.
    pub(super) fn pop_clip_paths(&mut self) {
        self.clip_stack.pop();
    }

    /// Starts a group composited by [`Self::pop_group`]; `false`, with
    /// nothing pushed, past [`MAX_COLR_LAYERS`] or the canvas's pixels.
    pub(super) fn push_group(&mut self) -> bool {
        let pixel_count = (self.width * self.height) as usize;
        let current_pixels = self.layer_stack.len().saturating_mul(pixel_count);
        if self.layer_stack.len() >= MAX_COLR_LAYERS
            || current_pixels.saturating_add(pixel_count) > MAX_COLR_LAYER_PIXELS
        {
            return false;
        }
        self.layer_stack.push(LayerBuffer {
            mode: CompositeMode::SrcOver,
            pixels: vec![[0.0; 4]; pixel_count],
        });
        true
    }

    /// Composites the group [`Self::push_group`] began over the layer below
    /// at `opacity`. Its content was clipped as it was drawn, so the clip is
    /// not applied again.
    pub(super) fn pop_group(&mut self, opacity: f32) {
        if self.layer_stack.len() <= 1 {
            return;
        }
        let Some(group) = self.layer_stack.pop() else {
            return;
        };
        let Some(below) = self.layer_stack.last_mut() else {
            return;
        };
        let opacity = opacity.clamp(0.0, 1.0);
        for (dst, src) in below.pixels.iter_mut().zip(group.pixels) {
            let src = src.map(|channel| channel * opacity);
            *dst = composite_premul(src, *dst, CompositeMode::SrcOver);
        }
    }

    /// Covers `path` with `brush` over the current layer, inside the clip.
    pub(super) fn draw_path(&mut self, path: CanvasPath<'_>, brush: &PathBrush) {
        self.path_coverage(path);
        let (width, left, top) = (self.width, self.left, self.top);
        let clip = self.clip_stack.last();
        let Some(target) = self.layer_stack.last_mut() else {
            return;
        };
        for (idx, &coverage) in self.mask_buf.iter().enumerate() {
            let clip = clip.map_or(255, |mask| mask[idx]);
            if coverage == 0 || clip == 0 {
                continue;
            }
            let cov = f32::from(coverage) / 255.0 * f32::from(clip) / 255.0;
            let (row, col) = (idx as u32 / width, idx as u32 % width);
            let px = left as f32 + col as f32 + 0.5;
            let py = top as f32 - (row as f32 + 0.5);
            let src = brush.sample(px, py).map(|channel| channel * cov);
            target.pixels[idx] = composite_premul(src, target.pixels[idx], CompositeMode::SrcOver);
        }
    }
}

impl ColorPainter for ColorGlyphCanvas<'_, '_> {
    fn push_transform(&mut self, transform: ColrTransform) {
        let next = self.current_ctm().then_colr(transform);
        self.ctm_stack.push(next);
    }

    fn pop_transform(&mut self) {
        if self.ctm_stack.len() > 1 {
            self.ctm_stack.pop();
        }
    }

    fn push_clip_glyph(&mut self, glyph_id: GlyphId) {
        if self.clip_stack.len() >= MAX_COLR_CLIPS {
            self.overflow_clips = self.overflow_clips.saturating_add(1);
            return;
        }
        let pixel_count = (self.width * self.height) as usize;
        let mask = if let Some(glyph) = self.outlines.get(glyph_id) {
            self.outline.clear();
            let settings = DrawSettings::unhinted(Size::unscaled(), self.location);
            if glyph.draw(settings, self.outline).is_ok() {
                self.outline.maybe_close();
                let ctm = self.current_ctm();
                self.rasterize_transformed_outline(ctm)
            } else {
                vec![0u8; pixel_count]
            }
        } else {
            vec![0u8; pixel_count]
        };
        let combined = self.intersect_with_parent_clip(mask);
        self.clip_stack.push(combined);
    }

    fn push_clip_box(&mut self, clip_box: BoundingBox<f32>) {
        if self.clip_stack.len() >= MAX_COLR_CLIPS {
            self.overflow_clips = self.overflow_clips.saturating_add(1);
            return;
        }
        self.outline.clear();
        self.outline.points.extend_from_slice(&[
            Point::new(clip_box.x_min, clip_box.y_min),
            Point::new(clip_box.x_max, clip_box.y_min),
            Point::new(clip_box.x_max, clip_box.y_max),
            Point::new(clip_box.x_min, clip_box.y_max),
        ]);
        self.outline.verbs.extend_from_slice(&[
            zeno::Verb::MoveTo,
            zeno::Verb::LineTo,
            zeno::Verb::LineTo,
            zeno::Verb::LineTo,
            zeno::Verb::Close,
        ]);
        let ctm = self.current_ctm();
        let mask = self.rasterize_transformed_outline(ctm);
        let combined = self.intersect_with_parent_clip(mask);
        self.clip_stack.push(combined);
    }

    fn pop_clip(&mut self) {
        if self.overflow_clips > 0 {
            self.overflow_clips -= 1;
            return;
        }
        self.clip_stack.pop();
    }

    fn fill(&mut self, brush: Brush<'_>) {
        let ctm = self.current_ctm();
        let inv_ctm = ctm.inverse();
        let width = self.width;
        let height = self.height;
        let left = self.left;
        let top = self.top;

        let mut resolved_stops: Vec<(f32, [f32; 4])> = match &brush {
            Brush::Solid { .. } => Vec::new(),
            Brush::LinearGradient { color_stops, .. }
            | Brush::RadialGradient { color_stops, .. }
            | Brush::SweepGradient { color_stops, .. } => color_stops
                .iter()
                .filter(|stop| stop.offset.is_finite())
                .map(|stop: &ColorStop| {
                    let clean_alpha = if stop.alpha.is_finite() {
                        stop.alpha.clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    (
                        stop.offset,
                        self.resolve_palette_color(stop.palette_index, clean_alpha),
                    )
                })
                .collect::<Vec<(f32, [f32; 4])>>(),
        };
        resolved_stops.sort_short_by(|a, b| a.0.total_cmp(&b.0));
        let solid_color = match brush {
            Brush::Solid {
                palette_index,
                alpha,
            } => {
                let clean_alpha = if alpha.is_finite() {
                    alpha.clamp(0.0, 1.0)
                } else {
                    1.0
                };
                Some(self.resolve_palette_color(palette_index, clean_alpha))
            }
            _ if resolved_stops.len() == 1 => Some(resolved_stops[0].1),
            _ => None,
        };

        let Some(target) = self.layer_stack.last_mut() else {
            return;
        };
        let clip_mask = self.clip_stack.last();

        for row in 0..height {
            let py = (top as f32) - (row as f32 + 0.5);
            for col in 0..width {
                let idx = (row * width + col) as usize;
                let cov_u8 = clip_mask.map_or(255, |m| m[idx]);
                if cov_u8 == 0 {
                    continue;
                }
                let cov = f32::from(cov_u8) / 255.0;
                let px = (left as f32) + (col as f32 + 0.5);

                let src = if let Some(c) = solid_color {
                    c
                } else if let Some(inv) = inv_ctm {
                    let fp = inv.apply(px, py);
                    sample_gradient_brush(&brush, fp, &resolved_stops)
                } else {
                    continue;
                };

                let scaled_src = [src[0] * cov, src[1] * cov, src[2] * cov, src[3] * cov];
                target.pixels[idx] =
                    composite_premul(scaled_src, target.pixels[idx], CompositeMode::SrcOver);
            }
        }
    }

    fn push_layer(&mut self, composite_mode: CompositeMode) {
        let pixel_count = (self.width * self.height) as usize;
        let current_pixels = self.layer_stack.len().saturating_mul(pixel_count);
        if self.layer_stack.len() >= MAX_COLR_LAYERS
            || current_pixels.saturating_add(pixel_count) > MAX_COLR_LAYER_PIXELS
        {
            self.overflow_layers = self.overflow_layers.saturating_add(1);
            return;
        }
        self.layer_stack.push(LayerBuffer {
            mode: composite_mode,
            pixels: vec![[0.0; 4]; pixel_count],
        });
    }

    fn pop_layer(&mut self) {
        if self.overflow_layers > 0 {
            self.overflow_layers -= 1;
            return;
        }
        if self.layer_stack.len() <= 1 {
            return;
        }
        let Some(top_layer) = self.layer_stack.pop() else {
            return;
        };
        let Some(dst_layer) = self.layer_stack.last_mut() else {
            return;
        };
        let clip_mask = self.clip_stack.last();
        for (idx, (dst, &src_raw)) in dst_layer
            .pixels
            .iter_mut()
            .zip(top_layer.pixels.iter())
            .enumerate()
        {
            let cov = clip_mask.map_or(1.0, |m| f32::from(m[idx]) / 255.0);
            if cov <= 0.0 {
                continue;
            }
            let src = [
                src_raw[0] * cov,
                src_raw[1] * cov,
                src_raw[2] * cov,
                src_raw[3] * cov,
            ];
            *dst = composite_premul(src, *dst, top_layer.mode);
        }
    }
}

fn sample_gradient_brush(brush: &Brush<'_>, p: Point, stops: &[(f32, [f32; 4])]) -> [f32; 4] {
    if stops.is_empty() {
        return [0.0; 4];
    }
    match *brush {
        Brush::Solid { .. } => [0.0; 4],
        Brush::LinearGradient { p0, p1, extend, .. } => {
            let dx = p1.x - p0.x;
            let dy = p1.y - p0.y;
            let len_sq = dx * dx + dy * dy;
            if len_sq <= 1e-12 {
                return stops.last().map_or([0.0; 4], |s| s.1);
            }
            let t = ((p.x - p0.x) * dx + (p.y - p0.y) * dy) / len_sq;
            eval_stops(apply_extend(t, extend), stops)
        }
        Brush::RadialGradient {
            c0,
            r0,
            c1,
            r1,
            extend,
            ..
        } => {
            let Some(t) = solve_two_circle_radial(p, c0, r0, c1, r1, extend) else {
                return [0.0; 4];
            };
            eval_stops(t, stops)
        }
        Brush::SweepGradient {
            c0,
            start_angle,
            end_angle,
            extend,
            ..
        } => {
            // `skrifa` normalizes COLRv1 sweep angles to clockwise degrees `[0..360]`.
            let dx = p.x - c0.x;
            let dy = p.y - c0.y;
            if dx == 0.0 && dy == 0.0 {
                return stops[0].1;
            }
            let mut deg_ccw = dy.atan2(dx).to_degrees();
            if deg_ccw < 0.0 {
                deg_ccw += 360.0;
            }
            let deg_cw = (360.0 - deg_ccw).rem_euclid(360.0);
            let span = end_angle - start_angle;
            if span.abs() <= 1e-6 {
                return stops.last().map_or([0.0; 4], |s| s.1);
            }
            let t = (deg_cw - start_angle) / span;
            eval_stops(apply_extend(t, extend), stops)
        }
    }
}

fn solve_two_circle_radial(
    pt: Point,
    c0: FontPoint<f32>,
    r0: f32,
    c1: FontPoint<f32>,
    r1: f32,
    extend: Extend,
) -> Option<f32> {
    let cdx = c1.x - c0.x;
    let cdy = c1.y - c0.y;
    let dr = r1 - r0;
    let pdx = pt.x - c0.x;
    let pdy = pt.y - c0.y;

    let qa = cdx * cdx + cdy * cdy - dr * dr;
    let qb = pdx * cdx + pdy * cdy + r0 * dr;
    let qc = pdx * pdx + pdy * pdy - r0 * r0;

    let mut roots = [f32::NAN; 2];
    if qa.abs() < 1e-7 {
        if qb.abs() > 1e-7 {
            roots[0] = 0.5 * qc / qb;
        }
    } else {
        let disc = qb * qb - qa * qc;
        if disc >= 0.0 {
            let root_disc = disc.sqrt();
            roots[0] = (qb + root_disc) / qa;
            roots[1] = (qb - root_disc) / qa;
            if roots[0] < roots[1] {
                roots.swap(0, 1);
            }
        }
    }

    // First prefer the largest valid root inside the `[0.0, 1.0]` cone; if neither
    // root falls in `[0.0, 1.0]`, fall back to the largest root with non-negative
    // cone radius (`r(t) >= 0.0`) under `extend`.
    for t in roots {
        if t.is_finite() && r0 + t * dr >= 0.0 && (0.0..=1.0).contains(&t) {
            return Some(t);
        }
    }
    for t in roots {
        if t.is_finite() && r0 + t * dr >= 0.0 {
            return Some(apply_extend(t, extend));
        }
    }
    None
}

#[inline]
fn apply_extend(t: f32, extend: Extend) -> f32 {
    match extend {
        Extend::Repeat => t.rem_euclid(1.0),
        Extend::Reflect => {
            let u = t.rem_euclid(2.0);
            if u <= 1.0 { u } else { 2.0 - u }
        }
        _ => t.clamp(0.0, 1.0),
    }
}

fn eval_stops(t: f32, stops: &[(f32, [f32; 4])]) -> [f32; 4] {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    let last = stops[stops.len() - 1];
    if t >= last.0 {
        return last.1;
    }
    let idx = stops.partition_point(|&(off, _)| off <= t);
    let (t0, c0) = stops[idx.saturating_sub(1)];
    let (t1, c1) = stops[idx.min(stops.len() - 1)];
    let span = t1 - t0;
    if span <= 1e-6 {
        return c1;
    }
    let f = ((t - t0) / span).clamp(0.0, 1.0);
    [
        c0[0] + (c1[0] - c0[0]) * f,
        c0[1] + (c1[1] - c0[1]) * f,
        c0[2] + (c1[2] - c0[2]) * f,
        c0[3] + (c1[3] - c0[3]) * f,
    ]
}

fn composite_premul(src: [f32; 4], dst: [f32; 4], mode: CompositeMode) -> [f32; 4] {
    let (sr, sg, sb, sa) = (src[0], src[1], src[2], src[3]);
    let (dr, dg, db, da) = (dst[0], dst[1], dst[2], dst[3]);
    match mode {
        CompositeMode::Clear => [0.0; 4],
        CompositeMode::Src => src,
        CompositeMode::Dest => dst,
        CompositeMode::DestOver => [
            dr + sr * (1.0 - da),
            dg + sg * (1.0 - da),
            db + sb * (1.0 - da),
            da + sa * (1.0 - da),
        ],
        CompositeMode::SrcIn => [sr * da, sg * da, sb * da, sa * da],
        CompositeMode::DestIn => [dr * sa, dg * sa, db * sa, da * sa],
        CompositeMode::SrcOut => [
            sr * (1.0 - da),
            sg * (1.0 - da),
            sb * (1.0 - da),
            sa * (1.0 - da),
        ],
        CompositeMode::DestOut => [
            dr * (1.0 - sa),
            dg * (1.0 - sa),
            db * (1.0 - sa),
            da * (1.0 - sa),
        ],
        CompositeMode::SrcAtop => [
            sr * da + dr * (1.0 - sa),
            sg * da + dg * (1.0 - sa),
            sb * da + db * (1.0 - sa),
            da,
        ],
        CompositeMode::DestAtop => [
            dr * sa + sr * (1.0 - da),
            dg * sa + sg * (1.0 - da),
            db * sa + sb * (1.0 - da),
            sa,
        ],
        CompositeMode::Xor => [
            sr * (1.0 - da) + dr * (1.0 - sa),
            sg * (1.0 - da) + dg * (1.0 - sa),
            sb * (1.0 - da) + db * (1.0 - sa),
            sa * (1.0 - da) + da * (1.0 - sa),
        ],
        CompositeMode::Plus => [
            (sr + dr).min(1.0),
            (sg + dg).min(1.0),
            (sb + db).min(1.0),
            (sa + da).min(1.0),
        ],
        CompositeMode::Screen => [
            sr + dr - sr * dr,
            sg + dg - sg * dg,
            sb + db - sb * db,
            sa + da - sa * da,
        ],
        CompositeMode::Multiply => [
            sr * (1.0 - da) + dr * (1.0 - sa) + sr * dr,
            sg * (1.0 - da) + dg * (1.0 - sa) + sg * dg,
            sb * (1.0 - da) + db * (1.0 - sa) + sb * db,
            sa + da - sa * da,
        ],
        CompositeMode::Darken => [
            (sr * da).min(dr * sa) + sr * (1.0 - da) + dr * (1.0 - sa),
            (sg * da).min(dg * sa) + sg * (1.0 - da) + dg * (1.0 - sa),
            (sb * da).min(db * sa) + sb * (1.0 - da) + db * (1.0 - sa),
            sa + da - sa * da,
        ],
        CompositeMode::Lighten => [
            (sr * da).max(dr * sa) + sr * (1.0 - da) + dr * (1.0 - sa),
            (sg * da).max(dg * sa) + sg * (1.0 - da) + dg * (1.0 - sa),
            (sb * da).max(db * sa) + sb * (1.0 - da) + db * (1.0 - sa),
            sa + da - sa * da,
        ],
        CompositeMode::Difference => [
            sr + dr - 2.0 * (sr * da).min(dr * sa),
            sg + dg - 2.0 * (sg * da).min(dg * sa),
            sb + db - 2.0 * (sb * da).min(db * sa),
            sa + da - sa * da,
        ],
        CompositeMode::Exclusion => [
            sr + dr - 2.0 * sr * dr,
            sg + dg - 2.0 * sg * dg,
            sb + db - 2.0 * sb * db,
            sa + da - sa * da,
        ],
        _ => [
            sr + dr * (1.0 - sa),
            sg + dg * (1.0 - sa),
            sb + db * (1.0 - sa),
            sa + da * (1.0 - sa),
        ],
    }
}

const MAX_COLR_MASK_AXIS: f32 = 2048.0;

/// Transforms `points` by `ctm` in place and returns `false` if any transformed
/// point is non-finite or if the transformed extent exceeds `MAX_COLR_MASK_AXIS`.
fn transform_outline_within_bounds(points: &mut [Point], ctm: Affine2d) -> bool {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for pt in points {
        let transformed = ctm.apply(pt.x, pt.y);
        if !transformed.x.is_finite() || !transformed.y.is_finite() {
            return false;
        }
        min_x = min_x.min(transformed.x);
        max_x = max_x.max(transformed.x);
        min_y = min_y.min(transformed.y);
        max_y = max_y.max(transformed.y);
        *pt = transformed;
    }
    let span_x = max_x - min_x;
    let span_y = max_y - min_y;
    span_x.is_finite()
        && span_y.is_finite()
        && span_x <= MAX_COLR_MASK_AXIS
        && span_y <= MAX_COLR_MASK_AXIS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colr_transform_rejects_non_finite_and_oversized_outlines() {
        let mut huge = [Point::new(0.0, 0.0), Point::new(10.0, 10.0)];
        assert!(
            !transform_outline_within_bounds(
                &mut huge,
                Affine2d::scale_translate(500.0, 1.0, 0.0, 0.0)
            ),
            "transformed extent > MAX_COLR_MASK_AXIS must be rejected"
        );

        let mut non_finite = [Point::new(0.0, 0.0), Point::new(1.0, 1.0)];
        assert!(
            !transform_outline_within_bounds(
                &mut non_finite,
                Affine2d::scale_translate(f32::INFINITY, 1.0, 0.0, 0.0)
            ),
            "non-finite transformed points must be rejected"
        );

        let mut valid = [Point::new(0.0, 0.0), Point::new(32.0, 32.0)];
        assert!(
            transform_outline_within_bounds(
                &mut valid,
                Affine2d::scale_translate(2.0, 2.0, 1.0, -1.0)
            ),
            "in-bounds finite transform must be accepted"
        );
    }

    #[test]
    fn glyph_key_foreground_color_distinguishes_colr_variants() {
        use crate::glyphs::{FaceKey, GlyphKey, SubpixelBin};

        let face = FaceKey {
            blob_id: 7,
            index: 0,
        };
        let base = GlyphKey::new(face, 42, 24.0, SubpixelBin::Zero);
        let red = base.with_foreground([255, 0, 0, 255]);
        let blue = base.with_foreground([0, 0, 255, 255]);

        assert_eq!(base.foreground(), None);
        assert_eq!(red.foreground(), Some([255, 0, 0, 255]));
        assert_ne!(base, red);
        assert_ne!(red, blue);
    }
}
