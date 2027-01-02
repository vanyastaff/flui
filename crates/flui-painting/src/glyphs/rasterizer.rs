//! [`FontRasterizer`]: unified `skrifa` glyph scaler for outlines, `COLRv0`/`COLRv1`,
//! embedded bitmap strikes (`CBDT`/`sbix`), and 3-channel `MSDF` fields.

use skrifa::{
    GlyphId, MetadataProvider,
    instance::{LocationRef, NormalizedCoord, Size},
    outline::{
        DrawSettings, HintingInstance, HintingMode, LcdLayout, OutlineGlyphCollection,
        OutlineGlyphFormat, OutlinePen,
    },
};
use zeno::{
    Angle, Command, Format, Mask, Origin, PathData, Placement, Point, Scratch, Style, Transform,
    Vector, Verb,
};

use std::sync::Arc;

use rustc_hash::FxHashMap;

use super::color_glyph::ColorImage;
use super::host_glyphs::HostGlyphs;
use super::key::{GlyphKey, Synthesis};
use super::registry::FontRegistry;
use super::{FieldFineness, GlyphContent, GlyphImage, GlyphRasterizer};

const MAX_CACHED_HINT_INSTANCES: usize = 8;

const HINTING_MODE: HintingMode = HintingMode::Smooth {
    lcd_subpixel: Some(LcdLayout::Horizontal),
    preserve_linear_metrics: true,
};

struct HintingEntry {
    id: [u64; 2],
    size: Size,
    coords: Vec<NormalizedCoord>,
    instance: HintingInstance,
    serial: u64,
}

#[derive(Default)]
struct HintingCache {
    glyf_entries: Vec<HintingEntry>,
    cff_entries: Vec<HintingEntry>,
    other_entries: Vec<HintingEntry>,
    serial: u64,
}

impl HintingCache {
    fn get(
        &mut self,
        id: [u64; 2],
        outlines: &OutlineGlyphCollection<'_>,
        size: Size,
        coords: &[NormalizedCoord],
    ) -> Option<&HintingInstance> {
        let entries = match outlines.format()? {
            OutlineGlyphFormat::Glyf => &mut self.glyf_entries,
            OutlineGlyphFormat::Cff | OutlineGlyphFormat::Cff2 => &mut self.cff_entries,
            OutlineGlyphFormat::Varc => &mut self.other_entries,
        };
        let mut oldest_serial = u64::MAX;
        let mut oldest_index = 0;
        let mut found: Option<(usize, bool)> = None;
        for (ix, entry) in entries.iter().enumerate() {
            if entry.id == id && entry.size == size && entry.coords.as_slice() == coords {
                found = Some((ix, true));
                break;
            }
            if entry.serial < oldest_serial {
                oldest_serial = entry.serial;
                oldest_index = ix;
            }
        }
        let (entry_ix, is_current) = match found {
            Some(hit) => hit,
            None if entries.len() < MAX_CACHED_HINT_INSTANCES => {
                let instance = HintingInstance::new(outlines, size, coords, HINTING_MODE).ok()?;
                let ix = entries.len();
                entries.push(HintingEntry {
                    id,
                    size,
                    coords: coords.to_vec(),
                    instance,
                    serial: 0,
                });
                (ix, true)
            }
            None => (oldest_index, false),
        };
        let entry = entries.get_mut(entry_ix)?;
        self.serial = self.serial.saturating_add(1);
        entry.serial = self.serial;
        if !is_current {
            entry.id = id;
            entry.size = size;
            entry.coords.clear();
            entry.coords.extend_from_slice(coords);
            entry
                .instance
                .reconfigure(outlines, size, coords, HINTING_MODE)
                .ok()?;
        }
        Some(&entry.instance)
    }
}

/// Reusable Y-up glyph outline buffer shared by coverage, `COLR`, and `MSDF` paths.
#[derive(Debug, Default)]
pub(super) struct OutlineBuf {
    pub points: Vec<Point>,
    pub verbs: Vec<Verb>,
}

impl OutlineBuf {
    pub fn clear(&mut self) {
        self.points.clear();
        self.verbs.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.verbs.is_empty()
    }

    pub fn path(&self) -> impl PathData + '_ {
        (self.points.as_slice(), self.verbs.as_slice())
    }

    /// Draws what it holds with `pen`.
    pub fn trace(&self, pen: &mut impl OutlinePen) {
        for segment in self.path().commands() {
            match segment {
                Command::MoveTo(to) => pen.move_to(to.x, to.y),
                Command::LineTo(to) => pen.line_to(to.x, to.y),
                Command::QuadTo(by, to) => pen.quad_to(by.x, by.y, to.x, to.y),
                Command::CurveTo(by, on, to) => pen.curve_to(by.x, by.y, on.x, on.y, to.x, to.y),
                Command::Close => pen.close(),
            }
        }
    }

    pub fn maybe_close(&mut self) {
        if !self.verbs.is_empty() && self.verbs.last() != Some(&Verb::Close) {
            self.verbs.push(Verb::Close);
        }
    }

    pub fn transform(&mut self, transform: &Transform) {
        for p in &mut self.points {
            *p = transform.transform_point(*p);
        }
    }

    pub fn embolden(&mut self, x_strength: f32, y_strength: f32) {
        if self.points.is_empty() {
            return;
        }
        let winding = compute_winding(&self.points);
        let mut point_start = 0;
        let mut pos = 0;
        for verb in &self.verbs {
            match *verb {
                Verb::MoveTo | Verb::Close => {
                    let Some(points) = self.points.get_mut(point_start..pos) else {
                        return;
                    };
                    if !points.is_empty() {
                        embolden_contour(points, winding, x_strength, y_strength);
                    }
                    point_start = pos;
                    if *verb == Verb::MoveTo {
                        pos += 1;
                    }
                }
                Verb::LineTo => pos += 1,
                Verb::QuadTo => pos += 2,
                Verb::CurveTo => pos += 3,
            }
        }
        if pos > point_start
            && let Some(points) = self.points.get_mut(point_start..pos)
        {
            embolden_contour(points, winding, x_strength, y_strength);
        }
    }
}

impl OutlinePen for OutlineBuf {
    fn move_to(&mut self, x: f32, y: f32) {
        self.maybe_close();
        self.points.push(Point::new(x, y));
        self.verbs.push(Verb::MoveTo);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.points.push(Point::new(x, y));
        self.verbs.push(Verb::LineTo);
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.points.push(Point::new(cx0, cy0));
        self.points.push(Point::new(x, y));
        self.verbs.push(Verb::QuadTo);
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.points.push(Point::new(cx0, cy0));
        self.points.push(Point::new(cx1, cy1));
        self.points.push(Point::new(x, y));
        self.verbs.push(Verb::CurveTo);
    }

    fn close(&mut self) {
        self.verbs.push(Verb::Close);
    }
}

fn compute_winding(points: &[Point]) -> u8 {
    let Some(&last_pt) = points.last() else {
        return 0;
    };
    let mut area = 0.0_f32;
    let mut prev = last_pt;
    for cur in points {
        area += (cur.y - prev.y) * (cur.x + prev.x);
        prev = *cur;
    }
    u8::from(area > 0.0)
}

fn embolden_contour(points: &mut [Point], winding: u8, x_strength: f32, y_strength: f32) {
    if points.is_empty() {
        return;
    }
    let last = points.len() - 1;
    let mut cur_ix = last;
    let mut next_ix = 0;
    let mut start_ix = usize::MAX;
    let mut out_len;
    let mut in_len = 0.0_f32;
    let mut anchor_len = 0.0_f32;
    let mut anchor = Point::ZERO;
    let mut out;
    let mut in_dir = Point::ZERO;
    while next_ix != cur_ix && cur_ix != start_ix {
        if next_ix == start_ix {
            out = anchor;
            out_len = anchor_len;
        } else {
            out = points[next_ix] - points[cur_ix];
            out_len = out.length();
            if out_len == 0.0 {
                next_ix = if next_ix < last { next_ix + 1 } else { 0 };
                continue;
            }
            let inv = 1.0 / out_len;
            out.x *= inv;
            out.y *= inv;
        }
        if in_len == 0.0 {
            cur_ix = next_ix;
        } else {
            if start_ix == usize::MAX {
                start_ix = cur_ix;
                anchor = in_dir;
                anchor_len = in_len;
            }
            let mut dot = (in_dir.x * out.x) + (in_dir.y * out.y);
            let shift = if dot > -0.9396 {
                dot += 1.0;
                let mut sx = in_dir.y + out.y;
                let mut sy = in_dir.x + out.x;
                if winding == 0 {
                    sx = -sx;
                } else {
                    sy = -sy;
                }
                let mut cross = (out.x * in_dir.y) - (out.y * in_dir.x);
                if winding == 0 {
                    cross = -cross;
                }
                let min_len = in_len.min(out_len);
                if x_strength * cross <= min_len * dot {
                    sx = sx * x_strength / dot;
                } else {
                    sx = sx * min_len / cross;
                }
                if y_strength * cross <= min_len * dot {
                    sy = sy * y_strength / dot;
                } else {
                    sy = sy * min_len / cross;
                }
                Point::new(sx, sy)
            } else {
                Point::ZERO
            };

            while cur_ix != next_ix {
                points[cur_ix].x += x_strength + shift.x;
                points[cur_ix].y += y_strength + shift.y;
                cur_ix = if cur_ix < last { cur_ix + 1 } else { 0 };
            }
        }
        in_dir = out;
        in_len = out_len;
        next_ix = if next_ix < last { next_ix + 1 } else { 0 };
    }
}

/// Rasterizes [`GlyphKey`]s directly from `skrifa` font tables: `COLRv1`/`COLRv0`
/// paint graphs, `CBDT`/`sbix`/`EBDT` bitmap strikes, hinted/unhinted coverage
/// outlines, and 3-channel `MSDF` fields. Owns its registry and scratch memory;
/// `Send`, no lock.
#[derive(Default)]
pub struct FontRasterizer {
    fonts: FontRegistry,
    hinting: HintingCache,
    outline: OutlineBuf,
    coords: Vec<NormalizedCoord>,
    scratch: Scratch,
    mask_buf: Vec<u8>,
    /// Scratch buffers reused across the three LCD subpixel stripes.
    subpixel_stripes: [Vec<u8>; 3],
    /// Who draws the glyphs of a drawn face (ADR-0644).
    host: Option<Arc<dyn HostGlyphs>>,
    /// The last image the host drew: a colour glyph is asked for its box and then for its image.
    last_drawn: Option<(GlyphKey, GlyphImage)>,
    /// [`Self::color_image`]'s answers, emptied when it reaches
    /// [`MAX_CACHED_COLOR_IMAGES`] keys.
    color_images: FxHashMap<GlyphKey, Option<ColorImage>>,
}

/// The most keys [`FontRasterizer::color_image`] keeps answers for: a frame
/// of emoji asks for one per glyph and size, and a full cache starts again.
const MAX_CACHED_COLOR_IMAGES: usize = 1024;

/// The longest side of a coverage mask, in pixels.
const MAX_MASK_AXIS: u32 = 2048;

/// Draws the coverage of `outline` moved by `offset` into `data`, which holds
/// what fits its box; `None` for a box longer than [`MAX_MASK_AXIS`].
fn coverage_mask(
    outline: &OutlineBuf,
    scratch: &mut Scratch,
    offset: Vector,
    data: &mut Vec<u8>,
) -> Option<Placement> {
    let placement = Mask::with_scratch(outline.path(), scratch)
        .format(Format::Alpha)
        .origin(Origin::BottomLeft)
        .style(Style::default())
        .offset(offset)
        .render_offset(offset)
        .inspect(|fmt, w, h| {
            data.clear();
            data.resize(fmt.buffer_size(w, h), 0);
        })
        .render_into(&mut data[..], None);
    (placement.width <= MAX_MASK_AXIS && placement.height <= MAX_MASK_AXIS).then_some(placement)
}

/// What a key asks the rasterizer for, read once by [`FontRasterizer::admit`]
/// for a raster and for the box of its colour image alike.
struct AdmittedKey {
    size: f32,
    skew: Option<Transform>,
    offset: Vector,
    has_colr: bool,
    has_svg: bool,
    has_bitmaps: bool,
}

impl FontRasterizer {
    /// A rasterizer with no faces yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A rasterizer that owns copied font bytes, for unloadable scene sources.
    #[must_use]
    pub fn with_owned_fonts() -> Self {
        Self::with_fonts(FontRegistry::with_owned_sources())
    }

    /// A rasterizer over `fonts`.
    #[must_use]
    pub fn with_fonts(fonts: FontRegistry) -> Self {
        Self {
            fonts,
            ..Self::default()
        }
    }

    /// Asks `host` from now on for the glyphs of the faces it draws (ADR-0644). Without one such a glyph
    /// is not drawn.
    pub fn set_host_glyphs(&mut self, host: Option<Arc<dyn HostGlyphs>>) {
        self.host = host;
        self.last_drawn = None;
        // What the host had nothing for may be there now.
        self.color_images.clear();
    }

    /// Whether `key` is in a face the host draws.
    fn is_of_the_host(&self, key: GlyphKey) -> bool {
        (self.fonts.face(key.face())).is_some_and(|face| face.drawn_glyphs().is_some())
    }

    /// The host's image of `key`, in a face it draws; `None` where it has nothing for it.
    fn drawn_by_host(&mut self, key: GlyphKey, finest: FieldFineness) -> Option<GlyphImage> {
        if let Some((last, image)) = &self.last_drawn
            && *last == key
        {
            return Some(image.clone());
        }
        let mut room = [0; 4];
        let glyph = self.fonts.face(key.face())?.drawn_glyphs()?;
        let glyph = glyph.glyph(key.glyph_id(), &mut room)?;
        super::drawn::image(self.host.as_deref()?, &glyph, key, finest)
    }

    /// The faces and variation instances this rasterizer can draw.
    #[must_use]
    pub fn fonts(&self) -> &FontRegistry {
        &self.fonts
    }

    /// The colour image [`GlyphRasterizer::rasterize`] draws for `key`, found
    /// without drawing it: where its image lies, from the same strike, paint,
    /// variation location, synthetic skew and subpixel offset the raster
    /// uses, or that its colour paint is larger than the compositor draws, in
    /// which case the raster is the glyph's outline. `None` for a glyph the
    /// key draws from its outline alone and for a key the rasterizer refuses.
    pub fn color_image(&mut self, key: GlyphKey) -> Option<ColorImage> {
        if let Some(answer) = self.color_images.get(&key) {
            return *answer;
        }
        let answer = self.find_color_image(key);
        if self.color_images.len() >= MAX_CACHED_COLOR_IMAGES {
            self.color_images.clear();
        }
        self.color_images.insert(key, answer);
        answer
    }

    fn find_color_image(&mut self, key: GlyphKey) -> Option<ColorImage> {
        if key.synthesis().halo != 0 {
            // A picture is seen on any ground.
            return None;
        }
        let AdmittedKey {
            size,
            skew,
            offset,
            has_colr,
            has_svg,
            has_bitmaps,
        } = self.admit(key)?;
        if self.is_of_the_host(key) {
            let image = self.drawn_by_host(key, FieldFineness::Once);
            let image = image.filter(|image| image.content() == GlyphContent::Color)?;
            let found = ColorImage::Image {
                left: image.left(),
                top: image.top(),
                width: image.width(),
                height: image.height(),
            };
            self.last_drawn = Some((key, image));
            return Some(found);
        }
        let glyph_id = GlyphId::from(key.glyph_id());
        // The order `rasterize` tries: the `COLR` paint, an `SVG ` glyph,
        // then a bitmap.
        let mut oversized = None;
        if has_colr {
            let font = self.fonts.face(key.face())?.font_ref()?;
            let location = LocationRef::new(&self.coords);
            if let Some(colr) = super::colr::color_glyph_box(
                &font,
                glyph_id,
                size,
                location,
                offset,
                skew,
                &mut self.outline,
            ) {
                if colr.fits() {
                    return Some(ColorImage::Image {
                        left: colr.left,
                        top: colr.top,
                        width: colr.width,
                        height: colr.height,
                    });
                }
                oversized = Some(ColorImage::Oversized {
                    width: colr.width,
                    height: colr.height,
                    max_axis: super::colr::ColrBox::MAX_AXIS,
                });
            }
        }
        if has_svg && let Some(Ok(svg)) = self.fonts.svg_glyph(key.face(), key.glyph_id()) {
            let font = self.fonts.face(key.face())?.font_ref()?;
            if let Some(image) = super::svg::svg_glyph_box(&svg, &font, size, offset, skew) {
                let bounds = image.bounds;
                if image.fits() {
                    return Some(ColorImage::Image {
                        left: bounds.left,
                        top: bounds.top,
                        width: bounds.width,
                        height: bounds.height,
                    });
                }
                oversized = oversized.or(Some(ColorImage::Oversized {
                    width: bounds.width,
                    height: bounds.height,
                    max_axis: image.max_axis,
                }));
            }
        }
        let font = self.fonts.face(key.face())?.font_ref()?;
        if has_bitmaps
            && let Some(bitmap) =
                super::bitmap::color_bitmap_box(&font, glyph_id, Size::new(size), size)
        {
            return Some(ColorImage::Image {
                left: bitmap.left,
                top: bitmap.top,
                width: bitmap.width,
                height: bitmap.height,
            });
        }
        oversized
    }

    /// Reads what `key` asks for and loads its variation location into
    /// `self.coords`; `None` for a key the rasterizer refuses: a size that is
    /// not positive, synthesis past its limits, a face it does not hold, or a
    /// variation id its registry did not mint, which is not drawn as the
    /// default instance since that would cache a wrong bitmap under the key.
    fn admit(&mut self, key: GlyphKey) -> Option<AdmittedKey> {
        let size = key.size();
        if !size.is_finite() || size <= 0.0 {
            return None;
        }
        let synthesis = key.synthesis();
        if synthesis.skew_degrees.unsigned_abs() > Synthesis::MAX_SKEW_DEGREES
            || synthesis.embolden_weight > Synthesis::MAX_EMBOLDEN_WEIGHT
        {
            return None;
        }
        let face = self.fonts.face(key.face())?;
        let raw_coords: &[i16] = match key.variation() {
            None => &[],
            Some(id) => self.fonts.variation(id)?,
        };
        let has_colr = face.has_colr();
        let has_svg = face.has_svg();
        let has_bitmaps = face.has_bitmaps();
        self.coords.clear();
        self.coords
            .extend(raw_coords.iter().copied().map(NormalizedCoord::from_bits));
        let skew = (synthesis.skew_degrees != 0).then(|| {
            Transform::skew(
                Angle::from_degrees(f32::from(synthesis.skew_degrees)),
                Angle::from_degrees(0.0),
            )
        });
        Some(AdmittedKey {
            size,
            skew,
            offset: Vector::new(key.x_bin().offset(), 0.0),
            has_colr,
            has_svg,
            has_bitmaps,
        })
    }

    /// The outline's coverage of the three stripes of each pixel
    /// ([`GlyphContent::Subpixel`]), moved by `offset`.
    ///
    /// Each stripe is the mask of the whole pixel, drawn of the outline moved
    /// against the stripe by a third of a pixel, as FreeType's Harmony draws
    /// them. The three are drawn in boxes of their own, so the middle one is
    /// the mask of a key without stripes to the bit.
    fn subpixel_mask(&mut self, offset: Vector) -> Option<GlyphImage> {
        const THIRD: f32 = 1.0 / 3.0;
        const SHIFTS: [f32; 3] = [THIRD, 0.0, -THIRD];
        let mut placements: [Option<Placement>; 3] = [None; 3];
        for ((shift, data), placement) in SHIFTS
            .iter()
            .zip(&mut self.subpixel_stripes)
            .zip(&mut placements)
        {
            data.clear();
            let offset = Vector::new(offset.x + *shift, offset.y);
            *placement = Some(coverage_mask(
                &self.outline,
                &mut self.scratch,
                offset,
                data,
            )?);
        }
        let inked = |placement: &Placement| placement.width > 0 && placement.height > 0;
        let boxes = || {
            placements
                .iter()
                .filter_map(|placement| placement.as_ref())
                .filter(|placement| inked(placement))
        };
        // Up is positive: a mask's rows lie from `top` down.
        let ends = |start: i32, side: u32| i64::from(start) + i64::from(side);
        let left = boxes().map(|held| held.left).min().unwrap_or(0);
        let right = boxes().map(|held| ends(held.left, held.width)).max();
        let top = boxes().map(|held| held.top).max().unwrap_or(0);
        let bottom = boxes()
            .map(|held| i64::from(held.top) - i64::from(held.height))
            .min();
        let side = |span: Option<i64>| u32::try_from(span.unwrap_or(0)).ok();
        let width = side(right.map(|right| right - i64::from(left)))?;
        let height = side(bottom.map(|bottom| i64::from(top) - bottom))?;
        let mut texels = vec![[0; 4]; width as usize * height as usize];
        for (channel, (data, placement)) in
            self.subpixel_stripes.iter().zip(&placements).enumerate()
        {
            let Some(held) = placement.as_ref().filter(|placement| inked(placement)) else {
                continue;
            };
            let first_column = held.left.abs_diff(left) as usize;
            let first_row = top.abs_diff(held.top) as usize;
            for (row, coverage) in data.chunks_exact(held.width as usize).enumerate() {
                let start = (first_row + row) * width as usize + first_column;
                for (texel, coverage) in texels[start..].iter_mut().zip(coverage) {
                    texel[channel] = *coverage;
                }
            }
        }
        let texels = texels.into_flattened();
        GlyphImage::try_new(left, top, width, height, GlyphContent::Subpixel, texels).ok()
    }

    /// The `SVG ` glyphs drawn as their outline since the last call, each
    /// counted once per entry of the conversion cache: a frame report's
    /// `svg_glyphs_drawn_as_fallback` (ADR-0476 §4).
    pub fn take_svg_glyphs_drawn_as_fallback(&mut self) -> u64 {
        self.fonts.take_svg_glyphs_drawn_as_fallback()
    }

    /// The registry, to add faces and intern variation instances.
    pub fn fonts_mut(&mut self) -> &mut FontRegistry {
        &mut self.fonts
    }
}

impl std::fmt::Debug for FontRasterizer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FontRasterizer")
            .field("fonts", &self.fonts)
            .finish_non_exhaustive()
    }
}

impl GlyphRasterizer for FontRasterizer {
    type Key = GlyphKey;

    fn rasterize(&mut self, key: GlyphKey) -> Option<GlyphImage> {
        self.draw(key, FieldFineness::FourTimes)
    }

    fn rasterize_compact(&mut self, key: GlyphKey) -> Option<GlyphImage> {
        self.draw(key, FieldFineness::Once)
    }
}

impl FontRasterizer {
    /// The bitmap for `key`; a distance field is no finer than `finest`.
    fn draw(&mut self, key: GlyphKey, finest: FieldFineness) -> Option<GlyphImage> {
        let synthesis = key.synthesis();
        let plain = Synthesis {
            halo: 0,
            ..synthesis
        };
        if synthesis.halo != 0 && self.color_image(key.with_synthesis(plain)).is_some() {
            return GlyphImage::try_new(0, 0, 0, 0, GlyphContent::Mask, Vec::new()).ok();
        }
        let AdmittedKey {
            size,
            skew,
            offset,
            has_colr,
            has_svg,
            has_bitmaps,
        } = self.admit(key)?;
        if self.is_of_the_host(key) {
            return self.drawn_by_host(key, finest);
        }
        let glyph_id = GlyphId::from(key.glyph_id());
        let skrifa_size = Size::new(size);
        let embolden = synthesis.embolden_width(size) / 2.0;
        let foreground = key
            .foreground()
            .unwrap_or(super::colr::DEFAULT_FOREGROUND_RGBA);

        // 1. Colour vector glyphs (`COLRv1` preferred, then `COLRv0`) always draw
        //    in full RGBA colour, even when a transformed paragraph asked for MSDF.
        if has_colr {
            let font = self.fonts.face(key.face())?.font_ref()?;
            if let Some(colr_image) = super::colr::rasterize_color_glyph(
                &font,
                glyph_id,
                size,
                LocationRef::new(&self.coords),
                offset,
                skew,
                super::colr::ColrScratch {
                    foreground,
                    outline: &mut self.outline,
                    scratch: &mut self.scratch,
                    mask_buf: &mut self.mask_buf,
                },
            ) {
                return Some(colr_image);
            }
        }

        // 2. `SVG ` glyphs the subset reads, in colour as `COLR` draws; a
        //    refused one is drawn from its outline below.
        if has_svg && let Some(Ok(svg)) = self.fonts.svg_glyph(key.face(), key.glyph_id()) {
            let font = self.fonts.face(key.face())?.font_ref()?;
            if let Some(svg_image) = super::svg::rasterize_svg_glyph(
                &svg,
                &font,
                size,
                offset,
                skew,
                super::colr::ColrScratch {
                    foreground,
                    outline: &mut self.outline,
                    scratch: &mut self.scratch,
                    mask_buf: &mut self.mask_buf,
                },
            ) {
                return Some(svg_image);
            }
        }

        let face = self.fonts.face(key.face())?;
        let font = face.font_ref()?;
        let cache_id = face.cache_id();
        let location = LocationRef::new(&self.coords);

        // 3. Embedded colour bitmaps (`CBDT`, `sbix`, `EBDT` 32-bit strikes).
        if has_bitmaps
            && let Some(bitmap_image) =
                super::bitmap::rasterize_color_bitmap(&font, glyph_id, skrifa_size, size)
        {
            return Some(bitmap_image);
        }

        // 4. Scalable vector outline (`glyf`, `CFF`, `CFF2`, `VARC`).
        let outlines = font.outline_glyphs();
        let outline_glyph = outlines.get(glyph_id)?;
        self.outline.clear();

        if key.hinted() && !key.msdf() {
            if let Some(hint_instance) =
                self.hinting
                    .get(cache_id, &outlines, skrifa_size, &self.coords)
            {
                let settings = DrawSettings::hinted(hint_instance, false);
                outline_glyph.draw(settings, &mut self.outline).ok()?;
            } else {
                let settings = DrawSettings::unhinted(skrifa_size, location);
                outline_glyph.draw(settings, &mut self.outline).ok()?;
            }
        } else {
            let settings = DrawSettings::unhinted(skrifa_size, location);
            outline_glyph.draw(settings, &mut self.outline).ok()?;
        }
        self.outline.maybe_close();

        if embolden != 0.0 {
            self.outline.embolden(embolden, embolden);
        }
        if let Some(ref transform) = skew {
            self.outline.transform(transform);
        }

        // 5. Reject non-finite or oversized outlines before either MSDF or
        //    analytic coverage rasterization.
        if !self.outline.points.is_empty() {
            let mut min_x = f32::INFINITY;
            let mut max_x = f32::NEG_INFINITY;
            let mut min_y = f32::INFINITY;
            let mut max_y = f32::NEG_INFINITY;
            for p in &self.outline.points {
                if !p.x.is_finite() || !p.y.is_finite() {
                    return None;
                }
                min_x = min_x.min(p.x);
                max_x = max_x.max(p.x);
                min_y = min_y.min(p.y);
                max_y = max_y.max(p.y);
            }
            let span_x = max_x - min_x;
            let span_y = max_y - min_y;
            if !span_x.is_finite()
                || !span_y.is_finite()
                || span_x > MAX_MASK_AXIS as f32
                || span_y > MAX_MASK_AXIS as f32
            {
                return None;
            }
        }

        // 6. Multi-channel signed distance field (`MSDF`) for transformed / 3D text.
        let halo = synthesis.halo_width(size);
        if key.msdf() {
            return super::msdf::generate_msdf(&self.outline, finest, halo);
        }

        // 7. The coverage of a halo, of the pixel alone: its edge is no edge of a letter.
        if halo > 0.0 {
            return super::msdf::halo_mask(&mut self.outline, halo, offset);
        }

        // 8. Analytic scanline coverage, of the pixel or of its three stripes.
        if key.subpixels() {
            return self.subpixel_mask(offset);
        }
        let mut data = Vec::new();
        let placement = coverage_mask(&self.outline, &mut self.scratch, offset, &mut data)?;
        GlyphImage::try_new(
            placement.left,
            placement.top,
            placement.width,
            placement.height,
            GlyphContent::Mask,
            data,
        )
        .ok()
    }
}
